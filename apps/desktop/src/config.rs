use crate::dpop::default_dpop_dir;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

pub const CONFIG_FILE_NAME: &str = "desktop-config.json";
const MAX_RECENT_REPOS: usize = 12;

fn default_transport_mode() -> String {
    "uds".to_string()
}

/// Non-secret desktop connection settings and recent repository history.
/// Raw bearer tokens and GitLab tokens are intentionally excluded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopConfig {
    #[serde(default = "default_transport_mode")]
    pub transport_mode: String,
    #[serde(default)]
    pub local_socket_path: String,
    #[serde(default)]
    pub remote_url: String,
    #[serde(default)]
    pub remote_ca_path: String,
    #[serde(default)]
    pub remote_insecure: bool,
    #[serde(default)]
    pub recent_repos: Vec<String>,
    #[serde(default)]
    pub dev_diagnostics: bool,
    #[serde(default)]
    pub default_models: BTreeMap<String, String>,
    #[serde(default)]
    pub default_reasoning_efforts: BTreeMap<String, String>,
}

impl Default for DesktopConfig {
    fn default() -> Self {
        Self {
            transport_mode: default_transport_mode(),
            local_socket_path: String::new(),
            remote_url: String::new(),
            remote_ca_path: String::new(),
            remote_insecure: false,
            recent_repos: Vec::new(),
            dev_diagnostics: false,
            default_models: BTreeMap::new(),
            default_reasoning_efforts: BTreeMap::new(),
        }
    }
}

impl DesktopConfig {
    pub fn config_path(dir: &Path) -> PathBuf {
        dir.join(CONFIG_FILE_NAME)
    }

    pub fn load_default() -> Self {
        Self::load_from_dir(&default_dpop_dir())
    }

    pub fn save_default(&self) -> std::io::Result<()> {
        self.save_to_dir(&default_dpop_dir())
    }

    pub fn load_from_dir(dir: &Path) -> Self {
        let path = Self::config_path(dir);
        let Ok(raw) = fs::read_to_string(&path) else {
            return Self::default();
        };
        let mut cfg: Self = serde_json::from_str(&raw).unwrap_or_default();
        if cfg.transport_mode != "uds" && cfg.transport_mode != "wss" {
            cfg.transport_mode = default_transport_mode();
        }
        cfg.dedup_recent_repos();
        cfg
    }

