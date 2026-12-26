use std::{
    env,
    ffi::OsStr,
    io::{ErrorKind, Read, Write},
    num::NonZeroU16,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use anyhow::{Context, Result};
use portable_pty::{CommandBuilder, ExitStatus, PtySize, native_pty_system};
use ratatui::layout::Rect;

#[cfg(windows)]
pub fn use_system_conpty() -> Result<()> {
    use windows_sys::Win32::System::LibraryLoader::{
        LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories,
    };

    // portable-pty probes for conpty.dll by name before falling back to the system API.
    // SAFETY: This Win32 function takes only a documented flag.
    if unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) } == 0 {
        return Err(std::io::Error::last_os_error()).context("无法初始化系统 ConPTY");
    }
    Ok(())
}

pub struct Shell {
    exe: PathBuf,
}

impl Shell {
    pub fn find() -> Result<Self> {
        let paths = env::var_os("PATH").unwrap_or_default();
        let pwsh = env::split_paths(&paths)
            .filter(|path| path.is_absolute())
            .map(|path| path.join("pwsh.exe"))
            .find(|path| path.is_file());
        let exe = pwsh
            .or_else(|| {
                let root = env::var_os("SystemRoot")?;
                let builtin =
                    PathBuf::from(root).join("System32/WindowsPowerShell/v1.0/powershell.exe");
                builtin.is_file().then_some(builtin)
            })
            .context("找不到 PowerShell")?;
        Ok(Self { exe })
    }

    fn command(&self, directory: &Path) -> CommandBuilder {
        let mut command = CommandBuilder::new(&self.exe);
        command.env_remove("MT_DESKTOP");
        // mt does not relay OSC 52; WSL Pi would otherwise assume Windows Terminal handles copies.
        command.env_remove("WT_SESSION");
        command.args(["-NoLogo", "-NoProfile"]);
        command.cwd(directory);
        command
    }

    pub fn name(&self) -> &'static str {
        if self.exe.file_name() == Some(OsStr::new("pwsh.exe")) {
            "PowerShell"
        } else {
            "Windows PowerShell"
        }
    }
}

pub enum Scroll {
    Lines(u8),
    Page,
}

pub enum Event {
    Ready,
    Ended(Result<ExitStatus>),
}

struct Shared {
    parser: Mutex<vt100::Parser<TerminalReplies>>,
    size: Mutex<PtySize>,
    dirty: AtomicBool,
    closing: AtomicBool,
}

struct TerminalReplies {
    input: SyncSender<Vec<u8>>,
    pi_title: bool,
}

impl vt100::Callbacks for TerminalReplies {
    fn set_window_title(&mut self, screen: &mut vt100::Screen, title: &[u8]) {
        // Pi's npm version check can overwrite the title while Pi is still active.
        self.pi_title = (self.pi_title && screen.alternate_screen())
            || title.starts_with("π - ".as_bytes())
            || title.starts_with(b"pi - ");
    }

    fn unhandled_csi(
        &mut self,
        screen: &mut vt100::Screen,
        i1: Option<u8>,
        i2: Option<u8>,
        params: &[&[u16]],
        command: char,
    ) {
        let reply = match (i1, i2, params, command) {
            // ConPTY requests the cursor position before drawing the initial prompt.
            (None, None, [[6]], 'n') => {
                let (row, col) = screen.cursor_position();
                format!(
                    "\x1b[{};{}R",
                    row + 1,
                    col.saturating_add(1).min(screen.size().1.get())
                )
            }
            (None, None, [[5]], 'n') => "\x1b[0n".into(),
            _ => return,
        };
        let _ = self.input.try_send(reply.into_bytes());
    }
}

pub struct Session {
    pub name: &'static str,
    pub label: Option<String>,
    pub ready: bool,
    pub remember: bool,
    shared: Arc<Shared>,
    input: SyncSender<Vec<u8>>,
    events: Receiver<Event>,
    worker: JoinHandle<()>,
}

