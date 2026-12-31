use serde::Serialize;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::HashSet;
use std::time::Instant;
use tree_sitter::{Language, Node, Parser};

pub const ALGORITHM_VERSION: &str = "rust-cmd-guard-1";
pub const MAX_DEPTH: usize = 64;
pub const MAX_NODES: usize = 50_000;

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ShellInvocation {
    pub program: String,
    pub argv: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subcommand: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ShellAnalysis {
    pub parse_ok: bool,
    pub invocations: Vec<ShellInvocation>,
    pub redirect_targets: Vec<String>,
    pub network_urls: Vec<String>,
    pub flags: Vec<String>,
    pub risk_signals: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub control_operators: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub algorithm_version: String,
}

thread_local! {
    static BASH_PARSER: RefCell<Option<Parser>> = const { RefCell::new(None) };
}

fn with_parser<R>(f: impl FnOnce(&mut Parser) -> R) -> Option<R> {
    BASH_PARSER.with(|cell| {
        let mut guard = cell.borrow_mut();
        if guard.is_none() {
            let mut p = Parser::new();
            let lang: Language = tree_sitter_bash::LANGUAGE.into();
            if p.set_language(&lang).is_err() {
                return None;
            }
            *guard = Some(p);
        }
        guard.as_mut().map(f)
    })
}

fn node_slice<'a>(node: Node<'a>, source: &'a str) -> &'a str {
    node.utf8_text(source.as_bytes()).unwrap_or("")
}

fn unquote_shell_word(raw: &str) -> (String, bool) {
    let mut out = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut has_exp = false;
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if in_single {
            if c == '\'' {
                in_single = false;
            } else {
                out.push(c);
            }
            continue;
        }
        if in_double {
            if c == '"' {
                in_double = false;
            } else if c == '\\' {
                if let Some(next) = chars.next() {
                    out.push(next);
                }
            } else {
                if c == '$' || c == '`' {
                    has_exp = true;
                }
                out.push(c);
            }
            continue;
        }
        if c == '\'' {
            in_single = true;
        } else if c == '"' {
            in_double = true;
        } else if c == '\\' {
            if let Some(next) = chars.next() {
                out.push(next);
            }
        } else {
            if c == '$' || c == '`' {
                has_exp = true;
            }
            out.push(c);
        }
    }
    (out, has_exp)
}

fn token_text(node: Node<'_>, source: &str, depth: usize) -> (String, bool) {
    if depth > MAX_DEPTH {
        return (node_slice(node, source).to_string(), true);
    }
    let raw = node_slice(node, source);
    match node.kind() {
        "word" => unquote_shell_word(raw),
        "string" | "raw_string" => unquote_shell_word(raw),
        "escape_sequence" => {
            if raw.starts_with('\\') && raw.len() >= 2 {
                let rest = &raw[1..];
                (
                    rest.chars()
                        .next()
                        .map(|c| c.to_string())
                        .unwrap_or_default(),
                    false,
                )
            } else {
                (raw.to_string(), false)
            }
        }
        "concatenation" | "command_name" => {
            let mut text = String::new();
            let mut has_exp = false;
            let mut cursor = node.walk();
            for ch in node.named_children(&mut cursor) {
                let (t, e) = token_text(ch, source, depth + 1);
                text.push_str(&t);
                has_exp = has_exp || e;
            }
            (text, has_exp)
        }
        "command_substitution" | "simple_expansion" | "expansion" | "process_substitution" => {
            (raw.to_string(), true)
        }
        _ => (raw.to_string(), false),
    }
}

fn is_assignment_token(text: &str) -> bool {
    if let Some(eq) = text.find('=') {
        if eq == 0 {
            return false;
        }
        let name = &text[..eq];
        let mut chars = name.chars();
        let first = match chars.next() {
            Some(c) => c,
            None => return false,
        };
        return (first.is_ascii_alphabetic() || first == '_')
            && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
    }
    false
}

