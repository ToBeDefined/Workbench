use std::ffi::CString;
use std::io;
use std::os::raw::c_int;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc;

pub const MIN_PTY_COLS: u16 = 20;
pub const MIN_PTY_ROWS: u16 = 4;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PtyExitStatus {
    Exited(i32),
    Signaled(i32),
    Stopped,
    IoError(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PtyEvent {
    Output(Vec<u8>),
    Exited(PtyExitStatus),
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
    wake_write: Mutex<c_int>,
    child: libc::pid_t,
    closed: Arc<AtomicBool>,
    last_size: Mutex<(u16, u16)>,
    exit_status: Arc<Mutex<Option<PtyExitStatus>>>,
    rx: Mutex<Option<mpsc::UnboundedReceiver<PtyEvent>>>,
}

unsafe impl Send for PtySession {}
unsafe impl Sync for PtySession {}

fn set_fd_nonblock_and_cloexec(fd: c_int) -> io::Result<()> {
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL, 0);
        if flags < 0 {
            return Err(io::Error::last_os_error());
        }
        if libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) < 0 {
            return Err(io::Error::last_os_error());
        }
        let fd_flags = libc::fcntl(fd, libc::F_GETFD, 0);
        if fd_flags < 0 {
            return Err(io::Error::last_os_error());
        }
        if libc::fcntl(fd, libc::F_SETFD, fd_flags | libc::FD_CLOEXEC) < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

fn create_wake_pipe() -> io::Result<(c_int, c_int)> {
    let mut fds: [c_int; 2] = [-1, -1];
    if unsafe { libc::pipe(fds.as_mut_ptr()) } < 0 {
        return Err(io::Error::last_os_error());
    }
    if let Err(err) =
        set_fd_nonblock_and_cloexec(fds[0]).and_then(|()| set_fd_nonblock_and_cloexec(fds[1]))
    {
        unsafe {
            libc::close(fds[0]);
            libc::close(fds[1]);
        }
        return Err(err);
    }
    Ok((fds[0], fds[1]))
}

fn exit_status_from_wait(status: c_int) -> PtyExitStatus {
    if libc::WIFEXITED(status) {
        return PtyExitStatus::Exited(libc::WEXITSTATUS(status));
    }
    if libc::WIFSIGNALED(status) {
        return PtyExitStatus::Signaled(libc::WTERMSIG(status));
    }
    PtyExitStatus::Exited(0)
}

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
            return Some(exit_status_from_wait(status));
        }
        if res < 0 {
            if io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            reaped.store(true, Ordering::SeqCst);
            return None;
        }
        if idx + 1 < attempts {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    None
}

