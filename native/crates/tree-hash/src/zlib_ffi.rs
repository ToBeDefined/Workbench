// ---- Streaming system zlib deflate for writing loose git objects (no extra crates or subprocess needed) ----

use std::ffi::{c_char, c_int, c_uint, c_ulong, c_void};
use std::io::{self, Write};
use std::ptr;

const Z_OK: c_int = 0;
const Z_STREAM_END: c_int = 1;
const Z_BUF_ERROR: c_int = -5;
const Z_NO_FLUSH: c_int = 0;
const Z_FINISH: c_int = 4;

#[repr(C)]
struct ZStream {
    next_in: *const u8,
    avail_in: c_uint,
    total_in: c_ulong,
    next_out: *mut u8,
    avail_out: c_uint,
    total_out: c_ulong,
    msg: *const c_char,
    state: *mut c_void,
    zalloc: *mut c_void,
    zfree: *mut c_void,
    opaque: *mut c_void,
    data_type: c_int,
    adler: c_ulong,
    reserved: c_ulong,
}

#[link(name = "z")]
unsafe extern "C" {
    fn zlibVersion() -> *const c_char;
    fn deflateInit_(
        strm: *mut ZStream,
        level: c_int,
        version: *const c_char,
        stream_size: c_int,
    ) -> c_int;
    fn deflate(strm: *mut ZStream, flush: c_int) -> c_int;
    fn deflateEnd(strm: *mut ZStream) -> c_int;
}

pub(crate) struct StreamDeflater<W: Write> {
    strm: Box<ZStream>,
    writer: W,
    out_buf: Vec<u8>,
    initialized: bool,
}

impl<W: Write> StreamDeflater<W> {
    pub(crate) fn new_level6(writer: W, out_buf_size: usize) -> io::Result<Self> {
        let mut strm = Box::new(ZStream {
            next_in: ptr::null(),
            avail_in: 0,
            total_in: 0,
            next_out: ptr::null_mut(),
            avail_out: 0,
            total_out: 0,
            msg: ptr::null(),
            state: ptr::null_mut(),
            zalloc: ptr::null_mut(),
            zfree: ptr::null_mut(),
            opaque: ptr::null_mut(),
            data_type: 0,
            adler: 0,
            reserved: 0,
        });
        let rc = unsafe {
            deflateInit_(
                strm.as_mut(),
                6,
                zlibVersion(),
                std::mem::size_of::<ZStream>() as c_int,
            )
        };
        if rc != Z_OK {
            return Err(io::Error::other(format!(
                "zlib deflateInit_ failed rc={rc}"
            )));
        }
        Ok(Self {
            strm,
            writer,
            out_buf: vec![0u8; out_buf_size.max(4096)],
            initialized: true,
        })
    }

    pub(crate) fn write_chunk(&mut self, mut input: &[u8]) -> io::Result<()> {
        while !input.is_empty() {
            let chunk_len = input.len().min(c_uint::MAX as usize);
            self.strm.next_in = input.as_ptr();
            self.strm.avail_in = chunk_len as c_uint;
            while self.strm.avail_in > 0 {
                self.strm.next_out = self.out_buf.as_mut_ptr();
                self.strm.avail_out = self.out_buf.len() as c_uint;
                let rc = unsafe { deflate(self.strm.as_mut(), Z_NO_FLUSH) };
                if rc != Z_OK && rc != Z_BUF_ERROR {
                    return Err(io::Error::other(format!("zlib deflate failed rc={rc}")));
                }
                let produced = self.out_buf.len() - self.strm.avail_out as usize;
                if produced > 0 {
                    self.writer.write_all(&self.out_buf[..produced])?;
                }
            }
            input = &input[chunk_len..];
        }
        Ok(())
    }

    pub(crate) fn finish(mut self) -> io::Result<()> {
        self.strm.next_in = ptr::null();
        self.strm.avail_in = 0;
        loop {
            self.strm.next_out = self.out_buf.as_mut_ptr();
            self.strm.avail_out = self.out_buf.len() as c_uint;
            let rc = unsafe { deflate(self.strm.as_mut(), Z_FINISH) };
            let produced = self.out_buf.len() - self.strm.avail_out as usize;
            if produced > 0 {
                self.writer.write_all(&self.out_buf[..produced])?;
            }
            if rc == Z_STREAM_END {
                break;
            }
            if rc != Z_OK && rc != Z_BUF_ERROR {
                return Err(io::Error::other(format!(
                    "zlib deflate finish failed rc={rc}"
                )));
            }
        }
        self.writer.flush()?;
        let rc = unsafe { deflateEnd(self.strm.as_mut()) };
        self.initialized = false;
        if rc != Z_OK {
            return Err(io::Error::other(format!("zlib deflateEnd failed rc={rc}")));
        }
        Ok(())
    }
}

impl<W: Write> Drop for StreamDeflater<W> {
    fn drop(&mut self) {
        if self.initialized {
            unsafe {
                let _ = deflateEnd(self.strm.as_mut());
            }
            self.initialized = false;
        }
    }
}