impl Session {
    pub fn start(path: &Path, area: Rect, remember: bool) -> Result<Self> {
        let shell = Shell::find()?;
        let name = shell.name();
        let command = shell.command(path);
        let size = pty_size(area);
        let (input, keys) = mpsc::sync_channel(128);
        let shared = Arc::new(Shared {
            parser: Mutex::new(vt100::Parser::new_with_callbacks(
                NonZeroU16::new(size.rows).unwrap(),
                NonZeroU16::new(size.cols).unwrap(),
                2_000,
                TerminalReplies {
                    input: input.clone(),
                    pi_title: false,
                },
            )),
            size: Mutex::new(size),
            dirty: AtomicBool::new(false),
            closing: AtomicBool::new(false),
        });
        let (send, events) = mpsc::channel();
        let worker_state = shared.clone();
        let worker = thread::Builder::new()
            .name("powershell".into())
            .spawn(move || {
                crate::logs::runtime(format_args!("session start {}x{}", size.cols, size.rows));
                let result = run(command, size, &worker_state, keys, &send);
                match &result {
                    Ok(status) => crate::logs::runtime(format_args!(
                        "session exit code={}",
                        status.exit_code()
                    )),
                    Err(error) => crate::logs::runtime(format_args!("session error={error:#}")),
                }
                let _ = send.send(Event::Ended(result));
            })?;
        Ok(Self {
            name,
            label: None,
            ready: false,
            remember,
            shared,
            input,
            events,
            worker,
        })
    }

    pub fn event(&self) -> Option<Event> {
        match self.events.try_recv() {
            Ok(event) => Some(event),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Event::Ended(Err(anyhow::anyhow!(
                "PowerShell 会话线程已退出"
            )))),
        }
    }

    pub fn screen<T>(&self, read: impl FnOnce(&vt100::Screen) -> T) -> T {
        read(self.shared.parser.lock().unwrap().screen())
    }

    pub fn input_screen<T>(&self, read: impl FnOnce(&vt100::Screen, bool) -> T) -> T {
        let parser = self.shared.parser.lock().unwrap();
        let screen = parser.screen();
        read(
            screen,
            parser.callbacks().pi_title && screen.alternate_screen(),
        )
    }

    pub fn scroll(&self, up: bool, step: Scroll) -> Result<()> {
        let mut parser = self.shared.parser.lock().unwrap();
        let screen = parser.screen_mut();
        if screen.alternate_screen() {
            drop(parser);
            // Full-screen programs keep their own history in the alternate screen.
            return self.send(if up { b"\x1b[5~" } else { b"\x1b[6~" }.to_vec());
        }
        let lines = match step {
            Scroll::Lines(lines) => isize::from(lines),
            Scroll::Page => screen.size().0.get().saturating_sub(1).max(1) as isize,
        };
        let offset = screen
            .scrollback()
            .saturating_add_signed(if up { lines } else { -lines });
        screen.set_scrollback(offset);
        Ok(())
    }

    pub fn send(&self, bytes: Vec<u8>) -> Result<()> {
        if !bytes.is_empty() && self.ready {
            self.input.try_send(bytes).map_err(|error| match error {
                mpsc::TrySendError::Full(_) => anyhow::anyhow!("终端输入繁忙，请重试"),
                mpsc::TrySendError::Disconnected(_) => anyhow::anyhow!("终端已关闭"),
            })?;
            self.shared
                .parser
                .lock()
                .unwrap()
                .screen_mut()
                .set_scrollback(0);
        }
        Ok(())
    }

    pub fn resize(&self, area: Rect) {
        let size = pty_size(area);
        let mut desired = self.shared.size.lock().unwrap();
        if size != *desired {
            *desired = size;
            self.worker.thread().unpark();
        }
    }

    pub fn dirty(&self) -> bool {
        self.shared.dirty.swap(false, Ordering::Relaxed)
    }

    pub fn close(&self) {
        self.shared.closing.store(true, Ordering::Relaxed);
        self.worker.thread().unpark();
    }

    pub fn closing(&self) -> bool {
        self.shared.closing.load(Ordering::Relaxed)
    }

    pub fn join(self) {
        self.close();
        drop(self.input);
        let _ = self.worker.join();
    }
}

