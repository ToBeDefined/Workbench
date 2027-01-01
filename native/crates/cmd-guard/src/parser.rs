use crate::walker::MAX_DEPTH;
use std::cell::RefCell;
use tree_sitter::{Language, Node, Parser};

thread_local! {
    static BASH_PARSER: RefCell<Option<Parser>> = const { RefCell::new(None) };
}

pub(crate) fn with_parser<R>(f: impl FnOnce(&mut Parser) -> R) -> Option<R> {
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

pub(crate) fn node_slice<'a>(node: Node<'a>, source: &'a str) -> &'a str {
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

pub(crate) fn token_text(node: Node<'_>, source: &str, depth: usize) -> (String, bool) {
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

pub(crate) fn is_assignment_token(text: &str) -> bool {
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