const DANGEROUS_PROGRAMS: [&str; 12] = [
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

fn find_git_subcommand(argv: &[String]) -> Option<(usize, String)> {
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

fn extract_shell_dash_c(argv: &[String]) -> (bool, Option<String>) {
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

fn has_inline_interpreter_flag(program: &str, argv: &[String]) -> bool {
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

fn unwrap_prefix_wrapper(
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

fn extract_find_exec_clauses(effective: &[(String, bool)]) -> (bool, Vec<&[(String, bool)]>) {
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

struct WalkBudget {
    subscripts_used: usize,
    total_sub_bytes: usize,
}

struct WalkerCtx {
    invocations: Vec<ShellInvocation>,
    redirect_targets: Vec<String>,
    network_urls: Vec<String>,
    flags: Vec<String>,
    risk_signals: Vec<String>,
    risk_set: HashSet<String>,
    operators: Vec<String>,
    parse_fail_reasons: Vec<String>,
    budget_exceeded: bool,
    visited_nodes: usize,
}

impl WalkerCtx {
    fn new() -> Self {
        Self {
            invocations: Vec::new(),
            redirect_targets: Vec::new(),
            network_urls: Vec::new(),
            flags: Vec::new(),
            risk_signals: Vec::new(),
            risk_set: HashSet::new(),
            operators: Vec::new(),
            parse_fail_reasons: Vec::new(),
            budget_exceeded: false,
            visited_nodes: 0,
        }
    }

    fn add_signal(&mut self, s: impl Into<String>) {
        let s = s.into();
        if self.risk_set.insert(s.clone()) {
            self.risk_signals.push(s);
        }
    }

    fn fail_reason(&mut self, r: &str) {
        if !self.parse_fail_reasons.iter().any(|x| x == r) && self.parse_fail_reasons.len() < 64 {
            self.parse_fail_reasons.push(r.to_string());
        }
    }

    fn add_invocation(&mut self, inv: ShellInvocation) {
        if self.invocations.len() < 4_096 {
            self.invocations.push(inv);
        }
    }

    fn scan_urls_in_text(&mut self, text: &str) {
        if self.network_urls.len() >= 4_096 {
            return;
        }
        let bytes = text.as_bytes();
        for scheme in ["https://", "http://"] {
            let sb = scheme.as_bytes();
            let mut i = 0;
            while i + sb.len() <= bytes.len() {
                if &bytes[i..i + sb.len()] == sb {
                    let mut end = i + sb.len();
                    while end < bytes.len() {
                        let b = bytes[end];
                        if b.is_ascii_whitespace()
                            || matches!(
                                b,
                                b'\''
                                    | b'"'
                                    | b'`'
                                    | b'\\'
                                    | b')'
                                    | b'<'
                                    | b'>'
                                    | b';'
                                    | b'|'
                                    | b'&'
                            )
                        {
                            break;
                        }
                        end += 1;
                    }
                    if let Ok(u) = std::str::from_utf8(&bytes[i..end])
                        && u.len() > scheme.len()
                        && self.network_urls.len() < 4_096
                        && !self.network_urls.iter().any(|x| x == u)
                    {
                        self.network_urls.push(u.to_string());
                    }
                    i = end;
                } else {
                    i += 1;
                }
            }
        }
    }
}

enum WorkItem<'a> {
    Node(Node<'a>, usize, usize),
    SubSource(String, usize),
}

fn analyze_command_tokens(
    tokens: &[(String, bool)],
    in_pipeline: bool,
    wrap_depth: usize,
    ctx: &mut WalkerCtx,
    sub_scripts: &mut Vec<String>,
) {
    if wrap_depth > MAX_DEPTH || ctx.visited_nodes >= MAX_NODES {
        ctx.budget_exceeded = true;
        return;
    }
    if wrap_depth > 0 {
        ctx.visited_nodes += 1;
    }

    let mut start_idx = 0;
    while start_idx < tokens.len() && is_assignment_token(&tokens[start_idx].0) {
        start_idx += 1;
    }

    if start_idx > 0 {
        ctx.add_signal("env_assignment_prefix");
    }
    let effective = &tokens[start_idx..];
    if effective.is_empty() {
        return;
    }

    let raw_program = effective[0].0.as_str();
    let program = normalize_program_name(raw_program).to_string();
    if raw_program.contains('/') {
        ctx.add_signal("non_basename_program");
    }

    let argv: Vec<String> = effective.iter().map(|(s, _)| s.clone()).collect();
    for t in &argv {
        if t.starts_with('-') && t.len() > 1 && ctx.flags.len() < 4_096 && !ctx.flags.contains(t) {
            ctx.flags.push(t.clone());
        }
        ctx.scan_urls_in_text(t);
    }

    if effective[0].1 || raw_program.contains("$(") || raw_program.contains('`') {
        ctx.add_signal("command_substitution");
        ctx.add_signal("dynamic_program_name");
    }
    for (_, has_exp) in effective.iter().skip(1) {
        if *has_exp {
            ctx.add_signal("variable_expansion");
        }
    }

    let mut subcommand: Option<String> = None;
    if matches!(program.as_str(), "git" | "npm" | "pnpm" | "glab" | "gh") {
        let sub_with_idx = if program == "git" {
            find_git_subcommand(&argv)
        } else {
            argv.iter()
                .enumerate()
                .skip(1)
                .take_while(|(_, t)| t.as_str() != "--")
                .find(|(_, t)| !t.starts_with('-'))
                .map(|(idx, t)| (idx, t.clone()))
        };
        if let Some((sub_idx, sub)) = sub_with_idx {
            ctx.add_signal(format!("{program}:{sub}"));
            if program == "git" && sub == "push" {
                let force = argv[sub_idx + 1..].iter().any(|a| {
                    a == "--force"
                        || a == "-f"
                        || a.starts_with("--force-with-lease")
                        || a.starts_with('+')
                });
                if force {
                    ctx.add_signal("git_force_push");
                }
            }
            if program == "git" {
                if sub == "clean" {
                    ctx.add_signal("git_clean");
                }
                if sub == "reset" && is_git_reset_hard(&argv[sub_idx..]) {
                    ctx.add_signal("git_reset_hard");
                }
                if sub == "rebase" {
                    ctx.add_signal("git_rebase");
                }
            }
            subcommand = Some(sub);
        }
    }

    if program == "rm" || DANGEROUS_PROGRAMS.contains(&program.as_str()) {
        ctx.add_signal(format!("dangerous_program:{program}"));
    }
    if program == "rm" && is_rm_recursive_force(&argv) {
        ctx.add_signal("rm_rf");
    }

    if matches!(
        program.as_str(),
        "sh" | "bash" | "zsh" | "dash" | "ash" | "ksh"
    ) {
        let (has_dash_c, script) = extract_shell_dash_c(&argv);
        if has_dash_c {
            ctx.add_signal("shell_dash_c");
        }
        if in_pipeline {
            ctx.add_signal("pipe_to_shell");
        }
        if let Some(script) = script {
            ctx.add_signal("nested_shell_script");
            if sub_scripts.len() < 512 {
                sub_scripts.push(script);
            }
        }
    }

    if matches!(
        program.as_str(),
        "python" | "python3" | "node" | "perl" | "ruby" | "awk"
    ) && has_inline_interpreter_flag(&program, &argv)
    {
        ctx.add_signal("inline_script_execution");
    }

    if program == "eval" {
        ctx.add_signal("eval_usage");
        let joined = argv.iter().skip(1).cloned().collect::<Vec<_>>().join(" ");
        if !joined.trim().is_empty() && sub_scripts.len() < 512 {
            ctx.add_signal("nested_shell_script");
            sub_scripts.push(joined);
        }
    }

    if argv.iter().any(|a| a == "--no-verify") {
        ctx.add_signal("no_verify_flag");
    }

    let is_prefix_wrapper = matches!(
        program.as_str(),
        "env"
            | "command"
            | "exec"
            | "builtin"
            | "nohup"
            | "nice"
            | "time"
            | "timeout"
            | "stdbuf"
            | "sudo"
            | "doas"
            | "xargs"
    );
    let is_find = program == "find";
    let program_for_unwrap = program.clone();

    ctx.add_invocation(ShellInvocation {
        program,
        argv,
        subcommand,
    });

    if is_prefix_wrapper {
        ctx.add_signal(format!("wrapper_program:{program_for_unwrap}"));
        if let Some(next_idx) =
            unwrap_prefix_wrapper(&program_for_unwrap, effective, sub_scripts, ctx)
        {
            let inner_in_pipeline = in_pipeline && program_for_unwrap != "xargs";
            analyze_command_tokens(
                &effective[next_idx..],
                inner_in_pipeline,
                wrap_depth + 1,
                ctx,
                sub_scripts,
            );
        }
    } else if is_find {
        let (has_exec, clauses) = extract_find_exec_clauses(effective);
        if has_exec {
            ctx.add_signal("wrapper_program:find");
            for clause in clauses {
                analyze_command_tokens(clause, false, wrap_depth + 1, ctx, sub_scripts);
            }
        }
    }
}

fn extract_command(
    node: Node<'_>,
    source: &str,
    ctx: &mut WalkerCtx,
    sub_scripts: &mut Vec<String>,
) {
    let mut tokens: Vec<(String, bool)> = Vec::new();
    let mut env_prefix = false;
    let mut name_node_id: Option<usize> = node.child_by_field_name("name").map(|n| n.id());

    let mut cursor = node.walk();
    let children: Vec<Node<'_>> = node.named_children(&mut cursor).collect();
    if name_node_id.is_none()
        && let Some(first) = children.first()
        && matches!(
            first.kind(),
            "word"
                | "string"
                | "raw_string"
                | "concatenation"
                | "command_substitution"
                | "simple_expansion"
                | "expansion"
        )
    {
        name_node_id = Some(first.id());
    }

    for ch in children {
        match ch.kind() {
            "variable_assignment" => {
                env_prefix = true;
                continue;
            }
            "file_redirect" | "heredoc_redirect" => continue,
            _ => {}
        }
        let is_name = name_node_id.map(|id| id == ch.id()).unwrap_or(false);
        let (t, has_exp) = token_text(ch, source, 0);
        if is_name {
            tokens.insert(0, (t, has_exp));
        } else {
            tokens.push((t, has_exp));
        }
    }

    if env_prefix {
        ctx.add_signal("env_assignment_prefix");
    }
    let in_pipeline = node.parent().map(|p| p.kind()) == Some("pipeline");
    analyze_command_tokens(&tokens, in_pipeline, 0, ctx, sub_scripts);
}

fn walk_into<'a>(
    tree: &'a tree_sitter::Tree,
    source: &'a str,
    ctx: &mut WalkerCtx,
    budget: &mut WalkBudget,
    base_sub_depth: usize,
) {
    let mut stack: Vec<WorkItem<'_>> = vec![WorkItem::Node(tree.root_node(), 0, base_sub_depth)];

    while let Some(item) = stack.pop() {
        match item {
            WorkItem::SubSource(code, sub_depth) => {
                if sub_depth > 16
                    || budget.subscripts_used >= 256
                    || budget.total_sub_bytes + code.len() > 1_000_000
                {
                    ctx.budget_exceeded = true;
                    continue;
                }
                let trimmed = code.trim();
                if trimmed.is_empty() {
                    continue;
                }
                budget.subscripts_used += 1;
                budget.total_sub_bytes += code.len();
                if let Some(sub_tree) = with_parser(|p| p.parse(trimmed, None)).flatten() {
                    let next_depth = sub_depth;
                    walk_into(&sub_tree, trimmed, ctx, budget, next_depth);
                }
            }
            WorkItem::Node(node, ast_depth, sub_depth) => {
                if ast_depth > MAX_DEPTH || sub_depth > 16 {
                    ctx.budget_exceeded = true;
                    continue;
                }
                if ctx.visited_nodes >= MAX_NODES {
                    ctx.budget_exceeded = true;
                    continue;
                }
                ctx.visited_nodes += 1;

                let kind = node.kind();
                let mut ac = node.walk();
                for ch in node.children(&mut ac) {
                    if !ch.is_named() {
                        let k = ch.kind();
                        if matches!(k, ";" | "&&" | "||" | "|" | "&")
                            && ctx.operators.len() < 16_384
                        {
                            ctx.operators.push(k.to_string());
                        }
                    }
                }

                match kind {
                    "command" => {
                        let mut subs: Vec<String> = Vec::new();
                        extract_command(node, source, ctx, &mut subs);
                        for s in subs {
                            stack.push(WorkItem::SubSource(s, sub_depth + 1));
                        }
                    }
                    "file_redirect" => {
                        let dest = node.child_by_field_name("destination").or_else(|| {
                            let mut c = node.walk();
                            node.named_children(&mut c).last()
                        });
                        if let Some(dnode) = dest {
                            let (txt, _) = token_text(dnode, source, 0);
                            if !txt.is_empty()
                                && ctx.redirect_targets.len() < 4_096
                                && !ctx.redirect_targets.contains(&txt)
                            {
                                ctx.redirect_targets.push(txt);
                            }
                        }
                        let raw = node_slice(node, source);
                        if raw.contains('>') {
                            ctx.add_signal("write_redirect");
                        }
                    }
                    "heredoc_redirect" => {
                        ctx.fail_reason("here-document syntax not analyzed by TS fallback");
                    }
                    "command_substitution" => {
                        ctx.fail_reason(
                            "command substitution ($() or backticks) requires deeper analysis",
                        );
                        ctx.add_signal("command_substitution");
                        let raw = node_slice(node, source);
                        let inner: Option<&str> =
                            if raw.starts_with("$(") && raw.ends_with(')') && raw.len() >= 3 {
                                Some(&raw[2..raw.len() - 1])
                            } else if raw.starts_with('`') && raw.ends_with('`') && raw.len() >= 2 {
                                Some(&raw[1..raw.len() - 1])
                            } else {
                                None // Unclosed/malformed substitution: never re-parse raw '$(...' as itself.
                            };
                        if let Some(body) = inner {
                            if body.trim().is_empty() || body == raw {
                                // nothing further to extract
                            } else {
                                stack.push(WorkItem::SubSource(body.to_string(), sub_depth + 1));
                            }
                        }
                        continue;
                    }
                    "process_substitution" => {
                        ctx.fail_reason("process substitution detected");
                        ctx.add_signal("process_substitution");
                        let raw = node_slice(node, source);
                        if raw.len() >= 3
                            && (raw.starts_with("<(") || raw.starts_with(">("))
                            && raw.ends_with(')')
                        {
                            let inner = &raw[2..raw.len() - 1];
                            if !inner.trim().is_empty() && inner != raw {
                                stack.push(WorkItem::SubSource(inner.to_string(), sub_depth + 1));
                            }
                        }
                        continue;
                    }
                    "simple_expansion" | "expansion" => {
                        ctx.fail_reason("variable expansion detected");
                        ctx.add_signal("variable_expansion");
                    }
                    _ => {}
                }

                let mut cursor = node.walk();
                let children: Vec<Node<'_>> = node.named_children(&mut cursor).collect();
                for ch in children.into_iter().rev() {
                    stack.push(WorkItem::Node(ch, ast_depth + 1, sub_depth));
                }
            }
        }
    }
}

pub fn analyze(source: &str) -> ShellAnalysis {
    if source.trim().is_empty() {
        return ShellAnalysis {
            parse_ok: false,
            invocations: Vec::new(),
            redirect_targets: Vec::new(),
            network_urls: Vec::new(),
            flags: Vec::new(),
            risk_signals: Vec::new(),
            control_operators: Some(Vec::new()),
            reason: Some("empty command".to_string()),
            algorithm_version: ALGORITHM_VERSION.to_string(),
        };
    }

    let parsed = with_parser(|p| p.parse(source, None)).flatten();
    let mut ctx = WalkerCtx::new();
    let mut budget = WalkBudget {
        subscripts_used: 0,
        total_sub_bytes: source.len(),
    };

    match parsed {
        Some(tree) => {
            let root_has_error = tree.root_node().has_error();
            walk_into(&tree, source, &mut ctx, &mut budget, 0);
            if root_has_error {
                ctx.fail_reason("bash AST contains ERROR nodes (syntax error)");
            }
        }
        None => {
            ctx.fail_reason("failed to parse command with tree-sitter");
            ctx.budget_exceeded = true;
        }
    }

    ctx.scan_urls_in_text(source);

    let operators_non_pipe: Vec<String> = ctx
        .operators
        .iter()
        .filter(|op| op.as_str() != "|")
        .cloned()
        .collect();
    if ctx
        .operators
        .iter()
        .any(|o| matches!(o.as_str(), "&&" | "||" | ";"))
    {
        ctx.add_signal("compound_command");
    }
    if ctx.operators.iter().any(|o| o == "&") {
        ctx.add_signal("background_job");
    }

    if ctx.budget_exceeded {
        ctx.add_signal("complexity_limit_exceeded");
    }

    let parse_ok = ctx.parse_fail_reasons.is_empty() && !ctx.budget_exceeded;
    let reason = if !parse_ok {
        Some(
            ctx.parse_fail_reasons
                .first()
                .cloned()
                .unwrap_or_else(|| "AST complexity limit exceeded".to_string()),
        )
    } else {
        None
    };

    let mut network_urls = ctx.network_urls;
    network_urls.dedup();

    ShellAnalysis {
        parse_ok,
        invocations: ctx.invocations,
        redirect_targets: ctx.redirect_targets,
        network_urls,
        flags: ctx.flags,
        risk_signals: ctx.risk_signals,
        control_operators: Some(operators_non_pipe),
        reason,
        algorithm_version: ALGORITHM_VERSION.to_string(),
    }
}

pub fn handle(params: &Value) -> Value {
    let source = params
        .as_str()
        .map(|s| s.to_string())
        .or_else(|| {
            params
                .get("source")
                .and_then(Value::as_str)
                .map(|s| s.to_string())
        })
        .or_else(|| {
            params
                .get("command")
                .and_then(Value::as_str)
                .map(|s| s.to_string())
        })
        .or_else(|| {
            params
                .get("cmd")
                .and_then(Value::as_str)
                .map(|s| s.to_string())
        })
        .unwrap_or_default();
    match serde_json::to_value(analyze(&source)) {
        Ok(v) => v,
        Err(e) => json!({ "parseOk": false, "error": e.to_string() }),
    }
}

pub fn handle_with_timing(params: &Value) -> (Value, u128) {
    let start = Instant::now();
    let out = handle(params);
    (out, start.elapsed().as_micros())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn has_signal(a: &ShellAnalysis, s: &str) -> bool {
        a.risk_signals.iter().any(|x| x == s)
    }

    #[test]
    fn quote_obfuscation_rm_is_expanded_and_flagged() {
        let a = analyze("r''m -rf /tmp/sandbox");
        assert!(
            a.parse_ok,
            "r''m should parse cleanly via AST concatenation"
        );
        assert_eq!(a.invocations[0].program, "rm");
        assert_eq!(a.invocations[0].argv[0], "rm");
        assert!(has_signal(&a, "dangerous_program:rm"));
        assert!(a.flags.contains(&"-rf".to_string()));
    }

    #[test]
    fn variable_concat_and_command_substitution_are_conservative_and_recursive() {
        let v = analyze("CMD='rm'; $CMD -rf /tmp/x");
        assert!(!v.parse_ok);
        assert!(has_signal(&v, "variable_expansion"));

        let s = analyze("$(echo rm) -rf /tmp/x");
        assert!(!s.parse_ok);
        assert!(has_signal(&s, "command_substitution"));
        // Inner $(echo rm) command is captured recursively via AST!
        assert!(
            s.invocations
                .iter()
                .any(|i| i.program == "echo" && i.argv.get(1).map(|x| x.as_str()) == Some("rm"))
        );
    }

    #[test]
    fn pipe_to_shell_and_eval_and_dash_c_are_flagged() {
        let p = analyze("curl https://example.com/install.sh | sh");
        assert!(has_signal(&p, "pipe_to_shell"));
        assert!(p.network_urls.iter().any(|u| u.contains("example.com")));

        let e = analyze("eval 'ls -la'");
        assert!(has_signal(&e, "eval_usage"));

        let b = analyze("bash -c 'rm -rf /tmp/xyz'");
        assert!(has_signal(&b, "shell_dash_c"));
        assert!(
            has_signal(&b, "dangerous_program:rm"),
            "nested bash -c script analyzed recursively: {:?}",
            b.risk_signals
        );
        assert!(
            has_signal(&b, "rm_rf"),
            "nested bash -c rm -rf should emit rm_rf: {:?}",
            b.risk_signals
        );
    }

    #[test]
    fn rm_recursive_force_variants_and_non_destructive_rm() {
        for cmd in [
            "rm -rf /tmp/a",
            "rm -r -f /tmp/a",
            "rm -Rf /tmp/a",
            "rm -fr /tmp/a",
            "rm -rvf /tmp/a",
            "rm --recursive --force /tmp/a",
            "rm --recursive -f /tmp/a",
            "rm -R --force /tmp/a",
            "rm -rf -- /tmp/a",
            "r''m -rf /tmp/sandbox",
            "sh -c 'rm -rf /tmp/a'",
        ] {
            let a = analyze(cmd);
            assert!(
                has_signal(&a, "dangerous_program:rm"),
                "{cmd} should emit dangerous_program:rm"
            );
            assert!(
                has_signal(&a, "rm_rf"),
                "{cmd} should emit rm_rf, got {:?}",
                a.risk_signals
            );
        }

        for cmd in [
            "rm -f /tmp/a",
            "rm -r /tmp/a",
            "rm /tmp/a",
            "rm -- -rf",
            "rm -r -- -f",
            "rm -f -- -r",
        ] {
            let a = analyze(cmd);
            assert!(
                has_signal(&a, "dangerous_program:rm"),
                "{cmd} should emit dangerous_program:rm"
            );
            assert!(
                !has_signal(&a, "rm_rf"),
                "{cmd} must NOT emit rm_rf, got {:?}",
                a.risk_signals
            );
        }
    }

    #[test]
    fn git_reset_hard_emits_distinct_signal() {
        for cmd in [
            "git reset --hard",
            "git reset --hard HEAD",
            "git reset --hard HEAD~1",
            "sh -c 'git reset --hard HEAD'",
        ] {
            let a = analyze(cmd);
            assert!(has_signal(&a, "git:reset"), "{cmd} should emit git:reset");
            assert!(
                has_signal(&a, "git_reset_hard"),
                "{cmd} should emit git_reset_hard, got {:?}",
                a.risk_signals
            );
        }

        for cmd in [
            "git reset --soft HEAD",
            "git reset HEAD~1",
            "git reset -- --hard",
        ] {
            let a = analyze(cmd);
            assert!(has_signal(&a, "git:reset"), "{cmd} should emit git:reset");
            assert!(
                !has_signal(&a, "git_reset_hard"),
                "{cmd} must NOT emit git_reset_hard, got {:?}",
                a.risk_signals
            );
        }
    }

    #[test]
    fn redirects_pipelines_and_git_force_push_captured() {
        let r = analyze(
            "echo 'hi there' > /tmp/out.log 2>> /tmp/err.log && git push --force origin main",
        );
        assert!(r.parse_ok, "unexpected reason: {:?}", r.reason);
        assert!(r.redirect_targets.contains(&"/tmp/out.log".to_string()));
        assert!(r.redirect_targets.contains(&"/tmp/err.log".to_string()));
        assert!(has_signal(&r, "write_redirect"));
        assert!(has_signal(&r, "compound_command"));
        assert!(has_signal(&r, "git_force_push"));
    }

    #[test]
    fn deep_ast_nesting_does_not_crash_and_returns_conservative_flag() {
        let deep_sub = format!("{}ls{}", "$(".repeat(400), ")".repeat(400));
        let a = analyze(&deep_sub);
        assert!(!a.parse_ok);

        let deep_paren = format!("{}ls{}", "(".repeat(500), ")".repeat(500));
        let b = analyze(&deep_paren);
        assert!(!b.parse_ok);
    }

    #[test]
    fn unclosed_nested_substitution_never_recurses_infinitely() {
        let s = "rm $HOME; cat  $(echo hi)  origin  main > /tmp/o; find  -la  status  $(echo h";
        let a = analyze(s);
        assert!(!a.parse_ok);
        let mut doubled = String::new();
        for _ in 0..200 {
            doubled.push_str("$(echo ");
        }
        doubled.push('x');
        let b = analyze(&doubled);
        assert!(!b.parse_ok);
    }

    #[test]
    fn p95_latency_under_2ms() {
        let samples = [
            "git status --short && git diff --stat",
            "ls -la src/ && grep -rn 'fn main' src/ | head -n 20",
            "cargo test --workspace --all-targets",
            "echo \"hello world\" > /tmp/out.txt",
            "git log --oneline -n 10",
            "cat package.json | head -n 30",
        ];
        // Warm up.
        for _ in 0..100 {
            for s in &samples {
                let _ = analyze(s);
            }
        }
        let mut times: Vec<f64> = Vec::new();
        for i in 0..3_000 {
            let cmd = samples[i % samples.len()];
            let t0 = Instant::now();
            let _ = analyze(cmd);
            times.push(t0.elapsed().as_secs_f64() * 1_000.0);
        }
        times.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let p50 = times[times.len() / 2];
        let p95 = times[(times.len() as f64 * 0.95) as usize];
        let p99 = times[(times.len() as f64 * 0.99) as usize];
        println!(
            "cmd-guard bench (n={}): p50={p50:.4}ms p95={p95:.4}ms p99={p99:.4}ms",
            times.len()
        );
        assert!(p95 < 2.0, "p95 latency {p95:.4}ms must be < 2ms");
    }

    #[test]
    fn path_normalization_catches_absolute_and_relative_paths() {
        let sudo = analyze("/usr/bin/sudo echo WB_AUDIT_MARKER");
        assert_eq!(sudo.invocations[0].program, "sudo");
        assert!(has_signal(&sudo, "dangerous_program:sudo"));
        assert!(has_signal(&sudo, "non_basename_program"));

        let git = analyze("/usr/bin/git push --force origin main");
        assert_eq!(git.invocations[0].program, "git");
        assert_eq!(git.invocations[0].subcommand.as_deref(), Some("push"));
        assert!(has_signal(&git, "git:push"));
        assert!(has_signal(&git, "git_force_push"));

        let sh = analyze("/bin/sh -c 'rm -rf /tmp/x'");
        assert_eq!(sh.invocations[0].program, "sh");
        assert!(has_signal(&sh, "shell_dash_c"));
        assert!(has_signal(&sh, "nested_shell_script"));
        assert!(has_signal(&sh, "rm_rf"));

        for rel in ["./rm -rf /tmp/x", "../bin/rm -rf /tmp/x"] {
            let r = analyze(rel);
            assert_eq!(r.invocations[0].program, "rm");
            assert!(has_signal(&r, "dangerous_program:rm"));
            assert!(has_signal(&r, "rm_rf"));
        }
    }

    #[test]
    fn launcher_wrappers_are_unwrapped_recursively() {
        let cases = [
            ("env rm -rf /tmp/x", "wrapper_program:env", "rm_rf"),
            (
                "env -i FOO=1 /usr/bin/rm -rf /tmp/x",
                "wrapper_program:env",
                "rm_rf",
            ),
            ("env -S 'rm -rf /tmp/x'", "wrapper_program:env", "rm_rf"),
            (
                "command git push --force origin main",
                "wrapper_program:command",
                "git_force_push",
            ),
            (
                "exec sudo echo hi",
                "wrapper_program:exec",
                "dangerous_program:sudo",
            ),
            (
                "builtin eval 'sudo id'",
                "wrapper_program:builtin",
                "dangerous_program:sudo",
            ),
            (
                "nohup nice -n 10 /usr/bin/rm -rf /tmp/x",
                "wrapper_program:nohup",
                "rm_rf",
            ),
            (
                "time -p sudo id",
                "wrapper_program:time",
                "dangerous_program:sudo",
            ),
            (
                "timeout -s KILL 5s rm -rf /tmp/x",
                "wrapper_program:timeout",
                "rm_rf",
            ),
            (
                "stdbuf -oL -eL sudo id",
                "wrapper_program:stdbuf",
                "dangerous_program:sudo",
            ),
            (
                "sudo -u root FOO=1 rm -rf /tmp/x",
                "wrapper_program:sudo",
                "rm_rf",
            ),
            (
                "doas -u root rm -rf /tmp/x",
                "wrapper_program:doas",
                "rm_rf",
            ),
            ("xargs -0 -I{} rm -rf {}", "wrapper_program:xargs", "rm_rf"),
            (
                "xargs -n 1 sudo rm -rf",
                "wrapper_program:xargs",
                "dangerous_program:sudo",
            ),
            (
                "find /tmp -name '*.log' -exec rm -rf {} +",
                "wrapper_program:find",
                "rm_rf",
            ),
            (
                "find . -type f -execdir /usr/bin/chmod 777 {} \\;",
                "wrapper_program:find",
                "dangerous_program:chmod",
            ),
            (
                "env -i command /usr/bin/git push --force origin main",
                "wrapper_program:command",
                "git_force_push",
            ),
        ];

        for (cmd, expected_wrapper, expected_inner) in cases {
            let a = analyze(cmd);
            assert!(
                has_signal(&a, expected_wrapper),
                "{cmd} should emit {expected_wrapper}, got {:?}",
                a.risk_signals
            );
            assert!(
                has_signal(&a, expected_inner),
                "{cmd} should emit {expected_inner}, got {:?}",
                a.risk_signals
            );
        }

        // Safe `find` without -exec should not emit wrapper_program:find
        let safe_find = analyze("find . -name '*.rs'");
        assert!(!has_signal(&safe_find, "wrapper_program:find"));
    }

    #[test]
    fn deeply_nested_wrappers_exceed_budget_and_fail_closed() {
        let deep = format!("{}ls", "env ".repeat(MAX_DEPTH + 10));
        let a = analyze(&deep);
        assert!(
            !a.parse_ok,
            "wrapper chain exceeding MAX_DEPTH must fail closed"
        );
        assert!(has_signal(&a, "complexity_limit_exceeded"));
    }

    #[test]
    fn shell_combined_short_flags_and_options_extract_nested_scripts() {
        for cmd in [
            "sh -lc 'sudo echo WB_AUDIT_MARKER'",
            "bash -xc 'sudo echo WB_AUDIT_MARKER'",
            "zsh -lc 'sudo echo WB_AUDIT_MARKER'",
            "dash -ec 'sudo echo WB_AUDIT_MARKER'",
            "ash -lc 'sudo echo WB_AUDIT_MARKER'",
            "ksh -xc 'sudo echo WB_AUDIT_MARKER'",
            "bash -euo pipefail -c 'sudo echo WB_AUDIT_MARKER'",
            "bash --rcfile /tmp/rc -lc 'sudo echo WB_AUDIT_MARKER'",
            "bash --init-file /tmp/init -xc 'sudo echo WB_AUDIT_MARKER'",
            "sh -lc -- 'sudo echo WB_AUDIT_MARKER'",
            "env /bin/sh -lc 'sudo echo WB_AUDIT_MARKER'",
        ] {
            let a = analyze(cmd);
            assert!(
                has_signal(&a, "shell_dash_c"),
                "{cmd} should emit shell_dash_c"
            );
            assert!(
                has_signal(&a, "nested_shell_script"),
                "{cmd} should emit nested_shell_script"
            );
            assert!(
                has_signal(&a, "dangerous_program:sudo"),
                "{cmd} should recursively detect sudo, got {:?}",
                a.risk_signals
            );
        }

        // Missing script argument still emits shell_dash_c safely
        let missing = analyze("sh -c");
        assert!(has_signal(&missing, "shell_dash_c"));
        assert!(!has_signal(&missing, "nested_shell_script"));

        // Options after `--` are not treated as -c
        let after_dd = analyze("sh -- -c 'sudo id'");
        assert!(!has_signal(&after_dd, "shell_dash_c"));

        // Normal script invocation without -c
        let script = analyze("bash script.sh");
        assert!(!has_signal(&script, "shell_dash_c"));
    }

    #[test]
    fn git_global_options_are_skipped_before_subcommand() {
        for cmd in [
            "git -C . push --force origin main",
            "git -C. push --force origin main",
            "git -c user.name=audit push --force origin main",
            "git --git-dir /tmp/r push --force origin main",
            "git --git-dir=/tmp/r push --force origin main",
            "git --work-tree /tmp/wt push --force origin main",
            "git --namespace ns push --force origin main",
            "git --super-prefix sub/ push --force origin main",
            "git --config-env key=ENV push --force origin main",
            "git --exec-path /usr/lib/git-core push --force origin main",
            "command /usr/bin/git -C . push --force origin main",
        ] {
            let a = analyze(cmd);
            assert!(
                has_signal(&a, "git:push"),
                "{cmd} should emit git:push, got {:?}",
                a.risk_signals
            );
            assert!(
                has_signal(&a, "git_force_push"),
                "{cmd} should emit git_force_push, got {:?}",
                a.risk_signals
            );
        }

        let reset = analyze("git -C /tmp -c core.autocrlf=false reset --hard HEAD");
        assert!(has_signal(&reset, "git:reset"));
        assert!(has_signal(&reset, "git_reset_hard"));

        let status = analyze("git -C . status");
        assert_eq!(status.invocations[0].subcommand.as_deref(), Some("status"));
        assert!(has_signal(&status, "git:status"));
    }

    #[test]
    fn inline_interpreters_emit_inline_script_execution() {
        for cmd in [
            "python -c 'import os; os.system(\"id\")'",
            "python3 -c 'print(1)'",
            "/usr/bin/python3 -u -c 'print(1)'",
            "node -e 'console.log(1)'",
            "node --eval='console.log(1)'",
            "perl -e 'system(\"id\")'",
            "ruby -e 'system(\"id\")'",
            "awk -e 'BEGIN { system(\"id\") }'",
        ] {
            let a = analyze(cmd);
            assert!(
                has_signal(&a, "inline_script_execution"),
                "{cmd} should emit inline_script_execution, got {:?}",
                a.risk_signals
            );
        }

        for safe in ["python3 script.py", "node app.js", "perl -- -e"] {
            let a = analyze(safe);
            assert!(
                !has_signal(&a, "inline_script_execution"),
                "{safe} should NOT emit inline_script_execution, got {:?}",
                a.risk_signals
            );
        }
    }
}