    pub fn save_to_dir(&self, dir: &Path) -> std::io::Result<()> {
        fs::create_dir_all(dir)?;
        let path = Self::config_path(dir);
        let payload = serde_json::to_vec_pretty(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        write_private_file(&path, &payload)
    }

    pub fn record_recent_repo(&mut self, repo_path: &str) {
        let trimmed = repo_path.trim();
        if trimmed.is_empty() {
            return;
        }
        self.recent_repos.retain(|p| p != trimmed);
        self.recent_repos.insert(0, trimmed.to_string());
        self.recent_repos.truncate(MAX_RECENT_REPOS);
    }

    pub fn most_recent_valid_repo(&self) -> Option<String> {
        self.recent_repos
            .iter()
            .find(|p| !p.trim().is_empty() && Path::new(p.trim()).is_dir())
            .cloned()
    }

    pub fn default_model_for(&self, driver: &str) -> String {
        let key = normalize_driver_pref_key(driver);
        self.default_models.get(&key).cloned().unwrap_or_default()
    }

    pub fn default_reasoning_for(&self, driver: &str) -> String {
        let key = normalize_driver_pref_key(driver);
        self.default_reasoning_efforts
            .get(&key)
            .cloned()
            .unwrap_or_default()
    }

    pub fn set_driver_defaults(&mut self, driver: &str, model: &str, reasoning_effort: &str) {
        let key = normalize_driver_pref_key(driver);
        let model = model.trim();
        if model.is_empty() || model.eq_ignore_ascii_case("default") {
            self.default_models.remove(&key);
        } else {
            self.default_models.insert(key.clone(), model.to_string());
        }
        let effort = reasoning_effort.trim();
        if effort.is_empty() || effort.eq_ignore_ascii_case("default") {
            self.default_reasoning_efforts.remove(&key);
        } else {
            self.default_reasoning_efforts
                .insert(key, effort.to_string());
        }
    }

    fn dedup_recent_repos(&mut self) {
        let mut seen = Vec::with_capacity(self.recent_repos.len());
        for p in self.recent_repos.drain(..) {
            let t = p.trim().to_string();
            if !t.is_empty() && !seen.contains(&t) {
                seen.push(t);
                if seen.len() >= MAX_RECENT_REPOS {
                    break;
                }
            }
        }
        self.recent_repos = seen;
    }
}

fn normalize_driver_pref_key(driver: &str) -> String {
    let trimmed = driver.trim();
    if trimmed.is_empty() {
        "omp-rpc".to_string()
    } else {
        trimmed.to_string()
    }
}

fn write_private_file(path: &Path, data: &[u8]) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let mut opts = OpenOptions::new();
        opts.write(true).create(true).truncate(true).mode(0o600);
        let mut f = opts.open(path)?;
        f.write_all(data)?;
        f.sync_all()?;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
        Ok(())
    }
    #[cfg(not(unix))]
    {
        fs::write(path, data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_test_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "workstation-nsh-config-test-{}-{}",
            tag,
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn saves_and_loads_config_with_0600_permissions_and_no_tokens() {
        let dir = temp_test_dir("roundtrip");
        let repo_a = dir.join("repo-a");
        fs::create_dir_all(&repo_a).unwrap();

        let mut cfg = DesktopConfig {
            transport_mode: "wss".to_string(),
            local_socket_path: "/tmp/custom-wb.sock".to_string(),
            remote_url: "wss://remote.example.com/ws".to_string(),
            remote_ca_path: "/etc/ssl/ca.pem".to_string(),
            remote_insecure: true,
            recent_repos: Vec::new(),
            dev_diagnostics: true,
            default_models: BTreeMap::new(),
            default_reasoning_efforts: BTreeMap::new(),
        };
        cfg.set_driver_defaults("codex-acp", "gpt-5.3-codex", "high");
        cfg.set_driver_defaults("omp-rpc", "anthropic/claude-sonnet-4-5", "default");
        cfg.record_recent_repo("/nonexistent/stale-repo");
        cfg.record_recent_repo(repo_a.to_str().unwrap());
        cfg.record_recent_repo("/nonexistent/stale-repo"); // moves to front

        cfg.save_to_dir(&dir).unwrap();

        let path = DesktopConfig::config_path(&dir);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let meta = fs::metadata(&path).unwrap();
            assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        }

        let raw = fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("remoteToken"));
        assert!(!raw.contains("glToken"));
        assert!(!raw.contains("bearer"));
        assert!(!raw.contains("apiKey"));

        let loaded = DesktopConfig::load_from_dir(&dir);
        assert_eq!(loaded.transport_mode, "wss");
        assert_eq!(loaded.local_socket_path, "/tmp/custom-wb.sock");
        assert_eq!(loaded.remote_url, "wss://remote.example.com/ws");
        assert_eq!(loaded.remote_ca_path, "/etc/ssl/ca.pem");
        assert!(loaded.remote_insecure);
        assert!(loaded.dev_diagnostics);
        assert_eq!(loaded.default_model_for("codex-acp"), "gpt-5.3-codex");
        assert_eq!(loaded.default_reasoning_for("codex-acp"), "high");
        assert_eq!(
            loaded.default_model_for("omp-rpc"),
            "anthropic/claude-sonnet-4-5"
        );
        assert_eq!(loaded.default_reasoning_for("omp-rpc"), "");
        assert_eq!(loaded.default_model_for("claude-code-acp"), "");
        assert_eq!(loaded.default_reasoning_for("claude-code-acp"), "");
        assert_eq!(
            loaded.recent_repos,
            vec![
                "/nonexistent/stale-repo".to_string(),
                repo_a.to_str().unwrap().to_string(),
            ]
        );
        // most_recent_valid_repo skips nonexistent paths and returns existing directory
        assert_eq!(
            loaded.most_recent_valid_repo().as_deref(),
            Some(repo_a.to_str().unwrap())
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_or_corrupt_config_falls_back_to_default() {
        let dir = temp_test_dir("corrupt");
        let missing = DesktopConfig::load_from_dir(&dir);
        assert_eq!(missing, DesktopConfig::default());

        fs::write(DesktopConfig::config_path(&dir), "{ not valid json").unwrap();
        let corrupt = DesktopConfig::load_from_dir(&dir);
        assert_eq!(corrupt, DesktopConfig::default());

        let _ = fs::remove_dir_all(&dir);
    }
}
