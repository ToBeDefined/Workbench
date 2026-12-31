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

const DANGEROUS_PROGRAMS: [&str; 11] = [
    "sudo", "dd", "mkfs", "diskutil", "chmod", "chown", "chgrp", "rmdir", "shred", "srm", "reboot",
];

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

    let mut start_idx = 0;
    while start_idx < tokens.len() && is_assignment_token(&tokens[start_idx].0) {
        start_idx += 1;
        env_prefix = true;
    }

    if env_prefix || start_idx > 0 {
        ctx.add_signal("env_assignment_prefix");
    }
    let effective: Vec<(String, bool)> = tokens.into_iter().skip(start_idx).collect();
    if effective.is_empty() {
        return;
    }

    let program = effective[0].0.clone();
    let argv: Vec<String> = effective.iter().map(|(s, _)| s.clone()).collect();
    for t in &argv {
        if t.starts_with('-') && t.len() > 1 && ctx.flags.len() < 4_096 && !ctx.flags.contains(t) {
            ctx.flags.push(t.clone());
        }
        ctx.scan_urls_in_text(t);
    }

    if effective[0].1 || program.contains("$(") || program.contains('`') {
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
        subcommand = argv.iter().skip(1).find(|t| !t.starts_with('-')).cloned();
        if let Some(sub) = &subcommand {
            ctx.add_signal(format!("{program}:{sub}"));
            if program == "git" && sub == "push" {
                let force = argv.iter().any(|a| {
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
                if sub == "reset" && is_git_reset_hard(&argv) {
                    ctx.add_signal("git_reset_hard");
                }
                if sub == "rebase" {
                    ctx.add_signal("git_rebase");
                }
            }
        }
    }

    if program == "rm" || DANGEROUS_PROGRAMS.contains(&program.as_str()) {
        ctx.add_signal(format!("dangerous_program:{program}"));
    }
    if program == "rm" && is_rm_recursive_force(&argv) {
        ctx.add_signal("rm_rf");
    }

    if matches!(program.as_str(), "sh" | "bash" | "zsh") {
        if argv.iter().any(|a| a == "-c") {
            ctx.add_signal("shell_dash_c");
        }
        if node.parent().map(|p| p.kind()) == Some("pipeline") {
            ctx.add_signal("pipe_to_shell");
        }
        if let Some(pos) = argv.iter().position(|a| a == "-c")
            && let Some(script) = argv.get(pos + 1)
        {
            ctx.add_signal("nested_shell_script");
            if sub_scripts.len() < 512 {
                sub_scripts.push(script.clone());
            }
        }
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

    ctx.add_invocation(ShellInvocation {
        program,
        argv,
        subcommand,
    });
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
}
