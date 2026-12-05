#![cfg(windows)]

use std::{
    fs,
    io::{Read, Write},
    path::Path,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};

struct Tui {
    child: Box<dyn Child + Send + Sync>,
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    screen: Arc<Mutex<vt100::Parser>>,
    output: Arc<Mutex<Vec<u8>>>,
}

impl Tui {
    fn start(root: &Path, initial: Option<&str>) -> Self {
        let size = Self::size(120, 30);
        let pair = native_pty_system().openpty(size).unwrap();
        let mut command = CommandBuilder::new(env!("CARGO_BIN_EXE_manage-terminal"));
        command.cwd(root);
        command.env("LOCALAPPDATA", root);
        // Exercise the built-in PowerShell consistently across test machines.
        command.env_remove("PATH");
        if let Some(initial) = initial {
            command.arg(initial);
        }
        let mut reader = pair.master.try_clone_reader().unwrap();
        let mut writer = pair.master.take_writer().unwrap();
        let child = pair.slave.spawn_command(command).unwrap();
        let screen = Arc::new(Mutex::new(vt100::Parser::new(size.rows, size.cols, 0)));
        let view = screen.clone();
        let output = Arc::new(Mutex::new(Vec::new()));
        let captured = output.clone();
        thread::spawn(move || {
            let mut buffer = [0; 8192];
            while let Ok(count @ 1..) = reader.read(&mut buffer) {
                let mut output = captured.lock().unwrap();
                output.extend_from_slice(&buffer[..count]);
                let discard = output.len().saturating_sub(4096);
                output.drain(..discard);
                view.lock().unwrap().process(&buffer[..count]);
            }
        });
        let deadline = Instant::now() + Duration::from_secs(3);
        while !output
            .lock()
            .unwrap()
            .windows(4)
            .any(|bytes| bytes == b"\x1b[6n")
        {
            assert!(
                Instant::now() < deadline,
                "ConPTY did not request a cursor position"
            );
            thread::sleep(Duration::from_millis(10));
        }
        writer.write_all(b"\x1b[1;1R").unwrap();
        Self {
            child,
            master: pair.master,
            writer,
            screen,
            output,
        }
    }

    fn size(cols: u16, rows: u16) -> PtySize {
        PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        }
    }

    fn resize(&self, cols: u16, rows: u16) {
        self.screen
            .lock()
            .unwrap()
            .screen_mut()
            .set_size(rows, cols);
        self.master.resize(Self::size(cols, rows)).unwrap();
    }

    fn send(&mut self, text: &str) {
        self.writer.write_all(text.as_bytes()).unwrap();
        self.writer.flush().unwrap();
    }

    fn expect(&self, expected: &str) {
        let deadline = Instant::now() + Duration::from_secs(12);
        loop {
            let contents = self.screen.lock().unwrap().screen().contents();
            if contents.contains(expected) {
                return;
            }
            if Instant::now() >= deadline {
                let output = String::from_utf8_lossy(&self.output.lock().unwrap()).into_owned();
                panic!("missing {expected:?}\n{contents}\noutput: {output:?}");
            }
            thread::sleep(Duration::from_millis(30));
        }
    }

    fn exited(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(12);
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                assert!(status.success(), "{status}");
                return;
            }
            assert!(Instant::now() < deadline, "manager did not exit");
            thread::sleep(Duration::from_millis(30));
        }
    }
}