fn pty_size(area: Rect) -> PtySize {
    PtySize {
        rows: area.height.clamp(1, i16::MAX as u16),
        cols: area.width.clamp(1, i16::MAX as u16),
        pixel_width: 0,
        pixel_height: 0,
    }
}

fn run(
    command: CommandBuilder,
    mut size: PtySize,
    shared: &Shared,
    keys: Receiver<Vec<u8>>,
    events: &mpsc::Sender<Event>,
) -> Result<ExitStatus> {
    let pty = native_pty_system()
        .openpty(size)
        .context("无法创建 ConPTY")?;
    let mut reader = pty.master.try_clone_reader()?;
    let mut writer = pty.master.take_writer()?;
    let mut child = pty
        .slave
        .spawn_command(command)
        .context("无法启动 PowerShell")?;
    drop(pty.slave);

    thread::scope(|scope| {
        let reading = scope.spawn(move || -> std::io::Result<()> {
            let mut buf = [0; 8192];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => return Ok(()),
                    Ok(count) => {
                        let mut parser = shared.parser.lock().unwrap();
                        let was_alternate = parser.screen().alternate_screen();
                        parser.process(&buf[..count]);
                        if was_alternate && !parser.screen().alternate_screen() {
                            parser.callbacks_mut().pi_title = false;
                        }
                        shared.dirty.store(true, Ordering::Relaxed);
                    }
                    Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                    Err(error) if error.kind() == ErrorKind::BrokenPipe => return Ok(()),
                    Err(error) => return Err(error),
                }
            }
        });
        let writing = scope.spawn(move || -> std::io::Result<()> {
            while !shared.closing.load(Ordering::Relaxed) {
                match keys.recv_timeout(Duration::from_millis(50)) {
                    Ok(bytes) => {
                        writer.write_all(&bytes)?;
                        writer.flush()?;
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
            Ok(())
        });

        crate::logs::runtime(format_args!("session ready"));
        let _ = events.send(Event::Ready);
        let result = (|| -> Result<ExitStatus> {
            loop {
                if let Some(status) = child.try_wait()? {
                    return Ok(status);
                }
                if shared.closing.load(Ordering::Relaxed) {
                    child.kill()?;
                    return Ok(child.wait()?);
                }
                if reading.is_finished() || writing.is_finished() {
                    // A closed pipe can slightly precede a normal exit notification.
                    thread::sleep(Duration::from_millis(25));
                    if let Some(status) = child.try_wait()? {
                        return Ok(status);
                    }
                    anyhow::bail!("PowerShell 输入输出管道已关闭");
                }
                let wanted = *shared.size.lock().unwrap();
                if wanted != size {
                    shared.parser.lock().unwrap().set_size(
                        NonZeroU16::new(wanted.rows).unwrap(),
                        NonZeroU16::new(wanted.cols).unwrap(),
                    );
                    pty.master.resize(wanted).context("无法调整终端尺寸")?;
                    shared.dirty.store(true, Ordering::Relaxed);
                    crate::logs::runtime(format_args!(
                        "session resize {}x{}",
                        wanted.cols, wanted.rows
                    ));
                    size = wanted;
                }
                thread::park_timeout(Duration::from_millis(25));
            }
        })();

        shared.closing.store(true, Ordering::Relaxed);
        if result.is_err() {
            let _ = child.kill();
        }
        // Closing ConPTY can emit a final frame. The reader stays alive until EOF.
        drop(pty.master);
        let _ = child.wait();
        let _ = reading.join();
        let _ = writing.join();
        result
    })
}
