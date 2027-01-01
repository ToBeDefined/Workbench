use crate::parser::{is_assignment_token, node_slice, token_text, with_parser};
use crate::rules::{
    DANGEROUS_PROGRAMS, extract_shell_dash_c, find_git_subcommand, has_inline_interpreter_flag,
    is_git_reset_hard, is_rm_recursive_force, normalize_program_name,
};
use crate::wrappers::{extract_find_exec_clauses, unwrap_prefix_wrapper};
use serde::Serialize;
use std::collections::HashSet;
use tree_sitter::Node;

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

struct WalkBudget {
    subscripts_used: usize,
    total_sub_bytes: usize,
}

pub(crate) struct WalkerCtx {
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

    pub(crate) fn add_signal(&mut self, s: impl Into<String>) {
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
