use aho_corasick::AhoCorasick;
use regex::{Regex, RegexSet};
use std::borrow::Cow;
use std::sync::OnceLock;

fn prefilter() -> &'static AhoCorasick {
    static AC: OnceLock<AhoCorasick> = OnceLock::new();
    AC.get_or_init(|| {
        AhoCorasick::new([
            "error",
            "Error",
            "warning",
            "warning:",
            "FAIL",
            "fail",
            "✕",
            "✗",
            "✘",
            "XCTAssert",
            "AssertionError",
            "Exception",
            "exception",
            "e: file://",
            "w: file://",
            "at ",
        ])
        .expect("aho-corasick prefilter build")
    })
}

pub(crate) fn re_m1() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"(?i)([^\s():]+\.[A-Za-z]{1,8}):(\d+)(?::(\d+))?[^:\n]{0,40}:\s*(error|warning|note)\b:?\s*(.+)").unwrap())
}

pub(crate) fn re_mkotlin() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(r"(?i)^(e|w):\s+file://([^\s:]+):?\s*\((\d+)(?:,\s*(\d+))?\)[:\s]+(.+)").unwrap()
    })
}

pub(crate) fn re_mplain() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(r"(?:^|\s)\*{0,3}(error|fatal error|Error)\*{0,3}:\s*(.+)").unwrap()
    })
}

pub(crate) fn re_f1() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(r"(?i)^\s*(?:FAIL|✕|✗|✘|FAILED)\s+(?:.*\s)?([^:]+):\s*(.+)").unwrap()
    })
}

pub(crate) fn re_f2() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"(XCTAssert[A-Za-z0-9_]+\s+failed[^:]*:\s*.*|AssertionError(?:\s*\[[^\]]+\])?:\s*.*|Test .+ failed:\s*.*)$").unwrap())
}

fn re_extract_code() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(r"\b(?:TS\d{3,5}|[A-Z]{2,10}\d{3,6})\b|\[[A-Z][0-9]{3,5}\]").unwrap()
    })
}

pub(crate) fn re_exception_class() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"(?:[A-Za-z_$][A-Za-z0-9_$]*\.)*[A-Za-z_$][A-Za-z0-9_$]*(?:Exception|Error|Throwable)\b").unwrap())
}

const NORM_PATTERNS: [&str; 12] = [
    r"\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:?\d{2})?",
    r"\b\d{2}:\d{2}:\d{2}(?:\.\d+)?\b",
    r#"(?:/private)?/var/folders/[^\s:'")]+"#,
    r#"/tmp/[^\s:'")]+"#,
    r"file://",
    r#"/Users/[^/\s'"]+|/home/[^/\s'"]+"#,
    r"(\.[A-Za-z]{1,8})[:(]\d+(?::\d+)?\)?",
    r"(?i)\bline\s+\d+\b",
    r"(?i)[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}",
    r"(?i)0x[0-9a-f]{4,}",
    r"(?i)\b[0-9a-f]{16,}\b",
    r"\s+",
];

const NORM_REPS: [&str; 12] = [
    "<TS>",
    "<TIME>",
    "<TMP>",
    "<TMP>",
    "",
    "<HOME>",
    "${1}:<LINE>",
    "line <LINE>",
    "<UUID>",
    "<HEX>",
    "<HEX>",
    " ",
];

fn norm_regex_set() -> &'static RegexSet {
    static SET: OnceLock<RegexSet> = OnceLock::new();
    SET.get_or_init(|| RegexSet::new(NORM_PATTERNS).expect("norm regex set"))
}

fn norm_res() -> &'static Vec<Regex> {
    static RS: OnceLock<Vec<Regex>> = OnceLock::new();
    RS.get_or_init(|| {
        NORM_PATTERNS
            .into_iter()
            .map(|p| Regex::new(p).unwrap())
            .collect()
    })
}

