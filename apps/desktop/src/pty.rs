use std::ffi::CString;
use std::io;
use std::os::raw::c_int;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

pub const MIN_PTY_COLS: u16 = 20;
pub const MIN_PTY_ROWS: u16 = 4;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PtyExitStatus {
    Exited(i32),
    Signaled(i32),
    Stopped,
    IoError(String),
}

impl PtyExitStatus {
    pub fn summary(&self) -> String {
        match self {
            Self::Exited(code) => format!("Shell 已退出（退出码 {code}）"),
            Self::Signaled(sig) => format!("Shell 已终止（信号 {sig}）"),
            Self::Stopped => "Shell 会话已停止".to_string(),
            Self::IoError(err) => format!("Shell 通道异常关闭（{err}）"),
        }
    }

    pub fn is_clean_exit(&self) -> bool {
        matches!(self, Self::Exited(0) | Self::Stopped)
    }
}

pub fn clamp_pty_size(cols: u16, rows: u16) -> (u16, u16) {
    (cols.max(MIN_PTY_COLS), rows.max(MIN_PTY_ROWS))
}

pub struct PtySession {
    master: Arc<Mutex<c_int>>,
    child: libc::pid_t,
    closed: Arc<AtomicBool>,
    reaped: Arc<AtomicBool>,
    last_size: Mutex<(u16, u16)>,
    exit_status: Arc<Mutex<Option<PtyExitStatus>>>,
    rx: Arc<Mutex<mpsc::Receiver<Vec<u8>>>>,
}

unsafe impl Send for PtySession {}
unsafe impl Sync for PtySession {}

fn reap_child(pid: libc::pid_t, reaped: &AtomicBool, max_wait_ms: u64) -> Option<PtyExitStatus> {
    if reaped.load(Ordering::SeqCst) {
        return None;
    }
    let attempts = (max_wait_ms / 10).max(1);
    for idx in 0..attempts {
        let mut status: c_int = 0;
        let res = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
        if res == pid {
            reaped.store(true, Ordering::SeqCst);
            if libc::WIFEXITED(status) {
                return Some(PtyExitStatus::Exited(libc::WEXITSTATUS(status)));
            }
            if libc::WIFSIGNALED(status) {
                return Some(PtyExitStatus::Signaled(libc::WTERMSIG(status)));
            }
            return Some(PtyExitStatus::Exited(0));
        }
        if res < 0 {
            reaped.store(true, Ordering::SeqCst);
            return None;
        }
        if idx + 1 < attempts {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    None
}

impl PtySession {
    pub fn spawn_shell(cwd: &str, cols: u16, rows: u16) -> io::Result<Arc<Self>> {
        let resolved_cwd = if cwd.trim().is_empty() {
            "/"
        } else {
            let path = Path::new(cwd);
            let meta = std::fs::metadata(path).map_err(|e| {
                io::Error::new(
                    e.kind(),
                    format!("working directory '{cwd}' unavailable: {e}"),
                )
            })?;
            if !meta.is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("working directory '{cwd}' is not a directory"),
                ));
            }
            cwd
        };

        let (init_cols, init_rows) = clamp_pty_size(cols, rows);
        let mut master: c_int = -1;
        #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
        let mut ws = libc::winsize {
            ws_row: init_rows,
            ws_col: init_cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        let cwd_c = CString::new(resolved_cwd).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "working directory contains interior NUL byte",
            )
        })?;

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
            let master_arc = Arc::new(Mutex::new(master));
            let closed = Arc::new(AtomicBool::new(false));
            let reaped = Arc::new(AtomicBool::new(false));
            let exit_status = Arc::new(Mutex::new(None::<PtyExitStatus>));

            let reader_master = Arc::clone(&master_arc);
            let reader_closed = Arc::clone(&closed);
            let reader_reaped = Arc::clone(&reaped);
            let reader_exit = Arc::clone(&exit_status);

            std::thread::Builder::new()
                .name("workstation-pty-reader".into())
                .spawn(move || {
                    let mut buf = [0u8; 16384];
                    let mut read_err_msg: Option<String> = None;
                    while !reader_closed.load(Ordering::SeqCst) {
                        let n = libc::read(master, buf.as_mut_ptr().cast(), buf.len());
                        if n > 0 {
                            if tx.send(buf[..n as usize].to_vec()).is_err() {
                                break;
                            }
                        } else if n == 0 {
                            break;
                        } else {
                            let err = io::Error::last_os_error();
                            let raw = err.raw_os_error();
                            if raw == Some(libc::EAGAIN) || raw == Some(libc::EWOULDBLOCK) {
                                std::thread::sleep(Duration::from_millis(20));
                                continue;
                            }
                            if raw != Some(libc::EIO) && raw != Some(libc::EBADF) {
                                read_err_msg = Some(err.to_string());
                            }
                            break;
                        }
                    }

                    let reaped_status = reap_child(pid, &reader_reaped, 200);
                    {
                        let mut slot = reader_exit.lock().unwrap();
                        if slot.is_none() {
                            *slot = reaped_status.or_else(|| {
                                read_err_msg
                                    .map(PtyExitStatus::IoError)
                                    .or(Some(PtyExitStatus::Exited(0)))
                            });
                        }
                    }
                    reader_closed.store(true, Ordering::SeqCst);
                    let mut fd = reader_master.lock().unwrap();
                    if *fd >= 0 {
                        libc::close(*fd);
                        *fd = -1;
                    }
                })
                .ok();

            Ok(Arc::new(Self {
                master: master_arc,
                child: pid,
                closed,
                reaped,
                last_size: Mutex::new((init_cols, init_rows)),
                exit_status,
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

    pub fn resize(&self, cols: u16, rows: u16) -> bool {
        if cols == 0 || rows == 0 {
            return false;
        }
        let next = clamp_pty_size(cols, rows);
        {
            let mut last = self.last_size.lock().unwrap();
            if *last == next {
                return false;
            }
            *last = next;
        }
        let fd = *self.master.lock().unwrap();
        if fd < 0 {
            return false;
        }
        let ws = libc::winsize {
            ws_row: next.1,
            ws_col: next.0,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        unsafe {
            libc::ioctl(fd, libc::TIOCSWINSZ as _, &ws as *const libc::winsize);
        }
        true
    }

    pub fn size(&self) -> (u16, u16) {
        *self.last_size.lock().unwrap()
    }

    pub fn exit_status(&self) -> Option<PtyExitStatus> {
        self.exit_status.lock().unwrap().clone()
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
        let was_closed = self.closed.swap(true, Ordering::SeqCst);
        if !was_closed {
            {
                let mut slot = self.exit_status.lock().unwrap();
                if slot.is_none() {
                    *slot = Some(PtyExitStatus::Stopped);
                }
            }
            unsafe {
                libc::kill(self.child, libc::SIGHUP);
            }
            let _ = reap_child(self.child, &self.reaped, 50);
        }
        let mut fd = self.master.lock().unwrap();
        if *fd >= 0 {
            unsafe {
                libc::close(*fd);
            }
            *fd = -1;
        }
    }
}

impl Drop for PtySession {
    fn drop(&mut self) {
        self.stop();
    }
}
