use crate::parser::is_assignment_token;
use crate::walker::WalkerCtx;

pub(crate) fn unwrap_prefix_wrapper(
    program: &str,
    effective: &[(String, bool)],
    sub_scripts: &mut Vec<String>,
    ctx: &mut WalkerCtx,
) -> Option<usize> {
    let mut i = 1;
    let len = effective.len();
    match program {
        "env" => {
            while i < len {
                let arg = effective[i].0.as_str();
                if arg == "--" {
                    i += 1;
                    break;
                }
                if matches!(arg, "-u" | "--unset" | "-C" | "--chdir" | "-P" | "-a") {
                    i += 2;
                    continue;
                }
                if matches!(arg, "-S" | "--split-string") {
                    if let Some((script, _)) = effective.get(i + 1) {
                        ctx.add_signal("nested_shell_script");
                        if sub_scripts.len() < 512 {
                            sub_scripts.push(script.clone());
                        }
                    }
                    i += 2;
                    continue;
                }
                if let Some(script) = arg
                    .strip_prefix("--split-string=")
                    .or_else(|| arg.strip_prefix("-S"))
                {
                    if !script.is_empty() {
                        ctx.add_signal("nested_shell_script");
                        if sub_scripts.len() < 512 {
                            sub_scripts.push(script.to_string());
                        }
                    }
                    i += 1;
                    continue;
                }
                if arg == "-" || arg.starts_with('-') {
                    i += 1;
                    continue;
                }
                if is_assignment_token(arg) {
                    ctx.add_signal("env_assignment_prefix");
                    i += 1;
                    continue;
                }
                break;
            }
            while i < len && is_assignment_token(&effective[i].0) {
                ctx.add_signal("env_assignment_prefix");
                i += 1;
            }
        }
        "command" => {
            while i < len {
                let arg = effective[i].0.as_str();
                if arg == "--" {
                    i += 1;
                    break;
                }
                if arg.starts_with('-') && arg.len() > 1 {
                    i += 1;
                    continue;
                }
                break;
            }
        }
        "exec" => {
            while i < len {
                let arg = effective[i].0.as_str();
                if arg == "--" {
                    i += 1;
                    break;
                }
                if arg == "-a" {
                    i += 2;
                    continue;
                }
                if arg.starts_with('-') && arg.len() > 1 {
                    i += 1;
                    continue;
                }
                break;
            }
        }
        "builtin" | "nohup" => {
            if i < len && effective[i].0 == "--" {
                i += 1;
            }
        }
        "nice" => {
            while i < len {
                let arg = effective[i].0.as_str();
                if arg == "--" {
                    i += 1;
                    break;
                }
                if matches!(arg, "-n" | "--adjustment") {
                    i += 2;
                    continue;
                }
                if arg.starts_with('-')
                    || (arg.starts_with('+') && arg[1..].chars().all(|c| c.is_ascii_digit()))
                {
                    i += 1;
                    continue;
                }
                break;
            }
        }
        "time" => {
            while i < len {
                let arg = effective[i].0.as_str();
                if arg == "--" {
                    i += 1;
                    break;
                }
                if matches!(arg, "-f" | "-o" | "--format" | "--output") {
                    i += 2;
                    continue;
                }
                if arg.starts_with('-') && arg.len() > 1 {
                    i += 1;
                    continue;
                }
                break;
            }
        }
        "timeout" => {
            while i < len {
                let arg = effective[i].0.as_str();
                if arg == "--" {
                    i += 1;
                    break;
                }
                if matches!(arg, "-k" | "--kill-after" | "-s" | "--signal") {
                    i += 2;
                    continue;
                }
                if arg.starts_with('-') && arg.len() > 1 {
                    i += 1;
                    continue;
                }
                break;
            }
            // Skip the required <duration> positional argument.
            if i < len {
                i += 1;
            }
        }
        "stdbuf" => {
            while i < len {
                let arg = effective[i].0.as_str();
                if arg == "--" {
                    i += 1;
                    break;
                }
                if matches!(arg, "-i" | "-o" | "-e" | "--input" | "--output" | "--error") {
                    i += 2;
                    continue;
                }
                if arg.starts_with('-') && arg.len() > 1 {
                    i += 1;
                    continue;
                }
                break;
            }
        }
        "sudo" => {
            while i < len {
                let arg = effective[i].0.as_str();
                if arg == "--" {
                    i += 1;
                    break;
                }
                if matches!(
                    arg,
                    "-u" | "-g"
                        | "-C"
                        | "-D"
                        | "-h"
                        | "-p"
                        | "-r"
                        | "-t"
                        | "-T"
                        | "-U"
                        | "-R"
                        | "--user"
                        | "--group"
                        | "--close-from"
                        | "--chdir"
                        | "--host"
                        | "--prompt"
                        | "--role"
                        | "--type"
                        | "--command-timeout"
                        | "--other-user"
                        | "--chroot"
                ) {
                    i += 2;
                    continue;
                }
                if arg.starts_with('-') && arg.len() > 1 {
                    i += 1;
                    continue;
                }
                break;
            }
            while i < len && is_assignment_token(&effective[i].0) {
                ctx.add_signal("env_assignment_prefix");
                i += 1;
            }
        }
        "doas" => {
            while i < len {
                let arg = effective[i].0.as_str();
                if arg == "--" {
                    i += 1;
                    break;
                }
                if matches!(arg, "-C" | "-u") {
                    i += 2;
                    continue;
                }
                if arg.starts_with('-') && arg.len() > 1 {
                    i += 1;
                    continue;
                }
                break;
            }
        }
        "xargs" => {
            while i < len {
                let arg = effective[i].0.as_str();
                if arg == "--" {
                    i += 1;
                    break;
                }
                if matches!(
                    arg,
                    "-a" | "-d"
                        | "-E"
                        | "-e"
                        | "-I"
                        | "-L"
                        | "-l"
                        | "-n"
                        | "-P"
                        | "-s"
                        | "-R"
                        | "--arg-file"
                        | "--delimiter"
                        | "--eof"
                        | "--replace"
                        | "--max-lines"
                        | "--max-args"
                        | "--max-procs"
                        | "--max-chars"
                        | "--process-slot-var"
                ) {
                    i += 2;
                    continue;
                }
                if arg.starts_with('-') && arg.len() > 1 {
                    i += 1;
                    continue;
                }
                break;
            }
        }
        _ => return None,
    }
    if i < len { Some(i) } else { None }
}

pub(crate) fn extract_find_exec_clauses(
    effective: &[(String, bool)],
) -> (bool, Vec<&[(String, bool)]>) {
    let mut found = false;
    let mut clauses = Vec::new();
    let mut i = 1;
    while i < effective.len() {
        let arg = effective[i].0.as_str();
        if matches!(arg, "-exec" | "-execdir" | "-ok" | "-okdir") {
            found = true;
            let start = i + 1;
            let mut end = start;
            while end < effective.len() && !matches!(effective[end].0.as_str(), ";" | "+") {
                end += 1;
            }
            if end > start {
                clauses.push(&effective[start..end]);
            }
            i = if end < effective.len() { end + 1 } else { end };
        } else {
            i += 1;
        }
    }
    (found, clauses)
}
