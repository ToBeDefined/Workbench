use crate::supervisor::helpers::floor_char_boundary;

/// Bounded UTF-8 tail buffer with amortized O(1) per-byte append cost.
///
/// Instead of draining from the front on every push once `max_bytes` is exceeded
/// (which causes O(N * W) memmove traffic on small streaming chunks), the internal
/// `String` is allowed to grow up to `2 * max_bytes` before compacting back down
/// to `max_bytes` aligned on a UTF-8 character boundary.
pub(crate) struct TailBuffer {
    buf: String,
    max_bytes: usize,
    #[cfg(test)]
    compactions: usize,
}

impl TailBuffer {
    pub(crate) fn new(max_bytes: usize) -> Self {
        Self {
            buf: String::new(),
            max_bytes,
            #[cfg(test)]
            compactions: 0,
        }
    }

    pub(crate) fn push_str(&mut self, s: &str) {
        if s.is_empty() {
            return;
        }
        let compact_at = self.max_bytes.saturating_mul(2);
        if s.len() > compact_at {
            let start = floor_char_boundary(s, s.len() - self.max_bytes);
            self.buf.clear();
            self.buf.push_str(&s[start..]);
            #[cfg(test)]
            {
                self.compactions += 1;
            }
            return;
        }
        self.buf.push_str(s);
        if self.buf.len() > compact_at {
            let keep = floor_char_boundary(&self.buf, self.buf.len() - self.max_bytes);
            if keep > 0 {
                self.buf.drain(..keep);
                #[cfg(test)]
                {
                    self.compactions += 1;
                }
            }
        }
    }

    pub(crate) fn as_tail(&self) -> &str {
        if self.buf.len() <= self.max_bytes {
            &self.buf
        } else {
            let start = floor_char_boundary(&self.buf, self.buf.len() - self.max_bytes);
            &self.buf[start..]
        }
    }

    pub(crate) fn to_tail_string(&self) -> String {
        self.as_tail().to_string()
    }

    pub(crate) fn into_tail_string(mut self) -> String {
        if self.buf.len() > self.max_bytes {
            let keep = floor_char_boundary(&self.buf, self.buf.len() - self.max_bytes);
            if keep > 0 {
                self.buf.drain(..keep);
            }
        }
        self.buf
    }

    #[cfg(test)]
    pub(crate) fn compaction_count(&self) -> usize {
        self.compactions
    }
}

#[cfg(test)]
mod tests {
    use super::TailBuffer;
    use crate::supervisor::helpers::floor_char_boundary;
    use std::time::Instant;

    fn immediate_drain_push(buf: &mut String, chunk: &str, max_bytes: usize) -> bool {
        buf.push_str(chunk);
        if buf.len() > max_bytes {
            let keep = floor_char_boundary(buf, buf.len() - max_bytes);
            if keep > 0 {
                buf.drain(..keep);
                return true;
            }
        }
        false
    }

    #[test]
    fn empty_inputs_and_zero_limit() {
        let mut tb = TailBuffer::new(32);
        assert_eq!(tb.as_tail(), "");
        assert_eq!(tb.to_tail_string(), "");
        tb.push_str("");
        tb.push_str("");
        assert_eq!(tb.as_tail(), "");
        assert_eq!(tb.compaction_count(), 0);
        assert_eq!(tb.into_tail_string(), "");

        let mut zero = TailBuffer::new(0);
        zero.push_str("hello");
        assert_eq!(zero.as_tail(), "");
        assert_eq!(zero.into_tail_string(), "");
    }

    #[test]
    fn matches_immediate_drain_across_chunks_and_intermediate_reads() {
        let max_bytes = 64;
        let mut tb = TailBuffer::new(max_bytes);
        let mut baseline = String::new();

        for i in 0..200 {
            let chunk = format!("chunk-{i:03}|");
            tb.push_str(&chunk);
            immediate_drain_push(&mut baseline, &chunk, max_bytes);
            assert_eq!(tb.as_tail(), baseline.as_str());
            assert_eq!(tb.to_tail_string(), baseline);
        }

        assert_eq!(tb.into_tail_string(), baseline);
    }

