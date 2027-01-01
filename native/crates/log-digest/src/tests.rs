use crate::patterns::normalize_log_line_cow;
use crate::{DigestLimits, LogDigestAccumulator, digest_text, normalize_log_line_for_signature};
use std::borrow::Cow;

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
    let mut s = String::from("/repo/Sources/App/Foo.swift:10:1: error: no such module 'CoreKit'\n");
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
fn normalize_covers_all_12_patterns_and_borrows_clean_lowercase_lines() {
    // Zero-allocation borrowed path when no pattern changes text and line is lowercase ASCII.
    assert!(matches!(
        normalize_log_line_cow("cannot find widget in scope"),
        Cow::Borrowed("cannot find widget in scope")
    ));
    assert!(matches!(
        normalize_log_line_cow("simple_error"),
        Cow::Borrowed("simple_error")
    ));

    // 1. ISO timestamp
    assert_eq!(
        normalize_log_line_for_signature("2026-12-28T10:11:12.345Z build failed"),
        "<ts> build failed"
    );
    // 2. Time-only HH:MM:SS
    assert_eq!(
        normalize_log_line_for_signature("at 10:11:12.500 step failed"),
        "at <time> step failed"
    );
    // 3. macOS /var/folders temp path
    assert_eq!(
        normalize_log_line_for_signature("open /private/var/folders/ab/cd/T/foo.o failed"),
        "open <tmp> failed"
    );
    // 4. /tmp path
    assert_eq!(
        normalize_log_line_for_signature("read /tmp/build-42/out.txt failed"),
        "read <tmp> failed"
    );
    // 5. file:// scheme
    assert_eq!(
        normalize_log_line_for_signature("see file:///opt/app/main.rs"),
        "see /opt/app/main.rs"
    );
    // 6. /Users/... and /home/...
    assert_eq!(
        normalize_log_line_for_signature("in /Users/alice/repo and /home/bob/repo"),
        "in <home>/repo and <home>/repo"
    );
    // 7. file extension with :line:col or (line)
    assert_eq!(
        normalize_log_line_for_signature("Foo.swift:42:7 and Bar.kt(99)"),
        "foo.swift:<line> and bar.kt:<line>"
    );
    // 8. "line N"
    assert_eq!(
        normalize_log_line_for_signature("syntax error at Line 123"),
        "syntax error at line <line>"
    );
    // 9. UUID
    assert_eq!(
        normalize_log_line_for_signature("id 550e8400-e29b-41d4-a716-446655440000 missing"),
        "id <uuid> missing"
    );
    // 10. 0x hex
    assert_eq!(
        normalize_log_line_for_signature("segfault at 0x0000DEADBEEF"),
        "segfault at <hex>"
    );
    // 11. 16+ char hex hash
    assert_eq!(
        normalize_log_line_for_signature("commit deadbeef0123456789abcdef failed"),
        "commit <hex> failed"
    );
    // 12. whitespace collapse
    assert_eq!(
        normalize_log_line_for_signature("  multiple   spaces\tand\t tabs  "),
        "multiple spaces and tabs"
    );
}

#[test]
fn accumulator_feed_and_merge_matches_single_pass_digest() {
    let cmd1 = concat!(
        "=== COMMAND: cargo check (exit=0, timeout=false) ===\n",
        "info line 1\n",
        "src/a.rs:10:2: warning: unused variable x\n",
        "info line 2\n",
        "\n",
    );
    let cmd2 = concat!(
        "=== COMMAND: cargo test (exit=1, timeout=false) ===\n",
        "pre error line 1\n",
        "src/b.rs:22:5: error: mismatched types TS1001\n",
        "after error line 1\n",
        "FAIL Suite.test_alpha: expected 1 got 2\n",
        "\n",
    );
    let cmd3 = concat!(
        "=== COMMAND: cargo clippy (exit=1, timeout=false) ===\n",
        "src/c.rs:33:1: error: mismatched types TS1001\n",
        "final tail line\n",
        "\n",
    );

    let full = format!("{cmd1}{cmd2}{cmd3}");
    let expected = digest_text(&full, DigestLimits::default());

    let mut acc1 = LogDigestAccumulator::new(DigestLimits::default());
    acc1.feed_str(cmd1);
    let mut acc2 = LogDigestAccumulator::new(DigestLimits::default());
    acc2.feed_str(cmd2);
    let mut acc3 = LogDigestAccumulator::new(DigestLimits::default());
    acc3.feed_str(cmd3);

    let mut merged = LogDigestAccumulator::new(DigestLimits::default());
    merged.merge(acc1);
    merged.merge(acc2);
    merged.merge(acc3);
    let actual = merged.finalize();

    assert_eq!(actual.diagnostics, expected.diagnostics);
    assert_eq!(actual.failures, expected.failures);
    assert_eq!(actual.tail, expected.tail);
    assert_eq!(actual.error_count, expected.error_count);
    assert_eq!(actual.warning_count, expected.warning_count);
    assert_eq!(actual.total_lines, expected.total_lines);
    assert_eq!(actual.bytes_read, expected.bytes_read);
    assert_eq!(actual.signature_hash, expected.signature_hash);
    assert_eq!(actual.first_error_context, expected.first_error_context);
    assert_eq!(actual.root_causes, expected.root_causes);
    assert_eq!(actual.summary, expected.summary);
}

#[test]
fn root_cause_groups_cap_at_512_while_error_count_tracks_all_errors() {
    let mut log = String::new();
    for i in 0..700 {
        log.push_str(&format!(
            "src/f{i}.rs:1:1: error: distinct failure token_{i}_xyz\n"
        ));
    }
    let r = digest_text(&log, DigestLimits::default());
    assert_eq!(r.error_count, 700);
    assert_eq!(r.root_causes.len(), 512);
}
