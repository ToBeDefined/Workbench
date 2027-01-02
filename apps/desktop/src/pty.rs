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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PtyPollEvent {
    Wake,
    Readable { hangup: bool },
}

pub(crate) trait PtyBackend: Send + Sync {
    fn child_pid(&self) -> libc::pid_t;
    fn wait_ready(&self) -> io::Result<PtyPollEvent>;
    fn read(&self, buf: &mut [u8]) -> io::Result<usize>;
    fn write(&self, bytes: &[u8]) -> io::Result<usize>;
    fn resize(&self, cols: u16, rows: u16) -> io::Result<()>;
    fn kill(&self, sig: c_int) -> io::Result<()>;
    fn wait_nohang(&self) -> io::Result<Option<PtyExitStatus>>;
    fn wait_blocking(&self) -> io::Result<Option<PtyExitStatus>>;
    fn wake(&self);
    fn close_master(&self);
    fn close_wake_read(&self);
    fn close_wake_write(&self);
}

struct PosixPtyBackend {
    master: Mutex<c_int>,
    poll_master_fd: c_int,
    wake_read: Mutex<c_int>,
    poll_wake_read_fd: c_int,
    wake_write: Mutex<c_int>,
    child: libc::pid_t,
}

impl PosixPtyBackend {
    fn spawn_shell(cwd_c: &CString, init_cols: u16, init_rows: u16) -> io::Result<Self> {
        let mut master: c_int = -1;
        #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
        let mut ws = libc::winsize {
            ws_row: init_rows,
            ws_col: init_cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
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
            Ok(Self {
                master: Mutex::new(master),
                poll_master_fd: master,
                wake_read: Mutex::new(wake_read),
                poll_wake_read_fd: wake_read,
                wake_write: Mutex::new(wake_write),
                child: pid,
            })
        }
    }
}

impl PtyBackend for PosixPtyBackend {
    fn child_pid(&self) -> libc::pid_t {
        self.child
    }

