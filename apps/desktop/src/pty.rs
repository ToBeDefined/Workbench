use std::ffi::CString;
use std::io;
use std::os::raw::c_int;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

pub struct PtySession {
    master: Arc<Mutex<c_int>>,
    child: libc::pid_t,
    closed: Arc<AtomicBool>,
    rx: Arc<Mutex<mpsc::Receiver<Vec<u8>>>>,
}

unsafe impl Send for PtySession {}
unsafe impl Sync for PtySession {}

impl PtySession {
    pub fn spawn_shell(cwd: &str, cols: u16, rows: u16) -> io::Result<Arc<Self>> {
        let mut master: c_int = -1;
        #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
        let mut ws = libc::winsize {
            ws_row: rows.max(4),
            ws_col: cols.max(20),
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        let cwd_c = CString::new(if cwd.trim().is_empty() {
            "/".to_string()
        } else {
            cwd.to_string()
        })
        .unwrap_or_else(|_| CString::new("/").unwrap());

        unsafe {
            #[cfg(target_os = "macos")]
            let winp: *mut libc::winsize = &mut ws;
            #[cfg(not(target_os = "macos"))]
            let winp: *const libc::winsize = &ws;
            let pid = libc::forkpty(
                &mut master,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                winp,
            );
            if pid < 0 {
                return Err(io::Error::last_os_error());
            }
            if pid == 0 {
                libc::chdir(cwd_c.as_ptr());
                let term = CString::new("TERM=xterm-256color").unwrap();
                let color = CString::new("COLORTERM=truecolor").unwrap();
                libc::putenv(term.into_raw());
                libc::putenv(color.into_raw());
                let zsh = CString::new("/bin/zsh").unwrap();
                let sh = CString::new("/bin/sh").unwrap();
                let argv = [zsh.as_ptr(), c"-i".as_ptr(), std::ptr::null()];
                if libc::access(zsh.as_ptr(), libc::X_OK) == 0 {
                    libc::execv(zsh.as_ptr(), argv.as_ptr());
                }
                let argv_sh = [sh.as_ptr(), std::ptr::null()];
                libc::execv(sh.as_ptr(), argv_sh.as_ptr());
                libc::_exit(127);
            }

            let flags = libc::fcntl(master, libc::F_GETFL, 0);
            libc::fcntl(master, libc::F_SETFL, flags | libc::O_NONBLOCK);

            let (tx, rx) = mpsc::channel::<Vec<u8>>();
            let closed = Arc::new(AtomicBool::new(false));
            let reader_closed = Arc::clone(&closed);
            std::thread::Builder::new()
                .name("workstation-pty-reader".into())
                .spawn(move || {
                    let mut buf = [0u8; 16384];
                    while !reader_closed.load(Ordering::SeqCst) {
                        let n = libc::read(master, buf.as_mut_ptr().cast(), buf.len());
                        if n > 0 {
                            if tx.send(buf[..n as usize].to_vec()).is_err() {
                                break;
                            }
                        } else if n == 0 {
                            break;
                        } else {
                            let err = io::Error::last_os_error().raw_os_error();
                            if err == Some(libc::EAGAIN) || err == Some(libc::EWOULDBLOCK) {
                                std::thread::sleep(Duration::from_millis(20));
                                continue;
                            }
                            break;
                        }
                    }
                })
                .ok();

            Ok(Arc::new(Self {
                master: Arc::new(Mutex::new(master)),
                child: pid,
                closed,
                rx: Arc::new(Mutex::new(rx)),
            }))
        }
    }

    pub fn write(&self, bytes: &[u8]) {
        let fd = *self.master.lock().unwrap();
        if fd < 0 {
            return;
        }
        let mut written = 0usize;
        while written < bytes.len() {
            let n =
                unsafe { libc::write(fd, bytes[written..].as_ptr().cast(), bytes.len() - written) };
            if n > 0 {
                written += n as usize;
            } else {
                break;
            }
        }
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        let fd = *self.master.lock().unwrap();
        if fd < 0 || cols == 0 || rows == 0 {
            return;
        }
        let ws = libc::winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        unsafe {
            libc::ioctl(fd, libc::TIOCSWINSZ as _, &ws as *const libc::winsize);
        }
    }

    pub fn drain_output(&self, max_chunks: usize) -> Vec<u8> {
        let rx = self.rx.lock().unwrap();
        let mut out = Vec::new();
        for _ in 0..max_chunks {
            match rx.try_recv() {
                Ok(chunk) => out.extend_from_slice(&chunk),
                Err(_) => break,
            }
        }
        out
    }

    pub fn is_running(&self) -> bool {
        !self.closed.load(Ordering::SeqCst)
    }

    pub fn stop(&self) {
        if self.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        unsafe {
            libc::kill(self.child, libc::SIGHUP);
            let mut status: c_int = 0;
            libc::waitpid(self.child, &mut status, libc::WNOHANG);
            let mut fd = self.master.lock().unwrap();
            if *fd >= 0 {
                libc::close(*fd);
                *fd = -1;
            }
        }
    }
}

impl Drop for PtySession {
    fn drop(&mut self) {
        self.stop();
    }
}