    #[test]
    fn multibyte_cjk_and_emoji_utf8_boundaries() {
        let samples = [
            "已完成首轮实现：独立验证未通过，开始自修复",
            "🚀🔥✅🧪🎯",
            "mix-中-🦀-文-a",
        ];

        for max_bytes in [5usize, 16, 64, 16 * 1024] {
            let mut tb = TailBuffer::new(max_bytes);
            let mut baseline = String::new();

            for i in 0..600 {
                let chunk = samples[i % samples.len()];
                tb.push_str(chunk);
                immediate_drain_push(&mut baseline, chunk, max_bytes);
                let tail = tb.as_tail();
                assert_eq!(tail, baseline.as_str());
                assert!(std::str::from_utf8(tail.as_bytes()).is_ok());
            }

            let final_str = tb.into_tail_string();
            assert_eq!(final_str, baseline);
            assert!(final_str.len() <= max_bytes + 3);
        }
    }

    #[test]
    fn single_chunk_larger_than_twice_max_bytes_compacts_immediately() {
        let max_bytes = 32;
        let mut tb = TailBuffer::new(max_bytes);
        let mut baseline = String::new();

        tb.push_str("prefix-before-huge-chunk");
        immediate_drain_push(&mut baseline, "prefix-before-huge-chunk", max_bytes);

        let huge = "🦀中文abc".repeat(30); // well over 2 * 32 bytes
        assert!(huge.len() > 2 * max_bytes);

        tb.push_str(&huge);
        immediate_drain_push(&mut baseline, &huge, max_bytes);

        assert_eq!(tb.as_tail(), baseline.as_str());
        assert_eq!(tb.compaction_count(), 1);
        assert!(tb.buf.len() <= max_bytes + 3);
        assert_eq!(tb.into_tail_string(), baseline);
    }

    #[test]
    fn streaming_200kib_five_byte_chunks_regression_benchmark() {
        const MAX_BYTES: usize = 32 * 1024;
        const CHUNK_COUNT: usize = 40_960; // 40,960 * 5 = 204,800 bytes (200 KiB)
        let chunks: Vec<String> = (0..CHUNK_COUNT)
            .map(|i| format!("{:05}", i % 100_000))
            .collect();

        // Baseline: per-chunk front drain above 32 KiB.
        let baseline_start = Instant::now();
        let mut baseline_buf = String::new();
        let mut baseline_drains = 0usize;
        for chunk in &chunks {
            if immediate_drain_push(&mut baseline_buf, chunk, MAX_BYTES) {
                baseline_drains += 1;
            }
        }
        let baseline_elapsed = baseline_start.elapsed();

        // Amortized TailBuffer: compacts only above 2 * 32 KiB.
        let tail_start = Instant::now();
        let mut tail_buf = TailBuffer::new(MAX_BYTES);
        for chunk in &chunks {
            tail_buf.push_str(chunk);
        }
        let tail_compactions = tail_buf.compaction_count();
        let tail_out = tail_buf.into_tail_string();
        let tail_elapsed = tail_start.elapsed();

        eprintln!(
            "[tail_buffer bench] 200 KiB in {} x 5B chunks: baseline={:?} ({} drains), tail_buffer={:?} ({} compactions)",
            CHUNK_COUNT, baseline_elapsed, baseline_drains, tail_elapsed, tail_compactions
        );

        assert_eq!(tail_out, baseline_buf);
        assert_eq!(tail_out.len(), MAX_BYTES);
        assert!(
            baseline_drains >= 34_000,
            "expected ~34,406 baseline drains, got {baseline_drains}"
        );
        assert_eq!(tail_compactions, 5);
    }
}
