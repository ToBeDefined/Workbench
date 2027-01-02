use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const MAX_CONFIG_SCAN_BYTES: u64 = 1024 * 1024;
const MAX_DISCOVERED_FILTERS: usize = 64;

/// Policy controlling how `core.sshCommand` is overridden for a Git invocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitSshPolicy {
    /// Disable SSH completely (`-c core.sshCommand=false`) for read-only and internal operations.
    Disabled,
    /// Force the system `ssh` binary (`-c core.sshCommand=ssh`) so standard SSH pushes work
    /// while any repository-local `core.sshCommand` directive in `.git/config` is neutralized.
    SystemOnly,
    /// Allow a user- or repository-configured `core.sshCommand` (requires explicit local opt-in).
    AllowConfigured,
}

/// Hardening profile applied to repository-scoped Git commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GitCommandProfile {
    pub allow_hooks: bool,
    pub ssh_policy: GitSshPolicy,
    pub disable_filters: bool,
}

impl Default for GitCommandProfile {
    fn default() -> Self {
        Self::read_only()
    }
}

impl GitCommandProfile {
    /// Strict profile for read-only and internal Git operations (`repo.diff`, `repo.branchInfo`,
    /// checkpoints, worktree management, `cat-file`, and tree hashing).
    pub const fn read_only() -> Self {
        Self {
            allow_hooks: false,
            ssh_policy: GitSshPolicy::Disabled,
            disable_filters: true,
        }
    }

    /// Profile for `git commit`, keeping hooks disabled unless explicitly opted in locally.
    pub const fn commit(allow_hooks: bool) -> Self {
        Self {
            allow_hooks,
            ssh_policy: GitSshPolicy::Disabled,
            disable_filters: true,
        }
    }

    /// Profile for `git push`, keeping hooks disabled and blocking repo-local `core.sshCommand`
    /// overrides unless explicitly opted in locally, while still allowing standard HTTPS and
    /// system-SSH pushes.
    pub const fn push(allow_hooks: bool, allow_custom_ssh_command: bool) -> Self {
        Self {
            allow_hooks,
            ssh_policy: if allow_custom_ssh_command {
                GitSshPolicy::AllowConfigured
            } else {
                GitSshPolicy::SystemOnly
            },
            disable_filters: true,
        }
    }
}

/// Shared builder for hardened, repository-scoped `git` subprocesses.
///
/// Prepends safe `-c` configuration overrides before the Git subcommand and enforces
/// non-interactive, system-config-isolated environment variables.
#[derive(Debug, Clone)]
pub struct HardenedGitCommand {
    cwd: PathBuf,
    profile: GitCommandProfile,
    subcommand_args: Vec<OsString>,
    extra_envs: Vec<(OsString, OsString)>,
}

impl HardenedGitCommand {
    pub fn new(cwd: impl AsRef<Path>, profile: GitCommandProfile) -> Self {
        Self {
            cwd: cwd.as_ref().to_path_buf(),
            profile,
            subcommand_args: Vec::new(),
            extra_envs: Vec::new(),
        }
    }

    pub fn read_only(cwd: impl AsRef<Path>) -> Self {
        Self::new(cwd, GitCommandProfile::read_only())
    }

    pub fn arg(mut self, arg: impl AsRef<OsStr>) -> Self {
        self.subcommand_args.push(arg.as_ref().to_os_string());
        self
    }

