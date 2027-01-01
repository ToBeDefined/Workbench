use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Write};
use std::process::Command;
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use workstation_log_digest::{DigestLimits, digest_reader};

fn temp_dir(prefix: &str) -> std::path::PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let p = std::env::temp_dir().join(format!("{prefix}-{}-{nanos}", std::process::id()));
    fs::create_dir_all(&p).unwrap();
    p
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