fn reap_child_blocking(pid: libc::pid_t, reaped: &AtomicBool) -> Option<PtyExitStatus> {
    if reaped.load(Ordering::SeqCst) {
        return None;
    }
    loop {
        let mut status: c_int = 0;
        let res = unsafe { libc::waitpid(pid, &mut status, 0) };
        if res == pid {
            reaped.store(true, Ordering::SeqCst);
            return Some(exit_status_from_wait(status));
        }
        if res < 0 {
            if io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            reaped.store(true, Ordering::SeqCst);
            return None;
        }
    }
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
        let (wake_read, wake_write) = create_wake_pipe()?;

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
                let err = io::Error::last_os_error();
                libc::close(wake_read);
                libc::close(wake_write);
                return Err(err);
            }
            if pid == 0 {
                libc::close(wake_read);
                libc::close(wake_write);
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

            let _ = set_fd_nonblock_and_cloexec(master);

            let (tx, rx) = mpsc::unbounded_channel::<PtyEvent>();
            let master_arc = Arc::new(Mutex::new(master));
            let closed = Arc::new(AtomicBool::new(false));
            let reaped = Arc::new(AtomicBool::new(false));
            let exit_status = Arc::new(Mutex::new(None::<PtyExitStatus>));

            let reader_master = Arc::clone(&master_arc);
            let reader_closed = Arc::clone(&closed);
            let reader_reaped = Arc::clone(&reaped);
            let reader_exit = Arc::clone(&exit_status);

            let spawn_res = std::thread::Builder::new()
                .name("workstation-pty-reader".into())
                .spawn(move || {
                    let mut buf = [0u8; 16384];
                    let mut read_err_msg: Option<String> = None;
                    let mut fds = [
                        libc::pollfd {
                            fd: master,
                            events: libc::POLLIN,
                            revents: 0,
                        },
                        libc::pollfd {
                            fd: wake_read,
                            events: libc::POLLIN,
                            revents: 0,
                        },
                    ];

                    'read_loop: while !reader_closed.load(Ordering::SeqCst) {
                        fds[0].revents = 0;
                        fds[1].revents = 0;
                        let poll_res = libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, -1);
                        if poll_res < 0 {
                            let err = io::Error::last_os_error();
                            if err.raw_os_error() == Some(libc::EINTR) {
                                continue;
                            }
                            read_err_msg = Some(err.to_string());
                            break;
                        }

                        if reader_closed.load(Ordering::SeqCst)
                            || (fds[1].revents
                                & (libc::POLLIN | libc::POLLHUP | libc::POLLERR | libc::POLLNVAL))
                                != 0
                        {
                            break;
                        }

                        let master_revents = fds[0].revents;
                        let master_hangup = (master_revents
                            & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL))
                            != 0;
                        if (master_revents & libc::POLLIN) != 0 || master_hangup {
                            loop {
                                if reader_closed.load(Ordering::SeqCst) {
                                    break 'read_loop;
                                }
                                let n = libc::read(master, buf.as_mut_ptr().cast(), buf.len());
                                if n > 0 {
                                    if tx
                                        .send(PtyEvent::Output(buf[..n as usize].to_vec()))
                                        .is_err()
                                    {
                                        break 'read_loop;
                                    }
                                } else if n == 0 {
                                    break 'read_loop;
                                } else {
                                    let err = io::Error::last_os_error();
                                    let raw = err.raw_os_error();
                                    if raw == Some(libc::EINTR) {
                                        continue;
                                    }
                                    if raw == Some(libc::EAGAIN) || raw == Some(libc::EWOULDBLOCK) {
                                        if master_hangup {
                                            break 'read_loop;
                                        }
                                        break;
                                    }
                                    if raw != Some(libc::EIO) && raw != Some(libc::EBADF) {
                                        read_err_msg = Some(err.to_string());
                                    }
                                    break 'read_loop;
                                }
                            }
                        }
                    }

                    {
                        let mut fd = reader_master.lock().unwrap();
                        if *fd >= 0 {
                            libc::close(*fd);
                            *fd = -1;
                        }
                    }

                    let mut reaped_status = reap_child(pid, &reader_reaped, 200);
                    if !reader_reaped.load(Ordering::SeqCst) {
                        if !reader_closed.load(Ordering::SeqCst) {
                            libc::kill(pid, libc::SIGHUP);
                            reaped_status =
                                reaped_status.or_else(|| reap_child(pid, &reader_reaped, 100));
                        }
                        if !reader_reaped.load(Ordering::SeqCst) {
                            libc::kill(pid, libc::SIGKILL);
                            reaped_status =
                                reaped_status.or_else(|| reap_child_blocking(pid, &reader_reaped));
                        }
                    }

                    let final_status = {
                        let mut slot = reader_exit.lock().unwrap();
                        if slot.is_none() {
                            *slot = reaped_status.or_else(|| {
                                read_err_msg
                                    .map(PtyExitStatus::IoError)
                                    .or(Some(PtyExitStatus::Exited(0)))
                            });
                        }
                        slot.clone().unwrap_or(PtyExitStatus::Exited(0))
                    };

                    reader_closed.store(true, Ordering::SeqCst);
                    let _ = tx.send(PtyEvent::Exited(final_status));
                    libc::close(wake_read);
                });

            if let Err(err) = spawn_res {
                libc::close(master);
                libc::close(wake_read);
                libc::close(wake_write);
                libc::kill(pid, libc::SIGKILL);
                let _ = reap_child_blocking(pid, &reaped);
                return Err(err);
            }

            Ok(Arc::new(Self {
                master: master_arc,
                wake_write: Mutex::new(wake_write),
                child: pid,
                closed,
                last_size: Mutex::new((init_cols, init_rows)),
                exit_status,
                rx: Mutex::new(Some(rx)),
            }))
        }
    }

    pub fn write(&self, bytes: &[u8]) {
        if self.closed.load(Ordering::SeqCst) {
            return;
        }
        let guard = self.master.lock().unwrap();
        let fd = *guard;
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
        if cols == 0 || rows == 0 || self.closed.load(Ordering::SeqCst) {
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
        let guard = self.master.lock().unwrap();
        let fd = *guard;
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

    pub fn child_pid(&self) -> libc::pid_t {
        self.child
    }

    pub fn exit_status(&self) -> Option<PtyExitStatus> {
        self.exit_status.lock().unwrap().clone()
    }

    pub fn take_event_rx(&self) -> Option<mpsc::UnboundedReceiver<PtyEvent>> {
        self.rx.lock().unwrap().take()
    }

    pub fn drain_output(&self, max_chunks: usize) -> Vec<u8> {
        let mut guard = self.rx.lock().unwrap();
        let Some(rx) = guard.as_mut() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let mut chunks = 0usize;
        while chunks < max_chunks {
            match rx.try_recv() {
                Ok(PtyEvent::Output(chunk)) => {
                    out.extend_from_slice(&chunk);
                    chunks += 1;
                }
                Ok(PtyEvent::Exited(_)) => {}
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
            let wake_fd = *self.wake_write.lock().unwrap();
            if wake_fd >= 0 {
                let byte = [1u8; 1];
                unsafe {
                    let _ = libc::write(wake_fd, byte.as_ptr().cast(), byte.len());
                }
            }
        }
    }
}

impl Drop for PtySession {
    fn drop(&mut self) {
        self.stop();
        let mut wake_fd = self.wake_write.lock().unwrap();
        if *wake_fd >= 0 {
            unsafe {
                libc::close(*wake_fd);
            }
            *wake_fd = -1;
        }
    }
}
