use aho_corasick::AhoCorasick;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::OnceLock;
use std::time::Instant;

pub const ALGORITHM_VERSION: &str = "rust-log-digest-1";

fn default_max_diagnostics() -> usize {
    100
}
fn default_max_failures() -> usize {
    100
}
fn default_tail_lines() -> usize {
    30
}
fn default_context_lines() -> usize {
    5
}
fn default_max_line_bytes() -> usize {
    16 * 1024
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DigestLimits {
    #[serde(default = "default_max_diagnostics", alias = "max_diagnostics")]
    pub max_diagnostics: usize,
    #[serde(default = "default_max_failures", alias = "max_failures")]
    pub max_failures: usize,
    #[serde(default = "default_tail_lines", alias = "tail_lines")]
    pub tail_lines: usize,
    #[serde(default = "default_context_lines", alias = "context_lines")]
    pub context_lines: usize,
    #[serde(default = "default_max_line_bytes", alias = "max_line_bytes")]
    pub max_line_bytes: usize,
}

impl Default for DigestLimits {
    fn default() -> Self {
        Self {
            max_diagnostics: default_max_diagnostics(),
            max_failures: default_max_failures(),
            tail_lines: default_tail_lines(),
            context_lines: default_context_lines(),
            max_line_bytes: default_max_line_bytes(),
        }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LogDiagnostic {
    pub severity: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u64>,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LogFailure {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RootCauseGroup {
    pub signature: String,
    pub sample_message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    pub count: u64,
}

#[derive(Debug, Clone, Serialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct ErrorContextWindow {
    pub before: Vec<String>,
    pub line: String,
    pub after: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogDigestResult {
    pub diagnostics: Vec<LogDiagnostic>,
    pub failures: Vec<LogFailure>,
    pub tail: Vec<String>,
    pub total_lines: u64,
    pub summary: String,
    pub signature_hash: String,
    pub algorithm_version: String,
    pub error_count: u64,
    pub warning_count: u64,
    pub root_causes: Vec<RootCauseGroup>,
    pub first_error_context: ErrorContextWindow,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exception_class: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_error_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_error_file_relative: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub top_stack_symbol: Option<String>,
    pub bytes_read: u64,
    pub io_error: Option<String>,
    pub extra_markers: Vec<String>,
}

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

fn re_m1() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"(?i)([^\s():]+\.[A-Za-z]{1,8}):(\d+)(?::(\d+))?[^:\n]{0,40}:\s*(error|warning|note)\b:?\s*(.+)").unwrap())
}

fn re_mkotlin() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(r"(?i)^(e|w):\s+file://([^\s:]+):?\s*\((\d+)(?:,\s*(\d+))?\)[:\s]+(.+)").unwrap()
    })
}

fn re_mplain() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(r"(?:^|\s)\*{0,3}(error|fatal error|Error)\*{0,3}:\s*(.+)").unwrap()
    })
}

fn re_f1() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(r"(?i)^\s*(?:FAIL|✕|✗|✘|FAILED)\s+(?:.*\s)?([^:]+):\s*(.+)").unwrap()
    })
}

fn re_f2() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"(XCTAssert[A-Za-z0-9_]+\s+failed[^:]*:\s*.*|AssertionError(?:\s*\[[^\]]+\])?:\s*.*|Test .+ failed:\s*.*)$").unwrap())
}

fn re_extract_code() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(r"\b(?:TS\d{3,5}|[A-Z]{2,10}\d{3,6})\b|\[[A-Z][0-9]{3,5}\]").unwrap()
    })
}

fn re_exception_class() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"(?:[A-Za-z_$][A-Za-z0-9_$]*\.)*[A-Za-z_$][A-Za-z0-9_$]*(?:Exception|Error|Throwable)\b").unwrap())
}

fn norm_res() -> &'static Vec<Regex> {
    static RS: OnceLock<Vec<Regex>> = OnceLock::new();
    RS.get_or_init(|| {
        [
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
        ]
        .into_iter()
        .map(|p| Regex::new(p).unwrap())
        .collect()
    })
}