impl Drop for Tui {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

#[test]
fn switches_live_shells_and_removes_only_saved_history() {
    let root = tempfile::tempdir().unwrap();
    for name in ["目录 甲", "目录 乙"] {
        fs::create_dir(root.path().join(name)).unwrap();
    }
    let history = root.path().join("manage-terminal/history.json");
    let mut tui = Tui::start(root.path(), Some("目录 甲"));
    tui.expect("PS ");
    tui.send("if ((Get-Location).Path.EndsWith('目录 甲')) { 'cwd-' + 'ok' }; $memo = 'still-' + 'alive'\r");
    tui.expect("cwd-ok");
    tui.send("Get-Locatio\t");
    tui.expect("> Get-Location");
    tui.send("\rStart-Sleep -Milliseconds 750; 'background-' + 'done'\r");

    tui.send("\x1b[17~"); // F6
    tui.expect("Del 删除");
    tui.send("a");
    tui.expect("添加目录");
    tui.send(".\\目录 乙\r");
    tui.expect("目录 乙>");
    tui.send("if ((Get-Location).Path.EndsWith('目录 乙')) { 'second-' + 'cwd' }\r");
    tui.expect("second-cwd");

    tui.send("\x1b[17~");
    tui.expect("Del 删除");
    tui.send("\x1b[B\r");
    tui.expect("background-done");
    tui.send("$memo\r");
    tui.expect("still-alive");

    tui.send("\x1b[17~a");
    tui.expect("添加目录");
    tui.send(".\\目录 甲\\.\r");
    tui.expect("still-alive");
    let saved: Vec<String> = serde_json::from_slice(&fs::read(&history).unwrap()).unwrap();
    assert_eq!(saved.len(), 2);

    tui.send("'scrollback-' + 'start'; 1..100 | ForEach-Object { $_ }; 'output-' + 'done'\r");
    tui.expect("output-done");
    tui.send("\x1b[5;2~\x1b[5;2~\x1b[5;2~\x1b[5;2~");
    tui.expect("scrollback-start");

    tui.resize(60, 20);
    tui.expect("F6 目录");
    tui.send("'resize-' + 'ok'\r");
    tui.expect("resize-ok");
    tui.send("Start-Sleep -Seconds 60\r");
    tui.expect("Start-Sleep -Seconds 60");
    thread::sleep(Duration::from_millis(500));
    tui.send("\x03"); // Ctrl+C must reach PowerShell.
    thread::sleep(Duration::from_millis(300));
    tui.send("'cancel-' + 'ok'\r");
    tui.expect("cancel-ok");

    tui.send("\x1b[17~");
    tui.expect("Del 删除");
    tui.send("\x1b[3~"); // Delete
    tui.expect("仅本次");
    let saved: Vec<String> = serde_json::from_slice(&fs::read(&history).unwrap()).unwrap();
    assert_eq!(saved.len(), 1);
    assert!(saved[0].ends_with("目录 乙"));
    tui.send("\r");
    tui.expect("F6 目录");
    tui.send("$memo + '-again'\r");
    tui.expect("still-alive-again");
    tui.send("exit\r");
    tui.expect("PowerShell 已退出");

    tui.send("q");
    tui.expect("关闭所有");
    tui.send("\r");
    tui.exited();
    drop(tui);

    let mut restarted = Tui::start(root.path(), None);
    restarted.expect("目录 乙");
    assert!(
        !restarted
            .screen
            .lock()
            .unwrap()
            .screen()
            .contents()
            .contains("目录 甲")
    );
    restarted.send("q");
    restarted.exited();
}

#[test]
fn handles_stale_paths_and_preserves_invalid_history() {
    let root = tempfile::tempdir().unwrap();
    let store = root.path().join("manage-terminal");
    fs::create_dir(&store).unwrap();
    let history = store.join("history.json");
    let missing = root.path().join("已移除目录");
    fs::write(&history, serde_json::to_vec(&[&missing]).unwrap()).unwrap();
    let mut tui = Tui::start(root.path(), None);
    tui.expect("已移除目录");
    tui.send("\r");
    tui.expect("无法访问目录");
    tui.send("\x1b[3~");
    tui.expect("已删除目录历史");
    assert_eq!(fs::read_to_string(&history).unwrap().trim(), "[]");
    tui.send("q");
    tui.exited();
    drop(tui);

    let invalid = "{ broken json";
    fs::write(&history, invalid).unwrap();
    let mut tui = Tui::start(root.path(), None);
    tui.expect("历史格式无效");
    tui.send("a");
    tui.expect("添加目录");
    tui.send(".\r");
    tui.expect("无法保存历史");
    tui.send("'shell-' + 'works'\r");
    tui.expect("shell-works");
    assert_eq!(fs::read_to_string(&history).unwrap(), invalid);
    tui.send("exit\r");
    tui.expect("PowerShell 已退出");
    tui.send("q");
    tui.exited();
}