    fn wait_ready(&self) -> io::Result<PtyPollEvent> {
        let mut fds = [
            libc::pollfd {
                fd: self.poll_master_fd,
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: self.poll_wake_read_fd,
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        let poll_res = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, -1) };
        if poll_res < 0 {
            return Err(io::Error::last_os_error());
        }
        if (fds[1].revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR | libc::POLLNVAL)) != 0 {
            return Ok(PtyPollEvent::Wake);
        }
        let master_revents = fds[0].revents;
        let hangup = (master_revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL)) != 0;
        if (master_revents & libc::POLLIN) != 0 || hangup {
            return Ok(PtyPollEvent::Readable { hangup });
        }
        Ok(PtyPollEvent::Readable { hangup: false })
    }

    fn read(&self, buf: &mut [u8]) -> io::Result<usize> {
        let n = unsafe { libc::read(self.poll_master_fd, buf.as_mut_ptr().cast(), buf.len()) };
        if n < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(n as usize)
        }
    }

    fn write(&self, bytes: &[u8]) -> io::Result<usize> {
        let guard = self.master.lock().unwrap();
        let fd = *guard;
        if fd < 0 {
            return Ok(0);
        }
        let n = unsafe { libc::write(fd, bytes.as_ptr().cast(), bytes.len()) };
        if n < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(n as usize)
        }
    }

    fn resize(&self, cols: u16, rows: u16) -> io::Result<()> {
        let guard = self.master.lock().unwrap();
        let fd = *guard;
        if fd < 0 {
            return Err(io::Error::from_raw_os_error(libc::EBADF));
        }
        let ws = libc::winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        let rc = unsafe { libc::ioctl(fd, libc::TIOCSWINSZ as _, &ws as *const libc::winsize) };
        if rc < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    fn kill(&self, sig: c_int) -> io::Result<()> {
        let rc = unsafe { libc::kill(self.child, sig) };
        if rc < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    fn wait_nohang(&self) -> io::Result<Option<PtyExitStatus>> {
        let mut status: c_int = 0;
        let res = unsafe { libc::waitpid(self.child, &mut status, libc::WNOHANG) };
        if res == self.child {
            Ok(Some(exit_status_from_wait(status)))
        } else if res == 0 {
            Ok(None)
        } else {
            Err(io::Error::last_os_error())
        }
    }

    fn wait_blocking(&self) -> io::Result<Option<PtyExitStatus>> {
        let mut status: c_int = 0;
        let res = unsafe { libc::waitpid(self.child, &mut status, 0) };
        if res == self.child {
            Ok(Some(exit_status_from_wait(status)))
        } else if res == 0 {
            Ok(None)
        } else {
            Err(io::Error::last_os_error())
        }
    }

    fn wake(&self) {
        let wake_fd = *self.wake_write.lock().unwrap();
        if wake_fd >= 0 {
            let byte = [1u8; 1];
            unsafe {
                let _ = libc::write(wake_fd, byte.as_ptr().cast(), byte.len());
            }
        }
    }

    fn close_master(&self) {
        let mut fd = self.master.lock().unwrap();
        if *fd >= 0 {
            unsafe {
                libc::close(*fd);
            }
            *fd = -1;
        }
    }

    fn close_wake_read(&self) {
        let mut fd = self.wake_read.lock().unwrap();
        if *fd >= 0 {
            unsafe {
                libc::close(*fd);
            }
            *fd = -1;
        }
    }

    fn close_wake_write(&self) {
        let mut fd = self.wake_write.lock().unwrap();
        if *fd >= 0 {
            unsafe {
                libc::close(*fd);
            }
            *fd = -1;
        }
    }
}

pub struct PtySession {
    backend: Arc<dyn PtyBackend>,
    closed: Arc<AtomicBool>,
    last_size: Mutex<(u16, u16)>,
    exit_status: Arc<Mutex<Option<PtyExitStatus>>>,
    rx: Mutex<Option<mpsc::UnboundedReceiver<PtyEvent>>>,
}

fn validate_spawn_cwd(cwd: &str) -> io::Result<CString> {
    let resolved_cwd = if cwd.trim().is_empty() {
        "/"
    } else {
        if cwd.as_bytes().contains(&0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "working directory contains interior NUL byte",
            ));
        }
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
    CString::new(resolved_cwd).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "working directory contains interior NUL byte",
        )
    })
}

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

fn reap_child(
    backend: &dyn PtyBackend,
    reaped: &AtomicBool,
    max_wait_ms: u64,
    step_sleep: Duration,
) -> Option<PtyExitStatus> {
    if reaped.load(Ordering::SeqCst) {
        return None;
    }
    let step_ms = step_sleep.as_millis().max(1) as u64;
    let attempts = (max_wait_ms / step_ms).max(1);
    for idx in 0..attempts {
        match backend.wait_nohang() {
            Ok(Some(status)) => {
                reaped.store(true, Ordering::SeqCst);
                return Some(status);
            }
            Ok(None) => {
                if idx + 1 < attempts {
                    std::thread::sleep(step_sleep);
                }
            }
            Err(err) => {
                if err.raw_os_error() == Some(libc::EINTR) {
                    continue;
                }
                reaped.store(true, Ordering::SeqCst);
                return None;
            }
        }
    }
    None
}

fn reap_child_blocking(backend: &dyn PtyBackend, reaped: &AtomicBool) -> Option<PtyExitStatus> {
    if reaped.load(Ordering::SeqCst) {
        return None;
    }
    loop {
        match backend.wait_blocking() {
            Ok(Some(status)) => {
                reaped.store(true, Ordering::SeqCst);
                return Some(status);
            }
            Ok(None) => {
                reaped.store(true, Ordering::SeqCst);
                return None;
            }
            Err(err) => {
                if err.raw_os_error() == Some(libc::EINTR) {
                    continue;
                }
                reaped.store(true, Ordering::SeqCst);
                return None;
            }
        }
    }
}