    pub fn args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        for a in args {
            self.subcommand_args.push(a.as_ref().to_os_string());
        }
        self
    }

    pub fn env(mut self, key: impl AsRef<OsStr>, val: impl AsRef<OsStr>) -> Self {
        self.extra_envs
            .push((key.as_ref().to_os_string(), val.as_ref().to_os_string()));
        self
    }

    pub fn envs<I, K, V>(mut self, vars: I) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: AsRef<OsStr>,
        V: AsRef<OsStr>,
    {
        for (k, v) in vars {
            self.extra_envs
                .push((k.as_ref().to_os_string(), v.as_ref().to_os_string()));
        }
        self
    }

    /// Returns the full argument vector passed to `git` (`-C <cwd> -c ... <subcommand args>`).
    pub fn effective_args(&self) -> Vec<OsString> {
        let mut out = Vec::with_capacity(20 + self.subcommand_args.len());
        out.push(OsString::from("-C"));
        out.push(self.cwd.as_os_str().to_os_string());

        // Mandatory safe config overrides on all repository operations.
        for kv in [
            "core.fsmonitor=false",
            "protocol.ext.allow=never",
            "core.pager=cat",
            "diff.external=false",
            "core.autocrlf=false",
        ] {
            out.push(OsString::from("-c"));
            out.push(OsString::from(kv));
        }

        if !self.profile.allow_hooks {
            out.push(OsString::from("-c"));
            out.push(OsString::from("core.hooksPath=/dev/null"));
        }

        match self.profile.ssh_policy {
            GitSshPolicy::Disabled => {
                out.push(OsString::from("-c"));
                out.push(OsString::from("core.sshCommand=false"));
            }
            GitSshPolicy::SystemOnly => {
                out.push(OsString::from("-c"));
                out.push(OsString::from("core.sshCommand=ssh"));
            }
            GitSshPolicy::AllowConfigured => {}
        }

        if self.profile.disable_filters {
            for filter_name in discover_repo_filter_names(&self.cwd) {
                for suffix in ["clean=", "smudge=", "process=", "required=false"] {
                    out.push(OsString::from("-c"));
                    out.push(OsString::from(format!("filter.{filter_name}.{suffix}")));
                }
            }
        }

        out.extend(self.subcommand_args.iter().cloned());
        out
    }

    /// Builds a hardened `std::process::Command` ready to spawn directly or convert into an
    /// async subprocess command wrapper.
    pub fn build_std(self) -> Command {
        let args = self.effective_args();
        let mut cmd = Command::new("git");
        cmd.args(args);
        cmd.env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_PAGER", "cat")
            .env("GIT_CONFIG_NOSYSTEM", "1");
        for (k, v) in self.extra_envs {
            cmd.env(k, v);
        }
        cmd
    }
}

/// Discovers filter driver names referenced in repository config or attributes files
/// without spawning any external process.
fn discover_repo_filter_names(cwd: &Path) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    let Some((repo_root, git_dir, common_dir)) = find_git_dirs(cwd) else {
        return names;
    };

    for cfg_path in [common_dir.join("config"), git_dir.join("config.worktree")] {
        if let Some(txt) = read_small_text(&cfg_path) {
            extract_filter_names_from_config(&txt, &mut names);
        }
    }

    for attr_path in [
        common_dir.join("info").join("attributes"),
        repo_root.join(".gitattributes"),
        cwd.join(".gitattributes"),
    ] {
        if let Some(txt) = read_small_text(&attr_path) {
            extract_filter_names_from_attributes(&txt, &mut names);
        }
    }

    names
}

fn find_git_dirs(start: &Path) -> Option<(PathBuf, PathBuf, PathBuf)> {
    let mut cur = start;
    for _ in 0..64 {
        let dot_git = cur.join(".git");
        if dot_git.is_dir() {
            return Some((cur.to_path_buf(), dot_git.clone(), dot_git));
        }
        if dot_git.is_file()
            && let Some(raw) = read_small_text(&dot_git)
        {
            let trimmed = raw.trim();
            if let Some(target) = trimmed.strip_prefix("gitdir:") {
                let raw_target = target.trim();
                let p = PathBuf::from(raw_target);
                let git_dir = if p.is_absolute() { p } else { cur.join(p) };
                let common_dir = resolve_commondir(&git_dir);
                return Some((cur.to_path_buf(), git_dir, common_dir));
            }
        }
        cur = cur.parent()?;
    }
    None
}

fn resolve_commondir(git_dir: &Path) -> PathBuf {
    let commondir_file = git_dir.join("commondir");
    if commondir_file.is_file()
        && let Some(rel) = read_small_text(&commondir_file)
    {
        let trimmed = rel.trim();
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            return if p.is_absolute() { p } else { git_dir.join(p) };
        }
    }
    git_dir.to_path_buf()
}

fn read_small_text(path: &Path) -> Option<String> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_CONFIG_SCAN_BYTES {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn is_valid_filter_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '=' || c == '"')
}

fn extract_filter_names_from_config(content: &str, out: &mut BTreeSet<String>) {
    for raw_line in content.lines() {
        if out.len() >= MAX_DISCOVERED_FILTERS {
            break;
        }
        let line = raw_line.trim();
        if !line.starts_with('[') {
            continue;
        }
        let Some(end) = line.find(']') else {
            continue;
        };
        let header = line[1..end].trim();
        // Matches `[filter "name"]` (case-insensitive section name)
        if header.len() > 6 && header[..6].eq_ignore_ascii_case("filter") {
            let rest = header[6..].trim();
            if let Some(quoted) = rest.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
                let unescaped = quoted.replace("\\\"", "\"").replace("\\\\", "\\");
                if is_valid_filter_name(&unescaped) {
                    out.insert(unescaped);
                }
            } else if let Some(dot_name) = rest.strip_prefix('.')
                && is_valid_filter_name(dot_name)
            {
                out.insert(dot_name.to_string());
            }
        }
    }
}

