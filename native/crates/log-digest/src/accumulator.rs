use crate::patterns::{
    extract_code, extract_top_stack_symbol, is_interesting, normalize_log_line_cow,
    normalize_log_line_for_signature, re_exception_class, re_f1, re_f2, re_m1, re_mkotlin,
    re_mplain, relative_tail,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{self, BufRead};

pub const ALGORITHM_VERSION: &str = "rust-log-digest-1";
const MAX_ROOT_CAUSE_GROUPS: usize = 512;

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

/// Bounded line reader that never allocates beyond max_line_bytes even for a multi-hundred-MB single line.
pub(crate) fn read_bounded_line<R: BufRead>(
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

fn push_ring_reuse(ring: &mut VecDeque<String>, cap: usize, line: &str) {
    if cap == 0 {
        return;
    }
    if ring.len() >= cap
        && let Some(mut recycled) = ring.pop_front()
    {
        recycled.clear();
        recycled.push_str(line);
        ring.push_back(recycled);
        return;
    }
    ring.push_back(line.to_string());
}

pub struct LogDigestAccumulator {
    limits: DigestLimits,
    diagnostics: Vec<LogDiagnostic>,
    failures: Vec<LogFailure>,
    extra_markers: Vec<String>,
    tail_ring: VecDeque<String>,
    pre_error_ring: VecDeque<String>,
    head_lines: Vec<String>,
    root_map: HashMap<String, usize>,
    root_causes: Vec<RootCauseGroup>,
    total_lines: u64,
    bytes_read: u64,
    last_line_newline: bool,
    error_count: u64,
    warning_count: u64,
    first_error_context: ErrorContextWindow,
    first_error_captured: bool,
    context_after_needed: usize,
    exception_class: Option<String>,
    top_stack_symbol: Option<String>,
    io_error: Option<String>,
    line_buf: Vec<u8>,
}

impl LogDigestAccumulator {
    pub fn new(limits: DigestLimits) -> Self {
        let context_after_needed = limits.context_lines;
        let tail_cap = limits.tail_lines.max(1);
        let pre_cap = limits.context_lines.max(1);
        Self {
            limits,
            diagnostics: Vec::new(),
            failures: Vec::new(),
            extra_markers: Vec::new(),
            tail_ring: VecDeque::with_capacity(tail_cap),
            pre_error_ring: VecDeque::with_capacity(pre_cap),
            head_lines: Vec::with_capacity(context_after_needed),
            root_map: HashMap::new(),
            root_causes: Vec::new(),
            total_lines: 0,
            bytes_read: 0,
            last_line_newline: false,
            error_count: 0,
            warning_count: 0,
            first_error_context: ErrorContextWindow::default(),
            first_error_captured: false,
            context_after_needed,
            exception_class: None,
            top_stack_symbol: None,
            io_error: None,
            line_buf: Vec::with_capacity(4096),
        }
    }

    pub fn feed_str(&mut self, text: &str) {
        let cursor = io::Cursor::new(text.as_bytes());
        self.feed_reader(cursor);
    }

    pub fn feed_reader<R: BufRead>(&mut self, mut reader: R) {
        loop {
            let (has_data, nl, consumed) = match read_bounded_line(
                &mut reader,
                &mut self.line_buf,
                self.limits.max_line_bytes,
            ) {
                Ok(r) => r,
                Err(e) => {
                    self.io_error = Some(e.to_string());
                    break;
                }
            };
            if !has_data {
                break;
            }
            self.bytes_read += consumed;
            self.total_lines += 1;
            self.last_line_newline = nl;

            let raw_line = String::from_utf8_lossy(&self.line_buf);
            let line = raw_line.trim_end_matches('\r');
            let trimmed = line.trim();

            if self.head_lines.len() < self.limits.context_lines {
                self.head_lines.push(line.to_string());
            }

            if self.context_after_needed > 0 && self.first_error_captured {
                if self.first_error_context.after.len() < self.limits.context_lines {
                    self.first_error_context.after.push(line.to_string());
                }
                self.context_after_needed -= 1;
            }

            if !trimmed.is_empty() {
                push_ring_reuse(&mut self.tail_ring, self.limits.tail_lines, line);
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
                        self.error_count += 1;
                        register_root_cause(
                            &code,
                            &msg,
                            file,
                            &mut self.root_map,
                            &mut self.root_causes,
                        );
                        if !self.first_error_captured {
                            was_first_error_line = true;
                            self.first_error_captured = true;
                            self.first_error_context.before =
                                self.pre_error_ring.iter().cloned().collect();
                            self.first_error_context.line = line.to_string();
                        }
                    } else if sev == "warning" {
                        self.warning_count += 1;
                    }
                    if self.diagnostics.len() < self.limits.max_diagnostics {
                        self.diagnostics.push(LogDiagnostic {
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
                        self.error_count += 1;
                        register_root_cause(
                            &code,
                            &msg,
                            file,
                            &mut self.root_map,
                            &mut self.root_causes,
                        );
                        if !self.first_error_captured {
                            was_first_error_line = true;
                            self.first_error_captured = true;
                            self.first_error_context.before =
                                self.pre_error_ring.iter().cloned().collect();
                            self.first_error_context.line = line.to_string();
                        }
                    } else {
                        self.warning_count += 1;
                    }
                    if self.diagnostics.len() < self.limits.max_diagnostics {
                        self.diagnostics.push(LogDiagnostic {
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
                        self.error_count += 1;
                        register_root_cause(
                            &code,
                            &msg,
                            "",
                            &mut self.root_map,
                            &mut self.root_causes,
                        );
                        if !self.first_error_captured {
                            was_first_error_line = true;
                            self.first_error_captured = true;
                            self.first_error_context.before =
                                self.pre_error_ring.iter().cloned().collect();
                            self.first_error_context.line = line.to_string();
                        }
                        if self.diagnostics.len() < self.limits.max_diagnostics {
                            self.diagnostics.push(LogDiagnostic {
                                severity: "error".to_string(),
                                file: None,
                                line: None,
                                message: msg,
                                code,
                            });
                        }
                    }

                    if self.failures.len() < self.limits.max_failures {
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
                            self.failures.push(LogFailure {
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
                            self.failures.push(LogFailure {
                                name: None,
                                message: msg,
                                file: None,
                            });
                        }
                    }
                }

                if self.extra_markers.len() < 64
                    && (line.contains("FAILURE:")
                        || line.contains("What went wrong")
                        || line.contains("FATAL EXCEPTION")
                        || line.contains("Fatal exception"))
                {
                    self.extra_markers.push(line.chars().take(300).collect());
                }

                if self.exception_class.is_none()
                    && (line.contains("Exception")
                        || line.contains("Fatal exception")
                        || line.contains("FATAL EXCEPTION"))
                    && let Some(m) = re_exception_class().find(line)
                {
                    self.exception_class = Some(m.as_str().to_string());
                }
                if self.top_stack_symbol.is_none() {
                    self.top_stack_symbol = extract_top_stack_symbol(line);
                }
            }

            if !was_first_error_line && !self.first_error_captured {
                push_ring_reuse(&mut self.pre_error_ring, self.limits.context_lines, line);
            }
        }
    }

    pub fn merge(&mut self, other: Self) {
        if other.bytes_read > 0 {
            self.bytes_read += other.bytes_read;
            self.total_lines += other.total_lines;
            self.last_line_newline = other.last_line_newline;
        }
        self.error_count += other.error_count;
        self.warning_count += other.warning_count;

        let diag_room = self
            .limits
            .max_diagnostics
            .saturating_sub(self.diagnostics.len());
        if diag_room > 0 {
            self.diagnostics
                .extend(other.diagnostics.into_iter().take(diag_room));
        }

        let fail_room = self.limits.max_failures.saturating_sub(self.failures.len());
        if fail_room > 0 {
            self.failures
                .extend(other.failures.into_iter().take(fail_room));
        }

        let marker_room = 64usize.saturating_sub(self.extra_markers.len());
        if marker_room > 0 {
            self.extra_markers
                .extend(other.extra_markers.into_iter().take(marker_room));
        }

        for group in other.root_causes {
            if let Some(&idx) = self.root_map.get(&group.signature) {
                self.root_causes[idx].count += group.count;
            } else if self.root_causes.len() < MAX_ROOT_CAUSE_GROUPS {
                self.root_map
                    .insert(group.signature.clone(), self.root_causes.len());
                self.root_causes.push(group);
            }
        }

        for line in other.tail_ring {
            push_ring_reuse(&mut self.tail_ring, self.limits.tail_lines, &line);
        }

        if self.head_lines.len() < self.limits.context_lines {
            let head_room = self.limits.context_lines - self.head_lines.len();
            self.head_lines
                .extend(other.head_lines.iter().take(head_room).cloned());
        }

        if !self.first_error_captured {
            if other.first_error_captured {
                self.first_error_captured = true;
                let mut before = other.first_error_context.before;
                if before.len() < self.limits.context_lines && !self.pre_error_ring.is_empty() {
                    let needed = self.limits.context_lines - before.len();
                    let skip = self.pre_error_ring.len().saturating_sub(needed);
                    let mut combined_before: Vec<String> =
                        self.pre_error_ring.iter().skip(skip).cloned().collect();
                    combined_before.extend(before);
                    before = combined_before;
                }
                self.first_error_context = ErrorContextWindow {
                    before,
                    line: other.first_error_context.line,
                    after: other.first_error_context.after,
                };
                self.context_after_needed = other.context_after_needed;
            } else {
                for line in other.pre_error_ring {
                    push_ring_reuse(&mut self.pre_error_ring, self.limits.context_lines, &line);
                }
            }
        } else if self.context_after_needed > 0 {
            for line in other.head_lines {
                if self.context_after_needed == 0 {
                    break;
                }
                if self.first_error_context.after.len() < self.limits.context_lines {
                    self.first_error_context.after.push(line);
                }
                self.context_after_needed -= 1;
            }
        }

        if self.exception_class.is_none() {
            self.exception_class = other.exception_class;
        }
        if self.top_stack_symbol.is_none() {
            self.top_stack_symbol = other.top_stack_symbol;
        }
        if self.io_error.is_none() {
            self.io_error = other.io_error;
        }
    }

    fn effective_total_lines(&self) -> u64 {
        if self.bytes_read == 0 {
            1
        } else if self.last_line_newline {
            self.total_lines + 1
        } else {
            self.total_lines
        }
    }

    pub fn summary(&self) -> String {
        let total_lines = self.effective_total_lines();
        let first_error = self.diagnostics.iter().find(|d| d.severity == "error");
        format!(
            "{} errors, {} warnings, {} failures across {total_lines} lines{}{}",
            self.error_count,
            self.warning_count,
            self.failures.len(),
            first_error
                .map(|d| format!(
                    "; first: {}",
                    d.message.chars().take(200).collect::<String>()
                ))
                .unwrap_or_default(),
            self.failures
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
        )
    }

    pub fn finalize(self) -> LogDigestResult {
        let total_lines = self.effective_total_lines();
        let summary = self.summary();
        let tail: Vec<String> = self.tail_ring.into_iter().collect();
        let sig_hash = compute_signature_hash(&self.diagnostics, &self.failures, &tail);

        let first_error = self.diagnostics.iter().find(|d| d.severity == "error");
        let first_error_code = first_error
            .and_then(|d| d.code.clone())
            .or_else(|| self.root_causes.first().and_then(|r| r.code.clone()));
        let first_error_file_relative = first_error
            .and_then(|d| d.file.as_ref())
            .map(|f| relative_tail(f, 3));

        LogDigestResult {
            diagnostics: self.diagnostics,
            failures: self.failures,
            tail,
            total_lines,
            summary,
            signature_hash: sig_hash,
            algorithm_version: ALGORITHM_VERSION.to_string(),
            error_count: self.error_count,
            warning_count: self.warning_count,
            root_causes: self.root_causes,
            first_error_context: self.first_error_context,
            exception_class: self.exception_class,
            first_error_code,
            first_error_file_relative,
            top_stack_symbol: self.top_stack_symbol,
            bytes_read: self.bytes_read,
            io_error: self.io_error,
            extra_markers: self.extra_markers,
        }
    }
}

pub fn digest_reader<R: BufRead>(reader: R, limits: DigestLimits) -> LogDigestResult {
    let mut acc = LogDigestAccumulator::new(limits);
    acc.feed_reader(reader);
    acc.finalize()
}

fn register_root_cause(
    code: &Option<String>,
    msg: &str,
    file: &str,
    map: &mut HashMap<String, usize>,
    groups: &mut Vec<RootCauseGroup>,
) {
    if groups.len() >= MAX_ROOT_CAUSE_GROUPS {
        return;
    }
    let norm = normalize_log_line_cow(msg);
    let signature = format!("E|{}|{}", code.as_deref().unwrap_or(""), norm);
    if let Some(&idx) = map.get(&signature) {
        groups[idx].count += 1;
    } else {
        map.insert(signature.clone(), groups.len());
        groups.push(RootCauseGroup {
            signature,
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
    let mut acc = LogDigestAccumulator::new(limits);
    acc.feed_str(text);
    acc.finalize()
}
