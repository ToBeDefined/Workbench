pub(crate) const DANGEROUS_PROGRAMS: [&str; 12] = [
    "sudo", "doas", "dd", "mkfs", "diskutil", "chmod", "chown", "chgrp", "rmdir", "shred", "srm",
    "reboot",
];

pub fn normalize_program_name(raw: &str) -> &str {
    let trimmed = raw.trim_end_matches('/');
    match trimmed.rsplit('/').next() {
        Some(base) if !base.is_empty() => base,
        _ => raw,
    }
}

pub(crate) fn find_git_subcommand(argv: &[String]) -> Option<(usize, String)> {
    let mut i = 1;
    while i < argv.len() {
        let arg = argv[i].as_str();
        if arg == "--" {
            return None;
        }
        if matches!(
            arg,
            "-C" | "-c"
                | "--git-dir"
                | "--work-tree"
                | "--namespace"
                | "--super-prefix"
                | "--config-env"
                | "--exec-path"
        ) {
            i += 2;
            continue;
        }
        if arg.starts_with('-') {
            i += 1;
            continue;
        }
        return Some((i, argv[i].clone()));
    }
    None
}

pub(crate) fn extract_shell_dash_c(argv: &[String]) -> (bool, Option<String>) {
    let mut has_dash_c = false;
    let mut i = 1;
    while i < argv.len() {
        let arg = argv[i].as_str();
        if arg == "--" || arg == "-" {
            if has_dash_c {
                return (true, argv.get(i + 1).cloned());
            }
            return (false, None);
        }
        if matches!(arg, "-o" | "+o" | "--rcfile" | "--init-file") {
            i += 2;
            continue;
        }
        if arg.starts_with("--") {
            i += 1;
            continue;
        }
        if arg.starts_with('-') && arg.len() > 1 {
            let flags = &arg[1..];
            if flags.contains('c') {
                has_dash_c = true;
            }
            if flags.contains('o') {
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if arg.starts_with('+') && arg.len() > 1 {
            if arg[1..].contains('o') {
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if has_dash_c {
            return (true, Some(argv[i].clone()));
        }
        return (false, None);
    }
    (has_dash_c, None)
}

pub(crate) fn has_inline_interpreter_flag(program: &str, argv: &[String]) -> bool {
    for arg in argv.iter().skip(1) {
        let a = arg.as_str();
        if a == "--" {
            break;
        }
        let matched = match program {
            "python" | "python3" => {
                a == "-c"
                    || (a.starts_with('-')
                        && !a.starts_with("--")
                        && a.len() > 1
                        && a[1..].contains('c'))
            }
            "node" => {
                matches!(a, "-e" | "--eval" | "-p" | "--print")
                    || a.starts_with("--eval=")
                    || a.starts_with("--print=")
                    || (a.starts_with('-')
                        && !a.starts_with("--")
                        && a.len() > 1
                        && a[1..].chars().any(|c| c == 'e' || c == 'p'))
            }
            "perl" => {
                matches!(a, "-e" | "-E")
                    || (a.starts_with('-')
                        && !a.starts_with("--")
                        && a.len() > 1
                        && a[1..].chars().any(|c| c == 'e' || c == 'E'))
            }
            "ruby" => {
                a == "-e"
                    || (a.starts_with('-')
                        && !a.starts_with("--")
                        && a.len() > 1
                        && a[1..].contains('e'))
            }
            "awk" => {
                matches!(a, "-e" | "--source")
                    || a.starts_with("--source=")
                    || (a.starts_with('-')
                        && !a.starts_with("--")
                        && a.len() > 1
                        && a[1..].contains('e'))
            }
            _ => false,
        };
        if matched {
            return true;
        }
    }
    false
}

pub fn is_rm_recursive_force(argv: &[String]) -> bool {
    let mut recursive = false;
    let mut force = false;
    for arg in argv.iter().skip(1) {
        if arg == "--" {
            break;
        }
        if arg == "--recursive" {
            recursive = true;
        } else if arg == "--force" {
            force = true;
        } else if arg.starts_with('-') && !arg.starts_with("--") && arg.len() > 1 {
            for ch in arg[1..].chars() {
                match ch {
                    'r' | 'R' => recursive = true,
                    'f' => force = true,
                    _ => {}
                }
            }
        }
    }
    recursive && force
}

pub fn is_git_reset_hard(argv: &[String]) -> bool {
    argv.iter()
        .skip(1)
        .take_while(|a| a.as_str() != "--")
        .any(|a| a == "--hard")
}