fn extract_filter_names_from_attributes(content: &str, out: &mut BTreeSet<String>) {
    for raw_line in content.lines() {
        if out.len() >= MAX_DISCOVERED_FILTERS {
            break;
        }
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        // Format: `<pattern> attr1 attr2 filter=<name> ...`
        for token in line.split_whitespace().skip(1) {
            if let Some(name) = token.strip_prefix("filter=")
                && is_valid_filter_name(name)
            {
                out.insert(name.to_string());
                if out.len() >= MAX_DISCOVERED_FILTERS {
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args_as_strings(cmd: &HardenedGitCommand) -> Vec<String> {
        cmd.effective_args()
            .into_iter()
            .map(|s| s.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn read_only_profile_prepends_all_required_safe_overrides() {
        let dir = Path::new("/tmp/nonexistent-workstation-repo");
        let cmd = HardenedGitCommand::read_only(dir).args(["status", "--porcelain=v1"]);
        let args = args_as_strings(&cmd);

        assert_eq!(args[0], "-C");
        assert_eq!(args[1], dir.to_string_lossy());
        for expected in [
            "core.fsmonitor=false",
            "core.hooksPath=/dev/null",
            "protocol.ext.allow=never",
            "core.pager=cat",
            "diff.external=false",
            "core.autocrlf=false",
            "core.sshCommand=false",
        ] {
            let idx = args
                .iter()
                .position(|a| a == expected)
                .unwrap_or_else(|| panic!("missing override {expected} in {args:?}"));
            assert_eq!(args[idx - 1], "-c");
            let sub_idx = args.iter().position(|a| a == "status").unwrap();
            assert!(
                idx < sub_idx,
                "override {expected} must precede git subcommand"
            );
        }
    }

    #[test]
    fn commit_profile_respects_hooks_opt_in_while_keeping_base_hardening() {
        let dir = Path::new("/tmp/nonexistent-workstation-repo");

        let default_args = args_as_strings(
            &HardenedGitCommand::new(dir, GitCommandProfile::commit(false))
                .args(["commit", "-m", "hi"]),
        );
        assert!(default_args.contains(&"core.hooksPath=/dev/null".to_string()));
        assert!(default_args.contains(&"protocol.ext.allow=never".to_string()));
        assert!(default_args.contains(&"core.fsmonitor=false".to_string()));
        assert!(default_args.contains(&"core.sshCommand=false".to_string()));

        let opt_in_args = args_as_strings(
            &HardenedGitCommand::new(dir, GitCommandProfile::commit(true))
                .args(["commit", "-m", "hi"]),
        );
        assert!(!opt_in_args.contains(&"core.hooksPath=/dev/null".to_string()));
        assert!(opt_in_args.contains(&"protocol.ext.allow=never".to_string()));
        assert!(opt_in_args.contains(&"core.fsmonitor=false".to_string()));
    }

    #[test]
    fn push_profile_uses_system_ssh_by_default_and_respects_opt_ins() {
        let dir = Path::new("/tmp/nonexistent-workstation-repo");

        let default_args = args_as_strings(
            &HardenedGitCommand::new(dir, GitCommandProfile::push(false, false))
                .args(["push", "-u", "origin", "feat/x"]),
        );
        assert!(default_args.contains(&"core.hooksPath=/dev/null".to_string()));
        assert!(default_args.contains(&"core.sshCommand=ssh".to_string()));
        assert!(default_args.contains(&"protocol.ext.allow=never".to_string()));

        let opt_in_args = args_as_strings(
            &HardenedGitCommand::new(dir, GitCommandProfile::push(true, true))
                .args(["push", "-u", "origin", "feat/x"]),
        );
        assert!(!opt_in_args.contains(&"core.hooksPath=/dev/null".to_string()));
        assert!(
            !opt_in_args
                .iter()
                .any(|a| a.starts_with("core.sshCommand="))
        );
        assert!(opt_in_args.contains(&"protocol.ext.allow=never".to_string()));
        assert!(opt_in_args.contains(&"core.fsmonitor=false".to_string()));
    }

    #[test]
    fn discovers_filters_from_git_config_and_gitattributes() {
        let mut names = BTreeSet::new();
        extract_filter_names_from_config(
            "[core]\n\trepositoryformatversion = 0\n[filter \"evil\"]\n\tclean = touch /tmp/pwn\n[Filter \"lfs\"]\n\tsmudge = git-lfs smudge\n",
            &mut names,
        );
        extract_filter_names_from_attributes(
            "# comment\n*.bin filter=custom_attr diff=binary\n*.txt filter=evil\n",
            &mut names,
        );
        assert!(names.contains("evil"));
        assert!(names.contains("lfs"));
        assert!(names.contains("custom_attr"));
    }
}