impl PtySession {
    pub fn spawn_shell(cwd: &str, cols: u16, rows: u16) -> io::Result<Arc<Self>> {
        let cwd_c = validate_spawn_cwd(cwd)?;
        let (init_cols, init_rows) = clamp_pty_size(cols, rows);
        let backend: Arc<dyn PtyBackend> =
            Arc::new(PosixPtyBackend::spawn_shell(&cwd_c, init_cols, init_rows)?);
        Self::from_backend_with_reap(
            backend,
            init_cols,
            init_rows,
            200,
            100,
            Duration::from_millis(10),
        )
    }

    #[cfg(test)]
    pub(crate) fn from_backend(
        backend: Arc<dyn PtyBackend>,
        cols: u16,
        rows: u16,
    ) -> io::Result<Arc<Self>> {
        let (init_cols, init_rows) = clamp_pty_size(cols, rows);
        Self::from_backend_with_reap(
            backend,
            init_cols,
            init_rows,
            5,
            5,
            Duration::from_millis(1),
        )
    }

    fn from_backend_with_reap(
        backend: Arc<dyn PtyBackend>,
        init_cols: u16,
        init_rows: u16,
        initial_reap_ms: u64,
        sighup_reap_ms: u64,
        reap_step: Duration,
    ) -> io::Result<Arc<Self>> {
        let (tx, rx) = mpsc::unbounded_channel::<PtyEvent>();
        let closed = Arc::new(AtomicBool::new(false));
        let reaped = Arc::new(AtomicBool::new(false));
        let exit_status = Arc::new(Mutex::new(None::<PtyExitStatus>));

        let reader_backend = Arc::clone(&backend);
        let reader_closed = Arc::clone(&closed);
        let reader_reaped = Arc::clone(&reaped);
        let reader_exit = Arc::clone(&exit_status);

        let spawn_res = std::thread::Builder::new()
            .name("workstation-pty-reader".into())
            .spawn(move || {
                let mut buf = [0u8; 16384];
                let mut read_err_msg: Option<String> = None;

                'read_loop: while !reader_closed.load(Ordering::SeqCst) {
                    let poll_event = match reader_backend.wait_ready() {
                        Ok(ev) => ev,
                        Err(err) => {
                            if err.raw_os_error() == Some(libc::EINTR) {
                                continue;
                            }
                            read_err_msg = Some(err.to_string());
                            break;
                        }
                    };

                    if reader_closed.load(Ordering::SeqCst)
                        || matches!(poll_event, PtyPollEvent::Wake)
                    {
                        break;
                    }

                    let master_hangup =
                        matches!(poll_event, PtyPollEvent::Readable { hangup: true });
                    loop {
                        if reader_closed.load(Ordering::SeqCst) {
                            break 'read_loop;
                        }
                        match reader_backend.read(&mut buf) {
                            Ok(n) if n > 0 => {
                                if tx.send(PtyEvent::Output(buf[..n].to_vec())).is_err() {
                                    break 'read_loop;
                                }
                            }
                            Ok(_) => {
                                break 'read_loop;
                            }
                            Err(err) => {
                                let raw = err.raw_os_error();
                                if raw == Some(libc::EINTR) {
                                    continue;
                                }
                                if raw == Some(libc::EAGAIN)
                                    || raw == Some(libc::EWOULDBLOCK)
                                    || err.kind() == io::ErrorKind::WouldBlock
                                {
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

                reader_backend.close_master();

                let mut reaped_status = reap_child(
                    reader_backend.as_ref(),
                    &reader_reaped,
                    initial_reap_ms,
                    reap_step,
                );
                if !reader_reaped.load(Ordering::SeqCst) {
                    if !reader_closed.load(Ordering::SeqCst) {
                        let _ = reader_backend.kill(libc::SIGHUP);
                        reaped_status = reaped_status.or_else(|| {
                            reap_child(
                                reader_backend.as_ref(),
                                &reader_reaped,
                                sighup_reap_ms,
                                reap_step,
                            )
                        });
                    }
                    if !reader_reaped.load(Ordering::SeqCst) {
                        let _ = reader_backend.kill(libc::SIGKILL);
                        reaped_status = reaped_status.or_else(|| {
                            reap_child_blocking(reader_backend.as_ref(), &reader_reaped)
                        });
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
                reader_backend.close_wake_read();
            });

        if let Err(err) = spawn_res {
            backend.close_master();
            backend.close_wake_read();
            backend.close_wake_write();
            let _ = backend.kill(libc::SIGKILL);
            let _ = reap_child_blocking(backend.as_ref(), &reaped);
            return Err(err);
        }

        Ok(Arc::new(Self {
            backend,
            closed,
            last_size: Mutex::new((init_cols, init_rows)),
            exit_status,
            rx: Mutex::new(Some(rx)),
        }))
    }

    pub fn write(&self, bytes: &[u8]) {
        if self.closed.load(Ordering::SeqCst) {
            return;
        }
        let mut written = 0usize;
        while written < bytes.len() {
            match self.backend.write(&bytes[written..]) {
                Ok(n) if n > 0 => written += n,
                _ => break,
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
        self.backend.resize(next.0, next.1).is_ok()
    }

    pub fn size(&self) -> (u16, u16) {
        *self.last_size.lock().unwrap()
    }

    pub fn child_pid(&self) -> libc::pid_t {
        self.backend.child_pid()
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
            let _ = self.backend.kill(libc::SIGHUP);
            self.backend.wake();
        }
    }
}

impl Drop for PtySession {
    fn drop(&mut self) {
        self.stop();
        self.backend.close_wake_write();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::Condvar;

    enum FakeReadStep {
        Data(Vec<u8>),
        Eof,
        Err(io::Error),
    }

    struct FakeBackendState {
        poll_queue: VecDeque<io::Result<PtyPollEvent>>,
        read_queue: VecDeque<FakeReadStep>,
        woken: bool,
        writes: Vec<Vec<u8>>,
        max_write_chunk: usize,
        resizes: Vec<(u16, u16)>,
        resize_fail: bool,
        kills: Vec<c_int>,
        wait_nohang_results: VecDeque<io::Result<Option<PtyExitStatus>>>,
        wait_blocking_result: Option<io::Result<Option<PtyExitStatus>>>,
        master_closed: bool,
        wake_read_closed: bool,
        wake_write_closed: bool,
    }

    impl Default for FakeBackendState {
        fn default() -> Self {
            Self {
                poll_queue: VecDeque::new(),
                read_queue: VecDeque::new(),
                woken: false,
                writes: Vec::new(),
                max_write_chunk: usize::MAX,
                resizes: Vec::new(),
                resize_fail: false,
                kills: Vec::new(),
                wait_nohang_results: VecDeque::new(),
                wait_blocking_result: None,
                master_closed: false,
                wake_read_closed: false,
                wake_write_closed: false,
            }
        }
    }

    struct FakePtyBackend {
        pid: libc::pid_t,
        state: Mutex<FakeBackendState>,
        cv: Condvar,
    }

    impl FakePtyBackend {
        fn new(pid: libc::pid_t, state: FakeBackendState) -> Arc<Self> {
            Arc::new(Self {
                pid,
                state: Mutex::new(state),
                cv: Condvar::new(),
            })
        }
    }

    impl PtyBackend for FakePtyBackend {
        fn child_pid(&self) -> libc::pid_t {
            self.pid
        }

        fn wait_ready(&self) -> io::Result<PtyPollEvent> {
            let mut st = self.state.lock().unwrap();
            loop {
                if let Some(ev) = st.poll_queue.pop_front() {
                    return ev;
                }
                if st.woken {
                    return Ok(PtyPollEvent::Wake);
                }
                st = self.cv.wait(st).unwrap();
            }
        }

        fn read(&self, buf: &mut [u8]) -> io::Result<usize> {
            let mut st = self.state.lock().unwrap();
            match st.read_queue.pop_front() {
                Some(FakeReadStep::Data(data)) => {
                    let n = data.len().min(buf.len());
                    buf[..n].copy_from_slice(&data[..n]);
                    Ok(n)
                }
                Some(FakeReadStep::Eof) | None => Ok(0),
                Some(FakeReadStep::Err(err)) => Err(err),
            }
        }

        fn write(&self, bytes: &[u8]) -> io::Result<usize> {
            let mut st = self.state.lock().unwrap();
            if st.master_closed {
                return Ok(0);
            }
            let n = bytes.len().min(st.max_write_chunk);
            st.writes.push(bytes[..n].to_vec());
            Ok(n)
        }

        fn resize(&self, cols: u16, rows: u16) -> io::Result<()> {
            let mut st = self.state.lock().unwrap();
            if st.resize_fail || st.master_closed {
                return Err(io::Error::from_raw_os_error(libc::EBADF));
            }
            st.resizes.push((cols, rows));
            Ok(())
        }

        fn kill(&self, sig: c_int) -> io::Result<()> {
            let mut st = self.state.lock().unwrap();
            st.kills.push(sig);
            Ok(())
        }

        fn wait_nohang(&self) -> io::Result<Option<PtyExitStatus>> {
            let mut st = self.state.lock().unwrap();
            st.wait_nohang_results.pop_front().unwrap_or(Ok(None))
        }

        fn wait_blocking(&self) -> io::Result<Option<PtyExitStatus>> {
            let mut st = self.state.lock().unwrap();
            st.wait_blocking_result.take().unwrap_or(Ok(None))
        }

        fn wake(&self) {
            let mut st = self.state.lock().unwrap();
            st.woken = true;
            self.cv.notify_all();
        }

        fn close_master(&self) {
            self.state.lock().unwrap().master_closed = true;
        }

        fn close_wake_read(&self) {
            self.state.lock().unwrap().wake_read_closed = true;
        }

        fn close_wake_write(&self) {
            self.state.lock().unwrap().wake_write_closed = true;
        }
    }

    fn collect_events_until_exit(
        rx: &mut mpsc::UnboundedReceiver<PtyEvent>,
    ) -> (Vec<u8>, PtyExitStatus) {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        rt.block_on(async {
            let mut output = Vec::new();
            let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
            loop {
                let ev = tokio::time::timeout_at(deadline, rx.recv())
                    .await
                    .expect("timed out waiting for PtyEvent")
                    .expect("pty event channel closed before Exited");
                match ev {
                    PtyEvent::Output(chunk) => output.extend_from_slice(&chunk),
                    PtyEvent::Exited(status) => return (output, status),
                }
            }
        })
    }

    #[test]
    fn pure_exit_status_summary_and_clean_exit_and_clamp() {
        assert_eq!(
            PtyExitStatus::Exited(0).summary(),
            "Shell 已退出（退出码 0）"
        );
        assert!(PtyExitStatus::Exited(0).is_clean_exit());

        assert_eq!(
            PtyExitStatus::Exited(127).summary(),
            "Shell 已退出（退出码 127）"
        );
        assert!(!PtyExitStatus::Exited(127).is_clean_exit());

        assert_eq!(
            PtyExitStatus::Signaled(9).summary(),
            "Shell 已终止（信号 9）"
        );
        assert!(!PtyExitStatus::Signaled(9).is_clean_exit());

        assert_eq!(PtyExitStatus::Stopped.summary(), "Shell 会话已停止");
        assert!(PtyExitStatus::Stopped.is_clean_exit());

        assert_eq!(
            PtyExitStatus::IoError("broken pipe".into()).summary(),
            "Shell 通道异常关闭（broken pipe）"
        );
        assert!(!PtyExitStatus::IoError("broken pipe".into()).is_clean_exit());

        assert_eq!(clamp_pty_size(0, 0), (MIN_PTY_COLS, MIN_PTY_ROWS));
        assert_eq!(clamp_pty_size(19, 3), (MIN_PTY_COLS, MIN_PTY_ROWS));
        assert_eq!(clamp_pty_size(80, 24), (80, 24));
    }

    #[test]
    fn spawn_shell_rejects_non_directory_and_interior_nul_cwd() {
        let nul_err = PtySession::spawn_shell("/tmp/bad\0dir", 80, 24)
            .err()
            .expect("interior NUL must fail");
        assert_eq!(nul_err.kind(), io::ErrorKind::InvalidInput);
        assert!(nul_err.to_string().contains("NUL"));

        let tmp_file = std::env::temp_dir().join(format!(
            "workstation-pty-not-dir-{}.txt",
            std::process::id()
        ));
        std::fs::write(&tmp_file, b"file").unwrap();
        let err = PtySession::spawn_shell(tmp_file.to_str().unwrap(), 80, 24)
            .err()
            .expect("non-directory CWD must fail");
        let _ = std::fs::remove_file(&tmp_file);
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        assert!(err.to_string().contains("not a directory"));
    }

    #[test]
    fn fake_backend_handles_partial_writes_and_resize_dedup_and_clamping() {
        let state = FakeBackendState {
            max_write_chunk: 3,
            wait_nohang_results: VecDeque::from([Ok(Some(PtyExitStatus::Exited(0)))]),
            ..Default::default()
        };
        let backend = FakePtyBackend::new(4242, state);
        let session = PtySession::from_backend(backend.clone(), 10, 2).unwrap();

        assert_eq!(session.child_pid(), 4242);
        assert_eq!(session.size(), (MIN_PTY_COLS, MIN_PTY_ROWS));

        // Partial write loop writes all 8 bytes in chunks of 3, 3, 2.
        session.write(b"abcdefgh");
        assert_eq!(
            backend.state.lock().unwrap().writes,
            vec![b"abc".to_vec(), b"def".to_vec(), b"gh".to_vec()]
        );

        // Zero dimensions rejected.
        assert!(!session.resize(0, 24));
        assert!(!session.resize(80, 0));

        // Clamped size equal to current size is deduplicated.
        assert!(!session.resize(5, 1));
        assert!(backend.state.lock().unwrap().resizes.is_empty());

        // New size applies and deduplicates on repeat.
        assert!(session.resize(120, 40));
        assert!(!session.resize(120, 40));
        assert_eq!(session.size(), (120, 40));
        assert_eq!(backend.state.lock().unwrap().resizes, vec![(120, 40)]);

        // Stop is idempotent and prevents subsequent writes/resizes.
        let mut rx = session.take_event_rx().unwrap();
        session.stop();
        session.stop();
        let (_, status) = collect_events_until_exit(&mut rx);
        assert_eq!(status, PtyExitStatus::Stopped);
        assert_eq!(session.exit_status(), Some(PtyExitStatus::Stopped));
        assert!(!session.is_running());

        let writes_before = backend.state.lock().unwrap().writes.len();
        session.write(b"ignored");
        assert_eq!(backend.state.lock().unwrap().writes.len(), writes_before);
        assert!(!session.resize(100, 30));
        assert_eq!(backend.state.lock().unwrap().kills, vec![libc::SIGHUP]);
    }

    #[test]
    fn fake_backend_retries_eagain_and_eintr_and_reports_exited_and_signaled() {
        // Exited(7) after EINTR + output + EAGAIN + second poll + EOF
        let state = FakeBackendState {
            poll_queue: VecDeque::from([
                Err(io::Error::from_raw_os_error(libc::EINTR)),
                Ok(PtyPollEvent::Readable { hangup: false }),
                Ok(PtyPollEvent::Readable { hangup: false }),
            ]),
            read_queue: VecDeque::from([
                FakeReadStep::Err(io::Error::from_raw_os_error(libc::EINTR)),
                FakeReadStep::Data(b"hello ".to_vec()),
                FakeReadStep::Err(io::Error::from_raw_os_error(libc::EAGAIN)),
                FakeReadStep::Data(b"world".to_vec()),
                FakeReadStep::Eof,
            ]),
            wait_nohang_results: VecDeque::from([Ok(Some(PtyExitStatus::Exited(7)))]),
            ..Default::default()
        };
        let backend = FakePtyBackend::new(1001, state);
        let session = PtySession::from_backend(backend.clone(), 80, 24).unwrap();
        let mut rx = session.take_event_rx().unwrap();
        let (out, status) = collect_events_until_exit(&mut rx);
        assert_eq!(out, b"hello world");
        assert_eq!(status, PtyExitStatus::Exited(7));
        assert!(backend.state.lock().unwrap().master_closed);
        assert!(backend.state.lock().unwrap().wake_read_closed);

        // Signaled(15) when EIO occurs on PTY slave close
        let state_sig = FakeBackendState {
            poll_queue: VecDeque::from([Ok(PtyPollEvent::Readable { hangup: true })]),
            read_queue: VecDeque::from([FakeReadStep::Err(io::Error::from_raw_os_error(
                libc::EIO,
            ))]),
            wait_nohang_results: VecDeque::from([Ok(Some(PtyExitStatus::Signaled(libc::SIGTERM)))]),
            ..Default::default()
        };
        let backend_sig = FakePtyBackend::new(1002, state_sig);
        let session_sig = PtySession::from_backend(backend_sig, 80, 24).unwrap();
        let mut rx_sig = session_sig.take_event_rx().unwrap();
        let (_, status_sig) = collect_events_until_exit(&mut rx_sig);
        assert_eq!(status_sig, PtyExitStatus::Signaled(libc::SIGTERM));
    }

    #[test]
    fn fake_backend_distinguishes_eio_from_unexpected_io_error_and_escalates_kills() {
        // Unexpected read error (EPERM) with ECHILD on waitpid -> IoError
        let state_err = FakeBackendState {
            poll_queue: VecDeque::from([Ok(PtyPollEvent::Readable { hangup: false })]),
            read_queue: VecDeque::from([FakeReadStep::Err(io::Error::from_raw_os_error(
                libc::EPERM,
            ))]),
            wait_nohang_results: VecDeque::from([Err(io::Error::from_raw_os_error(libc::ECHILD))]),
            ..Default::default()
        };
        let backend_err = FakePtyBackend::new(1003, state_err);
        let session_err = PtySession::from_backend(backend_err, 80, 24).unwrap();
        let mut rx_err = session_err.take_event_rx().unwrap();
        let (_, status_err) = collect_events_until_exit(&mut rx_err);
        assert!(
            matches!(status_err, PtyExitStatus::IoError(_)),
            "expected IoError, got {status_err:?}"
        );

        // EIO with ECHILD -> clean Exited(0) fallback (EIO is normal PTY slave EOF on Linux)
        let state_eio = FakeBackendState {
            poll_queue: VecDeque::from([Ok(PtyPollEvent::Readable { hangup: true })]),
            read_queue: VecDeque::from([FakeReadStep::Err(io::Error::from_raw_os_error(
                libc::EIO,
            ))]),
            wait_nohang_results: VecDeque::from([Err(io::Error::from_raw_os_error(libc::ECHILD))]),
            ..Default::default()
        };
        let backend_eio = FakePtyBackend::new(1004, state_eio);
        let session_eio = PtySession::from_backend(backend_eio, 80, 24).unwrap();
        let mut rx_eio = session_eio.take_event_rx().unwrap();
        let (_, status_eio) = collect_events_until_exit(&mut rx_eio);
        assert_eq!(status_eio, PtyExitStatus::Exited(0));

        // Child refuses to exit on wait_nohang -> reader sends SIGHUP then SIGKILL and blocks
        let state_kill = FakeBackendState {
            poll_queue: VecDeque::from([Ok(PtyPollEvent::Readable { hangup: true })]),
            read_queue: VecDeque::from([FakeReadStep::Eof]),
            wait_blocking_result: Some(Ok(Some(PtyExitStatus::Signaled(libc::SIGKILL)))),
            ..Default::default()
        };
        let backend_kill = FakePtyBackend::new(1005, state_kill);
        let session_kill = PtySession::from_backend(backend_kill.clone(), 80, 24).unwrap();
        let mut rx_kill = session_kill.take_event_rx().unwrap();
        let (_, status_kill) = collect_events_until_exit(&mut rx_kill);
        assert_eq!(status_kill, PtyExitStatus::Signaled(libc::SIGKILL));
        assert_eq!(
            backend_kill.state.lock().unwrap().kills,
            vec![libc::SIGHUP, libc::SIGKILL]
        );
    }
}
