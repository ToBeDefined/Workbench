//! OMP RPC 分片帧重组器。

use base64::Engine;
use serde_json::Value;

pub(super) struct ChunkReassembler {
    chunk_id: String,
    count: usize,
    next: usize,
    bytes: Vec<u8>,
    byte_length: usize,
}

impl ChunkReassembler {
    pub(super) fn new() -> Self {
        Self {
            chunk_id: String::new(),
            count: 0,
            next: 0,
            bytes: Vec::new(),
            byte_length: 0,
        }
    }

    pub(super) fn push(&mut self, f: &Value) -> Option<Value> {
        if f.get("type").and_then(Value::as_str) != Some("rpc_chunk") {
            self.reset();
            return Some(f.clone());
        }
        let cid = f.get("chunkId")?.as_str()?.to_string();
        let idx = f.get("index")?.as_u64()? as usize;
        let cnt = f.get("count")?.as_u64()? as usize;
        let bl = f.get("byteLength")?.as_u64()? as usize;
        let data = f.get("data")?.as_str()?;
        if !(2..=512).contains(&cnt) || bl > 64 * 1024 * 1024 {
            self.reset();
            return None;
        }
        if self.count == 0 {
            if idx != 0 {
                self.reset();
                return None;
            }
            self.chunk_id = cid.clone();
            self.count = cnt;
            self.byte_length = bl;
            self.bytes = Vec::with_capacity(bl.min(4 * 1024 * 1024));
            self.next = 0;
        }
        if self.chunk_id != cid || cnt != self.count || idx != self.next {
            self.reset();
            return None;
        }
        if let Ok(dec) = base64::engine::general_purpose::STANDARD.decode(data) {
            self.bytes.extend_from_slice(&dec);
        }
        self.next += 1;
        if self.next == self.count {
            let assembled = std::mem::take(&mut self.bytes);
            self.reset();
            if assembled.len() == bl
                && let Ok(v) = serde_json::from_slice::<Value>(&assembled)
            {
                return Some(v);
            }
        }
        None
    }

    fn reset(&mut self) {
        self.chunk_id.clear();
        self.count = 0;
        self.next = 0;
        self.bytes.clear();
        self.byte_length = 0;
    }
}