pub fn normalize_log_line_for_signature(line: &str) -> String {
    let mut s = line.to_string();
    let reps = [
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
    for (re, rep) in norm_res().iter().zip(reps.iter()) {
        s = re.replace_all(&s, *rep).into_owned();
    }
    s.trim().to_lowercase()
}

fn extract_code(message: &str) -> Option<String> {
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

fn relative_tail(file: &str, keep: usize) -> String {
    let parts: Vec<&str> = file.split('/').filter(|p| !p.is_empty()).collect();
    if parts.len() <= keep {
        return parts.join("/");
    }
    parts[parts.len() - keep..].join("/")
}

fn is_interesting(line: &str) -> bool {
    prefilter().is_match(line)
}

fn extract_top_stack_symbol(line: &str) -> Option<String> {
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

/// Bounded line reader that never allocates beyond max_line_bytes even for a multi-hundred-MB single line.
fn read_bounded_line<R: BufRead>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    max_bytes: usize,
) -> io::Result<(bool, bool, u64)> {
    buf.clear();
    let mut consumed_total: u64 = 0;
    let mut found_any = false;
    let mut ended_with_newline = false;
    loop {
        let available = match reader.fill_buf() {
            Ok(a) => a,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if available.is_empty() {
            return Ok((found_any, ended_with_newline, consumed_total));
        }
        let nl_pos = memchr::memchr(b'\n', available);
        let take_end = nl_pos.unwrap_or(available.len());
        let room = max_bytes.saturating_sub(buf.len());
        let append_len = take_end.min(room);
        if append_len > 0 {
            buf.extend_from_slice(&available[..append_len]);
        }
        let consume_len = if let Some(pos) = nl_pos {
            pos + 1
        } else {
            available.len()
        };
        consumed_total += consume_len as u64;
        found_any = true;
        ended_with_newline = nl_pos.is_some();
        reader.consume(consume_len);
        if nl_pos.is_some() {
            return Ok((true, true, consumed_total));
        }
    }
}

pub fn digest_reader<R: BufRead>(mut reader: R, limits: DigestLimits) -> LogDigestResult {
    let mut diagnostics: Vec<LogDiagnostic> = Vec::new();
    let mut failures: Vec<LogFailure> = Vec::new();
    let mut extra_markers: Vec<String> = Vec::new();
    let mut tail_ring: VecDeque<String> = VecDeque::with_capacity(limits.tail_lines.max(1));
    let mut pre_error_ring: VecDeque<String> = VecDeque::with_capacity(limits.context_lines.max(1));

    let mut root_map: HashMap<String, usize> = HashMap::new();
    let mut root_causes: Vec<RootCauseGroup> = Vec::new();

    let mut total_lines: u64 = 0;
    let mut bytes_read: u64 = 0;
    let mut last_line_newline = false;
    let mut error_count: u64 = 0;
    let mut warning_count: u64 = 0;
    let mut first_error_context = ErrorContextWindow::default();
    let mut first_error_captured = false;
    let mut context_after_needed = limits.context_lines;
    let mut exception_class: Option<String> = None;
    let mut top_stack_symbol: Option<String> = None;
    let mut io_error: Option<String> = None;

    let mut line_buf: Vec<u8> = Vec::with_capacity(4096);

    loop {
        let (has_data, nl, consumed) =
            match read_bounded_line(&mut reader, &mut line_buf, limits.max_line_bytes) {
                Ok(r) => r,
                Err(e) => {
                    io_error = Some(e.to_string());
                    break;
                }
            };
        if !has_data {
            break;
        }
        bytes_read += consumed;
        total_lines += 1;
        last_line_newline = nl;

        let raw_line = String::from_utf8_lossy(&line_buf).into_owned();
        let line = raw_line.trim_end_matches('\r');
        let trimmed = line.trim();

        if context_after_needed > 0 && first_error_captured {
            if first_error_context.after.len() < limits.context_lines {
                first_error_context.after.push(line.to_string());
            }
            context_after_needed -= 1;
        }

        if !trimmed.is_empty() {
            tail_ring.push_back(line.to_string());
            if tail_ring.len() > limits.tail_lines {
                tail_ring.pop_front();
            }
        }

        let mut was_first_error_line = false;

        if !trimmed.is_empty() && is_interesting(line) {
            let mut skip_failure_block = false;

            // 1) Swift/Clang file:line:col diagnostic (TS m1).
            if let Some(c) = re_m1().captures(line) {
                skip_failure_block = true;
                let file = c.get(1).map(|m| m.as_str()).unwrap_or("");
                let ln = c
                    .get(2)
                    .and_then(|m| m.as_str().parse::<u64>().ok())
                    .unwrap_or(1);
                let sev_raw = c
                    .get(4)
                    .map(|m| m.as_str().to_lowercase())
                    .unwrap_or_default();
                let msg = c
                    .get(5)
                    .map(|m| m.as_str().trim())
                    .unwrap_or("")
                    .to_string();
                let sev = if sev_raw == "error" {
                    "error"
                } else if sev_raw == "warning" {
                    "warning"
                } else {
                    "info"
                };
                let code = extract_code(&msg);
                if sev == "error" {
                    error_count += 1;
                    register_root_cause(&code, &msg, file, &mut root_map, &mut root_causes);
                    if !first_error_captured {
                        was_first_error_line = true;
                        first_error_captured = true;
                        first_error_context.before = pre_error_ring.iter().cloned().collect();
                        first_error_context.line = line.to_string();
                    }
                } else if sev == "warning" {
                    warning_count += 1;
                }
                if diagnostics.len() < limits.max_diagnostics {
                    diagnostics.push(LogDiagnostic {
                        severity: sev.to_string(),
                        file: Some(file.to_string()),
                        line: Some(ln),
                        message: msg,
                        code,
                    });
                }
            }

            // 2) Kotlin `e: file://...` (TS mKotlin, continues to next line on match).
            if !skip_failure_block && let Some(c) = re_mkotlin().captures(line) {
                skip_failure_block = true;
                let sev = if c
                    .get(1)
                    .map(|m| m.as_str().eq_ignore_ascii_case("e"))
                    .unwrap_or(false)
                {
                    "error"
                } else {
                    "warning"
                };
                let file = c.get(2).map(|m| m.as_str()).unwrap_or("");
                let ln = c
                    .get(3)
                    .and_then(|m| m.as_str().parse::<u64>().ok())
                    .unwrap_or(1);
                let msg = c
                    .get(5)
                    .map(|m| m.as_str().trim())
                    .unwrap_or("")
                    .to_string();
                let code = extract_code(&msg);
                if sev == "error" {
                    error_count += 1;
                    register_root_cause(&code, &msg, file, &mut root_map, &mut root_causes);
                    if !first_error_captured {
                        was_first_error_line = true;
                        first_error_captured = true;
                        first_error_context.before = pre_error_ring.iter().cloned().collect();
                        first_error_context.line = line.to_string();
                    }
                } else {
                    warning_count += 1;
                }
                if diagnostics.len() < limits.max_diagnostics {
                    diagnostics.push(LogDiagnostic {
                        severity: sev.to_string(),
                        file: Some(file.to_string()),
                        line: Some(ln),
                        message: msg,
                        code,
                    });
                }
            }

            // 3) Plain error (no continue in TS) + failure extraction (skipped only when TS continued).
            if !skip_failure_block {
                if let Some(c) = re_mplain().captures(line) {
                    let msg = c
                        .get(2)
                        .map(|m| m.as_str().trim())
                        .unwrap_or("")
                        .to_string();
                    let code = extract_code(&msg);
                    error_count += 1;
                    register_root_cause(&code, &msg, "", &mut root_map, &mut root_causes);
                    if !first_error_captured {
                        was_first_error_line = true;
                        first_error_captured = true;
                        first_error_context.before = pre_error_ring.iter().cloned().collect();
                        first_error_context.line = line.to_string();
                    }
                    if diagnostics.len() < limits.max_diagnostics {
                        diagnostics.push(LogDiagnostic {
                            severity: "error".to_string(),
                            file: None,
                            line: None,
                            message: msg,
                            code,
                        });
                    }
                }

                if failures.len() < limits.max_failures {
                    if let Some(c) = re_f1().captures(line) {
                        let name = c
                            .get(1)
                            .map(|m| m.as_str().trim())
                            .unwrap_or("")
                            .to_string();
                        let msg = c
                            .get(2)
                            .map(|m| m.as_str().trim())
                            .unwrap_or("")
                            .to_string();
                        failures.push(LogFailure {
                            name: Some(name),
                            message: msg,
                            file: None,
                        });
                    } else if let Some(c) = re_f2().captures(line) {
                        let msg = c
                            .get(1)
                            .map(|m| m.as_str().trim())
                            .unwrap_or("")
                            .to_string();
                        failures.push(LogFailure {
                            name: None,
                            message: msg,
                            file: None,
                        });
                    }
                }
            }

            if extra_markers.len() < 64
                && (line.contains("FAILURE:")
                    || line.contains("What went wrong")
                    || line.contains("FATAL EXCEPTION")
                    || line.contains("Fatal exception"))
            {
                extra_markers.push(line.chars().take(300).collect());
            }

            if exception_class.is_none()
                && (line.contains("Exception")
                    || line.contains("Fatal exception")
                    || line.contains("FATAL EXCEPTION"))
                && let Some(m) = re_exception_class().find(line)
            {
                exception_class = Some(m.as_str().to_string());
            }
            if top_stack_symbol.is_none() {
                top_stack_symbol = extract_top_stack_symbol(line);
            }
        }

        if !was_first_error_line && !first_error_captured {
            pre_error_ring.push_back(line.to_string());
            if pre_error_ring.len() > limits.context_lines {
                pre_error_ring.pop_front();
            }
        }
    }

    if bytes_read == 0 {
        total_lines = 1;
    } else if last_line_newline {
        total_lines += 1;
    }

    let tail: Vec<String> = tail_ring.into_iter().collect();
    let sig_hash = compute_signature_hash(&diagnostics, &failures, &tail);

    let first_error = diagnostics.iter().find(|d| d.severity == "error");
    let first_error_code = first_error
        .and_then(|d| d.code.clone())
        .or_else(|| root_causes.first().and_then(|r| r.code.clone()));
    let first_error_file_relative = first_error
        .and_then(|d| d.file.as_ref())
        .map(|f| relative_tail(f, 3));

    let summary = format!(
        "{error_count} errors, {warning_count} warnings, {} failures across {total_lines} lines{}{}",
        failures.len(),
        first_error
            .map(|d| format!(
                "; first: {}",
                d.message.chars().take(200).collect::<String>()
            ))
            .unwrap_or_default(),
        failures
            .first()
            .map(|f| format!(
                "; failure: {}{}",
                f.name
                    .as_ref()
                    .map(|n| format!("{n} - "))
                    .unwrap_or_default(),
                f.message.chars().take(160).collect::<String>()
            ))
            .unwrap_or_default(),
    );

    LogDigestResult {
        diagnostics,
        failures,
        tail,
        total_lines,
        summary,
        signature_hash: sig_hash,
        algorithm_version: ALGORITHM_VERSION.to_string(),
        error_count,
        warning_count,
        root_causes,
        first_error_context,
        exception_class,
        first_error_code,
        first_error_file_relative,
        top_stack_symbol,
        bytes_read,
        io_error,
        extra_markers,
    }
}

fn register_root_cause(
    code: &Option<String>,
    msg: &str,
    file: &str,
    map: &mut HashMap<String, usize>,
    groups: &mut Vec<RootCauseGroup>,
) {
    let norm = normalize_log_line_for_signature(msg);
    let key = format!("{}|{}", code.as_deref().unwrap_or(""), norm);
    if let Some(&idx) = map.get(&key) {
        groups[idx].count += 1;
    } else if groups.len() < 512 {
        map.insert(key, groups.len());
        groups.push(RootCauseGroup {
            signature: format!("E|{}|{}", code.as_deref().unwrap_or(""), norm),
            sample_message: msg.chars().take(240).collect(),
            file: if file.is_empty() {
                None
            } else {
                Some(file.to_string())
            },
            code: code.clone(),
            count: 1,
        });
    }
}

pub fn compute_signature_hash(
    diagnostics: &[LogDiagnostic],
    failures: &[LogFailure],
    tail: &[String],
) -> String {
    let mut sig_parts: Vec<String> = Vec::new();
    for d in diagnostics.iter().filter(|d| d.severity == "error").take(8) {
        sig_parts.push(format!(
            "E|{}|{}",
            d.code.as_deref().unwrap_or(""),
            normalize_log_line_for_signature(&d.message)
        ));
    }
    for f in failures.iter().take(8) {
        sig_parts.push(format!(
            "F|{}|{}",
            normalize_log_line_for_signature(f.name.as_deref().unwrap_or("")),
            normalize_log_line_for_signature(&f.message)
        ));
    }
    if sig_parts.is_empty() {
        let start = tail.len().saturating_sub(5);
        for t in &tail[start..] {
            let n = normalize_log_line_for_signature(t);
            if !n.is_empty() {
                sig_parts.push(format!("T|{n}"));
            }
        }
    }
    let mut seen = HashSet::new();
    let mut dedup: Vec<String> = Vec::new();
    for p in sig_parts {
        if seen.insert(p.clone()) {
            dedup.push(p);
        }
    }
    let canonical = dedup.join("\n");
    hex::encode(Sha256::digest(canonical.as_bytes()))
}

pub fn digest_text(text: &str, limits: DigestLimits) -> LogDigestResult {
    let cursor = io::Cursor::new(text.as_bytes());
    digest_reader(cursor, limits)
}

pub fn digest_file_streaming(
    path: &Path,
    max_bytes: Option<u64>,
    limits: DigestLimits,
) -> io::Result<LogDigestResult> {
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    let mut skip_partial_first_line = false;
    if let Some(mb) = max_bytes
        && mb > 0
        && size > mb
    {
        file.seek(SeekFrom::Start(size - mb))?;
        skip_partial_first_line = true;
    }
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    if skip_partial_first_line {
        let mut discard = Vec::new();
        let _ = read_bounded_line(&mut reader, &mut discard, 65_536)?;
    }
    Ok(digest_reader(reader, limits))
}

pub fn handle(params: &Value) -> Value {
    let limits: DigestLimits = params
        .get("limits")
        .and_then(|v| serde_json::from_value::<DigestLimits>(v.clone()).ok())
        .unwrap_or_default();

    if let Some(text) = params.get("text").and_then(Value::as_str) {
        let r = digest_text(text, limits);
        return serde_json::to_value(r).unwrap_or_else(|e| json!({ "error": e.to_string() }));
    }

    if let Some(fp) = params
        .get("filePath")
        .and_then(Value::as_str)
        .or_else(|| params.get("file_path").and_then(Value::as_str))
    {
        let max_bytes = params
            .get("maxBytes")
            .and_then(Value::as_u64)
            .or_else(|| params.get("max_bytes").and_then(Value::as_u64));
        match digest_file_streaming(Path::new(fp), max_bytes, limits) {
            Ok(r) => serde_json::to_value(r).unwrap_or_else(|e| json!({ "error": e.to_string() })),
            Err(e) => json!({ "error": e.to_string(), "filePath": fp }),
        }
    } else {
        json!({ "error": "log-digest handle requires filePath or text parameter" })
    }
}

pub fn handle_with_timing(params: &Value) -> (Value, u128) {
    let t0 = Instant::now();
    let v = handle(params);
    (v, t0.elapsed().as_millis())
}

pub fn read_to_string_capped(path: &Path, max_bytes: u64) -> io::Result<String> {
    let f = File::open(path)?;
    let mut out = Vec::new();
    f.take(max_bytes).read_to_end(&mut out)?;
    Ok(String::from_utf8_lossy(&out).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::{BufWriter, Write};
    use std::process::Command;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(prefix: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let p = std::env::temp_dir().join(format!("{prefix}-{}-{nanos}", process_id()));
        fs::create_dir_all(&p).unwrap();
        p
    }

    fn process_id() -> u32 {
        std::process::id()
    }

    fn rss_kb() -> u64 {
        let out = Command::new("ps")
            .args(["-o", "rss=", "-p", &std::process::id().to_string()])
            .output()
            .expect("ps rss query");
        String::from_utf8_lossy(&out.stdout)
            .trim()
            .parse::<u64>()
            .unwrap_or(0)
    }

    #[test]
    fn recognizes_swift_clang_kotlin_gradle_and_test_failures() {
        let log = concat!(
            "Compiling Foo.swift\n",
            "/Users/alice/work/Sources/App/Foo.swift:12:5: error: cannot find type 'Bar' in scope\n",
            "e: file:///Users/alice/work/shared/src/Bar.kt: (34, 7): unresolved reference: baz\n",
            "FAIL AppTests.testLogin: XCT failed assertion\n",
            "FAILURE: Build failed with an exception.\n",
        );
        let r = digest_text(log, DigestLimits::default());
        assert_eq!(r.error_count, 2);
        assert_eq!(r.warning_count, 0);
        assert_eq!(r.diagnostics.len(), 2);
        assert_eq!(
            r.diagnostics[0].file.as_deref(),
            Some("/Users/alice/work/Sources/App/Foo.swift")
        );
        assert_eq!(r.diagnostics[0].line, Some(12));
        assert!(
            r.diagnostics
                .iter()
                .any(|d| d.file.as_deref() == Some("/Users/alice/work/shared/src/Bar.kt"))
        );
        assert!(
            r.failures
                .iter()
                .any(|f| f.name.as_deref() == Some("AppTests.testLogin"))
        );
        assert!(r.extra_markers.iter().any(|m| m.contains("FAILURE:")));
        assert_eq!(r.signature_hash.len(), 64);
    }

    #[test]
    fn root_import_error_plus_500_cascades_reports_one_group_and_count_501() {
        let mut s =
            String::from("/repo/Sources/App/Foo.swift:10:1: error: no such module 'CoreKit'\n");
        for i in 1..=500 {
            s.push_str(&format!(
                "/repo/Sources/App/File{i}.swift:{i}:3: error: cannot find 'Widget' in scope\n"
            ));
        }
        let r = digest_text(&s, DigestLimits::default());
        assert_eq!(r.error_count, 501);
        assert_eq!(
            r.root_causes.len(),
            2,
            "one import group + one repeated cascade group"
        );
        assert_eq!(r.root_causes[0].count, 1);
        assert_eq!(r.root_causes[1].count, 500);

        // Identical repeated cascade message on different lines -> collapses to exactly ONE group with count 501.
        let mut s2 = String::new();
        for i in 1..=501 {
            s2.push_str(&format!(
                "/repo/Sources/App/File{i}.swift:{i}:3: error: cannot find 'Widget' in scope\n"
            ));
        }
        let r2 = digest_text(&s2, DigestLimits::default());
        assert_eq!(r2.root_causes.len(), 1);
        assert_eq!(r2.root_causes[0].count, 501);
        assert_eq!(r2.error_count, 501);
        assert!(r2.diagnostics.len() <= 100);
    }

    #[test]
    fn signature_stable_across_temp_paths_and_line_numbers() {
        let a = "/var/folders/ab/cdef1234/T/build/Foo.swift:12:3: error: fatal enum mismatch TS1234\n2026-12-28T10:00:00Z info\n";
        let b = "/private/var/folders/zz/98765432/T/build/Foo.swift:999:42: error: fatal enum mismatch TS1234\n2027-01-01T23:59:59Z info\n";
        let ra = digest_text(a, DigestLimits::default());
        let rb = digest_text(b, DigestLimits::default());
        assert_eq!(ra.signature_hash, rb.signature_hash);
        assert_eq!(ra.error_count, 1);
        assert_eq!(rb.error_count, 1);
        assert_eq!(ra.first_error_code.as_deref(), Some("TS1234"));
    }

    #[test]
    fn context_window_keeps_5_lines_before_and_after_first_error() {
        let mut s = String::new();
        for i in 1..=8 {
            s.push_str(&format!("context line {i}\n"));
        }
        s.push_str("app.swift:10:1: error: root cause failure\n");
        for i in 1..=8 {
            s.push_str(&format!("after line {i}\n"));
        }
        let r = digest_text(&s, DigestLimits::default());
        assert_eq!(r.first_error_context.before.len(), 5);
        assert_eq!(r.first_error_context.before[0], "context line 4");
        assert_eq!(r.first_error_context.after.len(), 5);
        assert_eq!(r.first_error_context.after[4], "after line 5");
    }

    #[test]
    fn fifty_mb_streaming_digest_bounded_rss_under_32mb() {
        let dir = temp_dir("workstation-log-50mb");
        let file_path = dir.join("big.log");
        let mut expected_errors = 0u64;
        {
            let f = File::create(&file_path).unwrap();
            let mut w = BufWriter::with_capacity(1024 * 1024, f);
            // ~50MB of realistic log lines with occasional errors/warnings/failures every ~200KB.
            let filler = "2026-12-28T12:00:00.123Z [build] step compile module SwiftPackage target object output line padding abcdefghijklmnopqrstuvwxyz 0123456789\n";
            let line_len = filler.len();
            let target_bytes = 52 * 1024 * 1024;
            let mut written = 0;
            let mut idx = 0u32;
            while written < target_bytes {
                if idx.is_multiple_of(1000) {
                    let l = format!(
                        "/tmp/build-{idx}/Sources/Mod{idx}.swift:{}:5: error TS1234: simulated unique error code E{:04}\n",
                        idx + 1,
                        idx % 9000
                    );
                    w.write_all(l.as_bytes()).unwrap();
                    written += l.len();
                    expected_errors += 1;
                } else if idx.is_multiple_of(500) {
                    let l = format!(
                        "FAIL: TestSuite.case_{}: assertion failed expected 1 got 2\n",
                        idx % 97
                    );
                    w.write_all(l.as_bytes()).unwrap();
                    written += l.len();
                } else {
                    w.write_all(filler.as_bytes()).unwrap();
                    written += line_len;
                }
                idx += 1;
            }
            w.flush().unwrap();
        }
        let file_size = fs::metadata(&file_path).unwrap().len();
        assert!(
            file_size >= 50 * 1024 * 1024,
            "file size {file_size} must be >= 50MB"
        );

        let rss_before_kb = rss_kb();
        let t0 = Instant::now();
        let f = File::open(&file_path).unwrap();
        let r = digest_reader(
            BufReader::with_capacity(64 * 1024, f),
            DigestLimits::default(),
        );
        let elapsed_ms = t0.elapsed().as_millis();
        let rss_after_kb = rss_kb();
        let delta_mb = (rss_after_kb as f64 - rss_before_kb as f64) / 1024.0;

        println!(
            "log-digest 50MB bench: size={:.1}MB elapsed={}ms throughput={:.1}MB/s rssBefore={}MB rssAfter={}MB delta={:.2}MB totalLines={}",
            file_size as f64 / 1048576.0,
            elapsed_ms,
            (file_size as f64 / 1048576.0) / (elapsed_ms.max(1) as f64 / 1000.0),
            rss_before_kb / 1024,
            rss_after_kb / 1024,
            delta_mb,
            r.total_lines
        );
        assert_eq!(r.io_error, None);
        assert_eq!(r.error_count, expected_errors);
        assert!(r.error_count > 300);
        assert!(delta_mb < 32.0, "RSS delta {delta_mb:.2}MB must be < 32MB");

        fs::remove_file(&file_path).ok();
        fs::remove_dir(&dir).ok();
    }
}