fn needs_whitespace_collapse(s: &str) -> bool {
    let mut prev_space = false;
    for ch in s.chars() {
        if ch == ' ' {
            if prev_space {
                return true;
            }
            prev_space = true;
        } else if ch.is_whitespace() {
            return true;
        } else {
            prev_space = false;
        }
    }
    false
}

fn is_ascii_lowercase_only(s: &str) -> bool {
    s.is_ascii() && s.bytes().all(|b| !b.is_ascii_uppercase())
}

pub(crate) fn normalize_log_line_cow(line: &str) -> Cow<'_, str> {
    let matches = norm_regex_set().matches(line);
    if !matches.matched_any() {
        let trimmed = line.trim();
        return if is_ascii_lowercase_only(trimmed) {
            Cow::Borrowed(trimmed)
        } else {
            Cow::Owned(trimmed.to_lowercase())
        };
    }

    let mut work: Cow<'_, str> = Cow::Borrowed(line);
    let res = norm_res();
    for idx in matches.iter() {
        if idx == 11 && !needs_whitespace_collapse(&work) {
            continue;
        }
        if let Cow::Owned(owned) = res[idx].replace_all(&work, NORM_REPS[idx]) {
            work = Cow::Owned(owned);
        }
    }

    match work {
        Cow::Borrowed(b) => {
            let trimmed = b.trim();
            if is_ascii_lowercase_only(trimmed) {
                Cow::Borrowed(trimmed)
            } else {
                Cow::Owned(trimmed.to_lowercase())
            }
        }
        Cow::Owned(owned) => {
            let trimmed = owned.trim();
            if is_ascii_lowercase_only(trimmed) {
                if trimmed.len() == owned.len() {
                    Cow::Owned(owned)
                } else {
                    Cow::Owned(trimmed.to_string())
                }
            } else {
                Cow::Owned(trimmed.to_lowercase())
            }
        }
    }
}

pub fn normalize_log_line_for_signature(line: &str) -> String {
    normalize_log_line_cow(line).into_owned()
}

pub(crate) fn extract_code(message: &str) -> Option<String> {
    let m = re_extract_code().find(message)?;
    let t = m.as_str();
    let cleaned = t.trim_start_matches('[').trim_end_matches(']');
    if cleaned.starts_with("TS") && cleaned[2..].bytes().all(|b| b.is_ascii_digit()) {
        return Some(cleaned.to_string());
    }
    if cleaned.len() >= 4 {
        let split = cleaned
            .find(|c: char| c.is_ascii_digit())
            .unwrap_or(cleaned.len());
        let (letters, digits) = cleaned.split_at(split);
        if !letters.is_empty()
            && letters.bytes().all(|b| b.is_ascii_uppercase())
            && digits.len() >= 3
        {
            return Some(cleaned.to_string());
        }
    }
    None
}

pub(crate) fn relative_tail(file: &str, keep: usize) -> String {
    let parts: Vec<&str> = file.split('/').filter(|p| !p.is_empty()).collect();
    if parts.len() <= keep {
        return parts.join("/");
    }
    parts[parts.len() - keep..].join("/")
}

pub(crate) fn is_interesting(line: &str) -> bool {
    prefilter().is_match(line)
}

pub(crate) fn extract_top_stack_symbol(line: &str) -> Option<String> {
    let t = line.trim_start();
    if let Some(rest) = t.strip_prefix("at ") {
        let sym = rest.split('(').next().unwrap_or(rest).trim();
        if !sym.is_empty() {
            return Some(sym.to_string());
        }
    }
    // Swift stack frame like `3   MyApp  0x000000010...  Foo.bar() + 40`
    if t.starts_with('#')
        || t.chars()
            .next()
            .map(|c| c.is_ascii_digit())
            .unwrap_or(false)
            && t.contains(" 0x")
    {
        let parts: Vec<&str> = t.split_whitespace().collect();
        for p in parts {
            if p.contains('.') && !p.starts_with("0x") {
                return Some(p.to_string());
            }
        }
    }
    None
}
