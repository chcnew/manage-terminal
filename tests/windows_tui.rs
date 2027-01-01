#![cfg(windows)]

use std::{
    fs,
    io::{Read, Write},
    num::NonZeroU16,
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
        let mut command =
            CommandBuilder::new(env!(concat!("CARGO_BIN_EXE_", env!("CARGO_PKG_NAME"))));
        command.cwd(root);
        command.env("LOCALAPPDATA", root);
        command.env("WT_SESSION", "test-host-session");
        command.env_remove("NO_COLOR");
        // Exercise the built-in PowerShell consistently across test machines.
        command.env_remove("PATH");
        if let Some(initial) = initial {
            command.arg(initial);
        }
        let mut reader = pair.master.try_clone_reader().unwrap();
        let mut writer = pair.master.take_writer().unwrap();
        let child = pair.slave.spawn_command(command).unwrap();
        let screen = Arc::new(Mutex::new(vt100::Parser::new(
            NonZeroU16::new(size.rows).unwrap(),
            NonZeroU16::new(size.cols).unwrap(),
            0,
        )));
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
        self.screen.lock().unwrap().set_size(
            NonZeroU16::new(rows).unwrap(),
            NonZeroU16::new(cols).unwrap(),
        );
        self.master.resize(Self::size(cols, rows)).unwrap();
    }

    fn send(&mut self, text: &str) {
        self.writer.write_all(text.as_bytes()).unwrap();
        self.writer.flush().unwrap();
    }

    fn click(&mut self, column: u16, row: u16) {
        self.send(&format!("\x1b[<0;{column};{row}M\x1b[<0;{column};{row}m"));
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
#[ignore = "requires WSL and python3"]
fn wsl_pi_modified_keys() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("keys.py"),
        r#"
import os, tty, termios
old = termios.tcgetattr(0)
try:
    tty.setraw(0)
    print('\033[?1049h\033]0;π - test\007keys-ready', flush=True)
    data = b''
    while not data.endswith(b'!'):
        data += os.read(0, 128)
    print('received:', repr(data), flush=True)
    os.read(0, 1)
finally:
    termios.tcsetattr(0, termios.TCSANOW, old)
    print('\033[?1049l', flush=True)
"#,
    )
    .unwrap();
    let mut tui = Tui::start(root.path(), Some("."));
    tui.expect("PS ");
    tui.send("& \"$env:SystemRoot\\System32\\wsl.exe\" -e python3 keys.py\r");
    tui.expect("keys-ready");
    // Win32 input records: Ctrl+Shift+Z, Shift+Enter, then legacy Ctrl+Z and Enter.
    tui.send("\x1b[90;44;26;1;24;1_\x1b[90;44;26;0;24;1_");
    tui.send("\x1b[13;28;13;1;16;1_\x1b[13;28;13;0;16;1_\x1a\r!");
    tui.expect(r"received: b'\x1b[122;6u\x1b[13;2u\x1a\r!'");
    tui.send("q");
}

#[test]
fn nested_shell_does_not_advertise_windows_terminal() {
    let root = tempfile::tempdir().unwrap();
    let mut tui = Tui::start(root.path(), Some("."));
    tui.expect("PS ");
    tui.send("'wt-present=' + (Test-Path Env:WT_SESSION)\r");
    tui.expect("wt-present=False");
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

    tui.click(5, 7); // Select the second directory while PowerShell has focus.
    tui.expect("Del 删除");
    tui.send("\r");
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

    tui.click(58, 20); // Exit button while another session is still running.
    tui.expect("关闭程序会结束 1 个 PowerShell 会话");
    tui.expect("> 取消");
    tui.click(25, 10); // Cancel and leave the background session running.
    tui.expect("PowerShell 已退出");
    tui.click(58, 20);
    tui.expect("关闭程序会结束 1 个 PowerShell 会话");
    tui.click(25, 9); // Close at the resized viewport's dialog position.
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

#[test]
fn clicks_the_visible_row_in_a_scrolled_history() {
    let root = tempfile::tempdir().unwrap();
    let store = root.path().join("manage-terminal");
    fs::create_dir(&store).unwrap();
    let history = store.join("history.json");
    let mut paths: Vec<_> = (0..35)
        .map(|number| root.path().join(format!("目录 {number:02}")))
        .collect();
    fs::write(&history, serde_json::to_vec(&paths).unwrap()).unwrap();

    let mut tui = Tui::start(root.path(), None);
    tui.expect("目录 00");
    tui.send("\x1b[F"); // End scrolls to the last 22 display lines.
    tui.expect("目录 34");
    tui.expect("by ccplayer");
    tui.send("\x1b[<2;5;7M\x1b[<2;5;7m");
    tui.expect("无法访问目录");
    tui.expect(&paths[14].to_string_lossy());
    tui.click(5, 7);

    tui.send("\x1b[3~");
    tui.expect("已删除目录历史");

    paths.remove(14);
    let saved: Vec<std::path::PathBuf> =
        serde_json::from_slice(&fs::read(&history).unwrap()).unwrap();
    assert_eq!(saved, paths);
    tui.send("q");
    tui.exited();
}

#[test]
fn theme_menu_remembers_selection_and_handles_removed_schemes() {
    let root = tempfile::tempdir().unwrap();
    let terminal = root
        .path()
        .join("Packages/Microsoft.WindowsTerminal_8wekyb3d8bbwe/LocalState");
    fs::create_dir_all(&terminal).unwrap();
    let config = terminal.join("settings.json");
    let source = r##"{/* custom */ "schemes":[{"name":"Test Blue","background":"#123456"},{"name":"Campbell"},],}"##;
    fs::write(&config, source).unwrap();
    let settings = root.path().join("manage-terminal/settings.json");
    let mut tui = Tui::start(root.path(), None);
    tui.expect("F9 主题");
    tui.send("\x1b[20~");
    tui.expect("● 跟随 PowerShell");
    tui.expect("Test Blue");
    let background = |tui: &Tui| {
        tui.screen
            .lock()
            .unwrap()
            .screen()
            .cell(0, 0)
            .unwrap()
            .bgcolor()
    };
    let original = background(&tui);
    let wait_color = |tui: &Tui, expected| {
        let start = Instant::now();
        while background(tui) != expected && start.elapsed() < Duration::from_secs(3) {
            thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(background(tui), expected);
    };
    let blue = vt100::Color::Rgb(0x12, 0x34, 0x56);
    tui.send("\x1b[B");
    wait_color(&tui, blue);
    assert!(!settings.exists());
    tui.send("\r");
    tui.expect("主题已保存");
    wait_color(&tui, blue);
    let saved = fs::read_to_string(&settings).unwrap();
    assert!(saved.contains("Test Blue"));
    tui.send("\x1b[20~");
    tui.expect("● Test Blue");
    tui.send("\x1b[A");
    wait_color(&tui, original);
    tui.send("\x1b");
    wait_color(&tui, blue);
    tui.expect("最近目录");
    assert_eq!(fs::read_to_string(&settings).unwrap(), saved);
    assert_eq!(fs::read_to_string(&config).unwrap(), source);
    fs::write(&config, "{}").unwrap();
    tui.send("\x1b[20~");
    tui.expect("● 跟随 PowerShell");
    tui.send("\x1b");
    thread::sleep(Duration::from_millis(100));
    tui.send("q");
    tui.exited();
}

#[test]
fn selected_directory_uses_one_color_across_path_and_status() {
    for theme in ["One Half Light", "One Half Dark"] {
        let root = tempfile::tempdir().unwrap();
        let store = root.path().join("manage-terminal");
        fs::create_dir(&store).unwrap();
        fs::write(
            store.join("settings.json"),
            format!(r#"{{"theme":"{theme}"}}"#),
        )
        .unwrap();
        let mut tui = Tui::start(root.path(), Some("."));
        tui.expect("PS ");
        tui.send("\x1b[17~");
        tui.expect("Del 删除");
        let view = tui.screen.lock().unwrap();
        let screen = view.screen();
        assert_eq!(
            screen.contents_between(2, 1, 2, 35).trim(),
            "[>_]  by ccplayer"
        );
        assert!(screen.contents_between(4, 1, 4, 35).trim().is_empty());
        let selected = screen.cell(5, 1).unwrap();
        assert_ne!(selected.bgcolor(), screen.cell(6, 1).unwrap().bgcolor());
        for col in 1..35 {
            let cell = screen.cell(5, col).unwrap();
            if !cell.is_wide_continuation() {
                assert!(!cell.inverse(), "{theme} column {col}");
                assert_eq!(cell.bgcolor(), selected.bgcolor(), "{theme} column {col}");
                assert_eq!(cell.fgcolor(), selected.fgcolor(), "{theme} column {col}");
            }
        }
    }
}

#[test]
fn manual_directory_order_survives_open_and_restart() {
    let root = tempfile::tempdir().unwrap();
    let store = root.path().join("manage-terminal");
    fs::create_dir(&store).unwrap();
    fs::create_dir(root.path().join("Alpha")).unwrap();
    fs::create_dir(root.path().join("Beta")).unwrap();
    let paths = [root.path().join("Alpha"), root.path().join("Beta")];
    fs::write(
        store.join("history.json"),
        serde_json::to_vec(&paths).unwrap(),
    )
    .unwrap();
    let mut tui = Tui::start(root.path(), None);
    tui.expect(">   ↕");
    tui.send("\x1b[1;2B"); // Move Alpha after Beta with the keyboard.
    tui.send("\x1b[<0;6;7M\x1b[<32;6;6M\x1b[<0;6;6m");
    tui.expect("已保存目录顺序");
    tui.send("\x1b[<0;6;6M\x1b[<32;6;7M");
    tui.expect("拖到同级目录");
    tui.send("\x1b[<0;6;7m");
    tui.expect("已保存目录顺序");
    tui.send("\r");
    tui.expect("Alpha>");
    tui.send("exit\r");
    tui.expect("PowerShell 已退出");
    tui.send("q");
    tui.exited();
    let mut restarted = Tui::start(root.path(), None);
    restarted.expect(">   ↕");
    restarted.send("\r");
    restarted.expect("Beta>");
    restarted.send("exit\r");
    restarted.expect("PowerShell 已退出");
    restarted.send("q");
    restarted.exited();
}

#[test]
fn opens_and_remembers_a_nested_terminal_under_its_project() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    let child = project.join("packages").join("api");
    fs::create_dir_all(&child).unwrap();
    fs::create_dir(project.join("other")).unwrap();
    let mut tui = Tui::start(root.path(), Some("project"));
    tui.expect("project>");
    tui.send("exit\r");
    tui.expect("PowerShell 已退出");
    tui.send("sPACK\x1b[C");
    tui.expect("在子目录新建终端");
    tui.expect("api");
    tui.send("\r");
    tui.expect("api>");
    tui.send("exit\r");
    tui.expect("PowerShell 已退出");
    tui.expect(r"packages\api");
    tui.send("q");
    tui.exited();

    let mut restarted = Tui::start(root.path(), None);
    restarted.expect("> + ↕");
    restarted.send("\x1b[C\x1b[C");
    restarted.expect(r"packages\api");
    restarted.send("\x1b[3~");
    restarted.expect("已删除目录历史");
    assert!(child.is_dir());
    restarted.send("q");
    restarted.exited();
}

#[test]
fn searches_history_by_path_and_opens_the_selected_match() {
    let root = tempfile::tempdir().unwrap();
    let store = root.path().join("manage-terminal");
    fs::create_dir(&store).unwrap();
    let archived = root.path().join("旧目录");
    let first = root.path().join("项目 Alpha");
    let second = root.path().join("项目 Alfa");
    fs::create_dir(&first).unwrap();
    fs::create_dir(&second).unwrap();
    fs::write(
        store.join("history.json"),
        serde_json::to_vec(&[&archived, &first, &second]).unwrap(),
    )
    .unwrap();

    let mut tui = Tui::start(root.path(), None);
    tui.expect("最近目录");
    tui.send("/missing-match\r");
    tui.expect("没有匹配的目录");
    tui.send("\x1b");
    tui.expect(">   ");
    tui.expect("最近目录");

    tui.send("/旧目录\r");
    tui.expect("无法访问目录");
    tui.expect("搜索目录");
    tui.send("\x1b");
    tui.expect("最近目录");

    tui.send("//项目 AL");
    tui.expect("搜索目录");
    tui.expect("项目 Alpha");
    tui.expect("项目 Alfa");
    tui.send("\x1b[B\r");
    tui.expect("项目 Alfa>");
    tui.send("'slash-' + (6/2)\r");
    tui.expect("slash-3");
    tui.send("exit\r");
    tui.expect("PowerShell 已退出");
    tui.send("q");
    tui.exited();
}

#[test]
fn title_button_can_cancel_minimize_and_close_the_current_shell() {
    let root = tempfile::tempdir().unwrap();
    let mut tui = Tui::start(root.path(), Some("."));
    tui.expect("PS ");
    tui.expect("Windows PowerShell [X]");
    tui.expect("Ctrl+F8 菜单");
    tui.send(
        "1..2 | % { $key = $Host.UI.RawUI.ReadKey('NoEcho,IncludeKeyDown'); \"key-$($key.VirtualKeyCode)-$_\" }\r",
    );
    tui.expect("VirtualKeyCode");
    tui.send("\x1b");
    thread::sleep(Duration::from_millis(60));
    tui.send("\x1b");
    tui.expect("key-27-1");
    tui.expect("key-27-2");
    tui.send("$memo = 'original-' + 'session'; $memo\r");
    tui.expect("original-session");

    tui.click(59, 1);
    tui.expect("确定关闭当前会话？");
    tui.expect("> 关闭");
    tui.expect("  取消");
    tui.click(43, 15); // 取消
    tui.send("$memo + '-kept'\r");
    tui.expect("original-session-kept");

    tui.send("'input-' + 'preserved'");
    tui.expect("'input-' + 'preserved'");
    tui.send("\x1b[19;5~"); // Ctrl+F8
    tui.expect("> 最小化");
    tui.send("\x1b"); // Cancel the menu and submit the original command line.
    tui.send("\r");
    tui.expect("input-preserved");

    tui.send("Start-Sleep -Milliseconds 700; 'background-' + 'finished'\r");
    tui.send("\x1b[19;5~");
    tui.expect("> 最小化");
    tui.send("\r");
    tui.expect("会话已最小化");
    tui.expect("选择目录后按 Enter 打开");
    tui.send("q");
    tui.expect("关闭程序会结束 1 个 PowerShell 会话");
    tui.expect("> 取消");
    tui.send("\r"); // The default cancels quit, including for a minimized session.
    tui.expect("会话已最小化");
    tui.send("\r");
    tui.expect("background-finished");
    tui.send("$memo + '-restored'\r");
    tui.expect("original-session-restored");

    tui.click(59, 1);
    tui.expect("> 关闭");
    tui.send("\r");
    tui.expect("选择目录后按 Enter 打开");
    tui.expect("Del 删除");
    let deadline = Instant::now() + Duration::from_secs(12);
    while tui
        .screen
        .lock()
        .unwrap()
        .screen()
        .contents()
        .contains("关闭中")
    {
        assert!(Instant::now() < deadline, "PowerShell did not close");
        thread::sleep(Duration::from_millis(30));
    }
    tui.send("\r");
    tui.expect("PS ");
    tui.send("if ($null -eq $memo) { 'fresh-' + 'session' }\r");
    tui.expect("fresh-session");
    tui.send("exit\r");
    tui.expect("PowerShell 已退出");
    tui.send("q");
    tui.exited();
}

#[test]
fn sidebar_drag_resizes_live_shell_and_preserves_toggle() {
    fn check_divider(tui: &Tui, x: u16) {
        let view = tui.screen.lock().unwrap();
        let screen = view.screen();
        for (row, joint) in [(0, "┬"), (27, "┴")] {
            assert_eq!(screen.cell(row, x - 1).unwrap().contents(), "─");
            assert_eq!(screen.cell(row, x).unwrap().contents(), joint);
            let bridge = screen.cell(row, x + 1).unwrap();
            assert_eq!(bridge.contents(), "─");
            assert_eq!(bridge.fgcolor(), screen.cell(row, x + 2).unwrap().fgcolor());
        }
        for row in 1..27 {
            assert_eq!(screen.cell(row, x).unwrap().contents(), "│");
            assert!(
                screen
                    .cell(row, x + 1)
                    .unwrap()
                    .contents()
                    .trim()
                    .is_empty()
            );
        }
    }
    let root = tempfile::tempdir().unwrap();
    let mut tui = Tui::start(root.path(), Some("."));
    tui.expect("PS ");
    check_divider(&tui, 35);
    let divider_color = |tui: &Tui| {
        tui.screen
            .lock()
            .unwrap()
            .screen()
            .cell(5, 35)
            .unwrap()
            .fgcolor()
    };
    let idle = divider_color(&tui);
    tui.send("\x1b[<35;36;6M");
    let deadline = Instant::now() + Duration::from_secs(2);
    while divider_color(&tui) == idle {
        assert!(
            Instant::now() < deadline,
            "divider did not highlight on hover"
        );
        thread::sleep(Duration::from_millis(15));
    }
    check_divider(&tui, 35);
    // Grab the second gutter column and move ten columns to the right.
    tui.send("\x1b[<0;37;6M\x1b[<32;47;6M\x1b[<0;47;6m");
    tui.send("'width=' + $Host.UI.RawUI.WindowSize.Width\r");
    tui.expect("width=72");
    check_divider(&tui, 45);
    tui.click(42, 1);
    tui.expect("展开目录");
    tui.click(5, 1);
    tui.expect("最近目录");
    tui.send("'restored=' + $Host.UI.RawUI.WindowSize.Width\r");
    tui.expect("restored=72");
    check_divider(&tui, 45);
}

#[test]
fn shell_drag_highlights_output_and_click_clears_the_selection() {
    let root = tempfile::tempdir().unwrap();
    let mut tui = Tui::start(root.path(), Some("."));
    tui.expect("PS ");
    tui.send("Clear-Host; 'copy-' + 'target'\r");
    tui.expect("copy-target");

    // The 120-column viewport starts the shell body in column 38 (one-based).
    let column = 37;
    let row = tui
        .screen
        .lock()
        .unwrap()
        .screen()
        .rows(column, 82)
        .position(|line| line.starts_with("copy-target"))
        .unwrap() as u16;
    let mouse_row = row + 1;
    tui.send(&format!(
        "\x1b[<0;38;{mouse_row}M\x1b[<32;48;{mouse_row}M\x1b[<0;48;{mouse_row}m"
    ));
    let screen = tui.screen.clone();
    let expect_selection = |selected| {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let selection_matches = {
                let screen = screen.lock().unwrap();
                (column..column + 11)
                    .all(|x| screen.screen().cell(row, x).unwrap().inverse() == selected)
            };
            if selection_matches {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "selection did not become {selected}"
            );
            thread::sleep(Duration::from_millis(25));
        }
    };
    expect_selection(true);
    tui.click(38, mouse_row);
    expect_selection(false);

    tui.send("exit\r");
    tui.expect("PowerShell 已退出");
    tui.send("q");
    tui.exited();
}

#[test]
fn rapid_viewport_changes_keep_the_shell_and_exit_dialog_usable() {
    let root = tempfile::tempdir().unwrap();
    let mut tui = Tui::start(root.path(), Some("."));
    tui.expect("PS ");
    tui.send("$memo = 'kept-' + 'after-resize'; Start-Sleep -Milliseconds 700; 1..80\r");

    for (width, height) in [
        (95, 28),
        (75, 24),
        (81, 14),
        (49, 12),
        (160, 35),
        (72, 18),
        (100, 25),
    ] {
        tui.resize(width, height);
        thread::sleep(Duration::from_millis(12));
    }
    tui.expect("最近目录");
    // At 100×25, the sidebar spans 30 columns and the footer two rows.
    tui.send("$w = $Host.UI.RawUI.WindowSize; \"$($w.Width)x$($w.Height) $memo\"\r");
    tui.expect("68x21 kept-after-resize");

    tui.send("\x1b[18;5~"); // Ctrl+F7 lets the host handle mouse-wheel zoom.
    tui.expect("Ctrl+滚轮调整字号");
    assert!(!tui.screen.lock().unwrap().screen().alternate_screen());
    tui.resize(92, 24);
    tui.send("\x1b[18;5~");
    tui.expect("已恢复鼠标操作");
    assert!(tui.screen.lock().unwrap().screen().alternate_screen());
    tui.send("$w = $Host.UI.RawUI.WindowSize; \"$($w.Width)x$($w.Height) $memo\"\r");
    tui.expect("63x20 kept-after-resize");

    tui.click(89, 24);
    tui.expect("> 取消");
    tui.resize(66, 16);
    tui.expect("关闭程序");
    tui.click(17, 7); // Close at the dialog position after resizing.
    tui.exited();
}

#[test]
fn hovering_reveals_a_long_path_and_scrolls_it_in_a_narrow_window() {
    let root = tempfile::tempdir().unwrap();
    let store = root.path().join("manage-terminal");
    fs::create_dir(&store).unwrap();
    let long = format!("D:\\完整开头\\{}\\END-SENTINEL", "nested-part\\".repeat(22));
    fs::write(
        store.join("history.json"),
        serde_json::to_vec(&[r"D:\SHORT-ENTRY", &long]).unwrap(),
    )
    .unwrap();
    let mut tui = Tui::start(root.path(), None);
    tui.expect("END-SENTINEL");
    tui.send("\x1b[<35;5;7M"); // Hover the unselected second row.
    tui.expect("完整路径");
    tui.expect("D:\\完整开头");

    tui.resize(40, 10);
    tui.expect("点击/↑↓");
    tui.send("\x1b[<35;5;3M");
    tui.expect("滚轮翻看");
    tui.expect("D:\\完整开头");
    tui.send("\x1b[<65;5;3M");
    tui.expect("END-SENTINEL");

    tui.send("\x1b[<35;5;9M"); // Moving onto the footer dismisses the tooltip.
    tui.expect("SHORT-ENTRY");
    tui.send("q");
    tui.exited();
}

#[test]
fn double_click_opens_history_and_the_sidebar_toggle_keeps_live_sessions() {
    let root = tempfile::tempdir().unwrap();
    let store = root.path().join("manage-terminal");
    fs::create_dir(&store).unwrap();
    for directory in ["目录 甲", "目录 乙"] {
        fs::create_dir(root.path().join(directory)).unwrap();
    }
    let second = root.path().join("目录 乙");
    fs::write(
        store.join("history.json"),
        serde_json::to_vec(&[second]).unwrap(),
    )
    .unwrap();

    let mut tui = Tui::start(root.path(), Some("目录 甲"));
    tui.expect("目录 甲>");
    tui.send("$memo = 'kept-' + 'session'\r");
    tui.click(5, 7);
    tui.expect("Del 删除");
    tui.expect("目录 甲>"); // A single click leaves the current PowerShell visible.
    tui.click(5, 6);
    tui.click(5, 7);
    tui.click(5, 7);
    tui.expect("目录 乙>");

    tui.click(5, 7);
    tui.click(5, 7);
    tui.expect("目录 甲>");
    tui.send("\x1b[17;5~"); // Ctrl+F6
    tui.expect("Ctrl+F6 显示目录");
    tui.send("for ($i = 0; $i -lt 100 -and $Host.UI.RawUI.WindowSize.Width -ne 118; $i++) { Start-Sleep -Milliseconds 20 }; \"$($Host.UI.RawUI.WindowSize.Width)-$memo\"\r");
    tui.expect("118-kept-session");

    tui.click(106, 30);
    tui.expect("Ctrl+F6 隐藏目录");
    tui.expect("最近目录");
    tui.send("for ($i = 0; $i -lt 100 -and $Host.UI.RawUI.WindowSize.Width -ne 82; $i++) { Start-Sleep -Milliseconds 20 }; \"$($Host.UI.RawUI.WindowSize.Width)-$memo\"\r");
    tui.expect("82-kept-session");
    tui.click(32, 1);
    tui.expect("展开目录");
    tui.expect("展开目录 Windows PowerShell [X]");
    tui.click(5, 1);
    tui.expect("最近目录");

    tui.resize(60, 20);
    tui.expect("显示目录");
    tui.click(48, 20);
    tui.expect("最近目录");
    tui.send("\x1b[17;5~"); // The shortcut also works with the sidebar focused.
    tui.expect("显示目录");
    tui.send("\x1b[17~"); // F6 can also return to the hidden history.
    tui.expect("最近目录");
    tui.send("q");
    tui.expect("关闭程序会结束 2 个 PowerShell 会话");
    tui.send("\x1b[A\r");
    tui.exited();
}

#[test]
fn new_terminal_in_collapsed_directory_is_revealed_and_selected() {
    let root = tempfile::tempdir().unwrap();
    let store = root.path().join("manage-terminal");
    fs::create_dir(&store).unwrap();
    fs::write(
        store.join("history.json"),
        serde_json::to_vec(&[root.path()]).unwrap(),
    )
    .unwrap();
    let mut tui = Tui::start(root.path(), None);
    tui.expect("Del 删除");
    tui.send("n");
    tui.expect(">       * 💻 终端 1");
}

#[test]
fn expanded_tree_switches_and_renames_terminals_in_one_directory() {
    let root = tempfile::tempdir().unwrap();
    let mut tui = Tui::start(root.path(), Some("."));
    tui.expect("PS ");
    tui.send("$memo = 'first-' + 'terminal'; $memo\r");
    tui.expect("first-terminal");

    // n on the directory row opens a second terminal and auto-expands the tree.
    tui.send("\x1b[17~"); // F6
    tui.expect("Del 删除");
    tui.send("n");
    tui.expect("运行中×2");
    tui.expect("Windows PowerShell 2/2");
    tui.expect(">       * 💻 终端 2");
    tui.send("$memo = 'second-' + 'terminal'; $memo\r");
    tui.expect("second-terminal");
    tui.expect("📂");
    {
        let view = tui.screen.lock().unwrap();
        let screen = view.screen();
        assert_eq!(screen.cell(7, 9).unwrap().contents(), "*");
        for row in [6, 7] {
            assert_eq!(screen.cell(row, 11).unwrap().contents(), "💻");
            assert_eq!(screen.cell(row, 14).unwrap().contents(), "终");
        }
    }
    let row_background = |row| {
        tui.screen
            .lock()
            .unwrap()
            .screen()
            .cell(row, 7)
            .unwrap()
            .bgcolor()
    };
    let highlight = row_background(7);
    assert_ne!(highlight, row_background(6));

    // Clicking the first terminal's row switches back to it.
    tui.click(10, 7);
    tui.expect("Windows PowerShell 1/2");
    assert_eq!(
        tui.screen
            .lock()
            .unwrap()
            .screen()
            .cell(6, 7)
            .unwrap()
            .bgcolor(),
        highlight
    );
    tui.send("$memo + '-again'\r");
    tui.expect("first-terminal-again");

    // r on the selected terminal row renames it; the name shows in tree and title.
    tui.send("\x1b[17~");
    tui.expect("Del 删除");
    tui.send("r");
    tui.expect("命名终端");
    tui.send("\x7f\x7f\x7f\x7f"); // Clear the prefilled 终端 1.
    tui.send("build\r");
    tui.expect("build 1/2");

    // The +/- control is distinct from the > selection marker.
    tui.click(4, 6);
    tui.expect("> + ");
    tui.expect("📁");
    tui.click(4, 6);
    tui.expect("> - ");
    tui.click(4, 6);
    tui.expect("> + ");
    tui.send(" ");
    tui.expect("> - ");

    // The second terminal row activates the second session.
    tui.click(10, 8);
    tui.expect("Windows PowerShell 2/2");
    tui.send("$memo + '-again'\r");
    tui.expect("second-terminal-again");

    // x on the terminal row closes just that terminal; the sibling stays current.
    tui.send("\x1b[17~");
    tui.expect("Del 删除");
    tui.send("x");
    tui.expect("确定关闭当前会话？");
    tui.send("\x1b[A\x1b[A"); // Minimize -> Cancel -> Close
    tui.expect("> 关闭");
    tui.send("\r");
    tui.expect("PowerShell 已退出");
    tui.expect("build");

    // Enter restores the remaining terminal, then exit ends it.
    tui.send("\r");
    tui.expect("build");
    tui.send("$memo + '-restored'\r");
    tui.expect("first-terminal-restored");
    tui.send("exit\r");
    tui.expect("PowerShell 已退出");
    tui.send("q");
    tui.exited();
}

#[test]
fn clicking_the_command_line_moves_the_shell_cursor() {
    let root = tempfile::tempdir().unwrap();
    let mut tui = Tui::start(root.path(), Some("."));
    tui.expect("PS ");
    tui.send("'aaabbb'");
    tui.expect("'aaabbb'");

    // The echoed input also contains the inserted text, so match a whole output line.
    let expect_line = |tui: &Tui, expected: &str| {
        let deadline = Instant::now() + Duration::from_secs(12);
        loop {
            let found = tui
                .screen
                .lock()
                .unwrap()
                .screen()
                .rows(37, 82) // shell body at the 120-column viewport
                .any(|line| line.trim() == expected);
            if found {
                return;
            }
            if Instant::now() >= deadline {
                let contents = tui.screen.lock().unwrap().screen().contents();
                panic!("missing line {expected:?}\n{contents}");
            }
            thread::sleep(Duration::from_millis(30));
        }
    };

    // Locate text by cell columns; byte indexes are skewed by wide sidebar glyphs.
    let find_text = |tui: &Tui, text: &str| -> (u16, u16) {
        let screen = tui.screen.lock().unwrap();
        let screen = screen.screen();
        let width = text.len() as u16;
        for row in 0..30 {
            for col in 0..120 - width {
                if screen.contents_between(row, col, row, col + width) == text {
                    return (row, col);
                }
            }
        }
        panic!("missing {text:?}");
    };

    // Click the first 'b' of the quoted input; the cursor must land before it.
    let (row, quote) = find_text(&tui, "'aaabbb'");
    tui.click(quote + 4 + 1, row + 1); // first 'b', one-based mouse column
    tui.send("X\r");
    expect_line(&tui, "aaaXbbb");

    // Clicking blank space right of the input clamps to its end.
    tui.send("'cc'");
    tui.expect("'cc'");
    let (row, quote) = find_text(&tui, "'cc'");
    tui.click(quote + 20 + 1, row + 1);
    tui.send("\x1b[DZ\r"); // one left from the end, then insert inside the quotes
    expect_line(&tui, "ccZ");

    tui.send("exit\r");
    tui.expect("PowerShell 已退出");
    tui.send("q");
    tui.exited();
}

#[test]
#[ignore = "requires NODE_EXE and PI_TUI_MODULE (absolute path to pi-tui/dist/index.js)"]
fn pi_scrollbar_and_slow_wheel() {
    let root = tempfile::tempdir().unwrap();
    let node = std::env::var("NODE_EXE").unwrap().replace('\'', "''");
    fs::write(root.path().join("check.mjs"), r#"
import { pathToFileURL } from "node:url";
const { ProcessTerminal, TuiAltScreen, ScrollView } = await import(pathToFileURL(process.env.PI_TUI_MODULE));
const term = new ProcessTerminal();
const tui = new TuiAltScreen(term, false, undefined, {wheelScrollLines: "auto"});
tui.setLayoutRoot(new ScrollView({
    render: () => Array.from({length: 200}, (_, i) => "sample-" + i + "!"),
    invalidate() {}
}, {primary: true, follow: "end", scrollbar: "auto"}));
tui.start();
term.setTitle("π - test");
setTimeout(() => term.setTitle("npm version"), 100);
setTimeout(() => process.exit(), 12000);
"#).unwrap();
    let mut tui = Tui::start(root.path(), Some("."));
    tui.expect("PS ");
    tui.send(&format!("& '{node}' check.mjs\r"));
    tui.expect("sample-199!");
    thread::sleep(Duration::from_millis(300));
    // 26 visible lines: the first row moves from 174 to 173, not a page.
    tui.send("\x1b[<80;80;15M");
    tui.expect("sample-173!");
    assert!(
        !tui.screen
            .lock()
            .unwrap()
            .screen()
            .contents()
            .contains("sample-172!")
    );
    tui.send("\x1b[<35;119;26M");
    tui.expect("█");
    tui.send("\x1b[<0;119;26M\x1b[<32;119;2M\x1b[<0;119;2m");
    tui.expect("sample-0!");
}

#[test]
fn mouse_wheel_scrolls_the_shell_scrollback() {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir(root.path().join("dir")).unwrap();
    let mut tui = Tui::start(root.path(), Some("dir"));
    tui.expect("PS ");
    tui.send("'wheel-' + 'top'; 1..100 | ForEach-Object { $_ }; 'wheel-' + 'bottom'\r");
    tui.expect("wheel-bottom");

    tui.send("\x1b[<80;80;15M");
    tui.expect("回看 1 行");
    tui.send("\x1b[<81;80;15M");
    tui.send("\x1b[<64;80;15M");
    tui.expect("回看 3 行");
    tui.send("\x1b[<72;80;15M"); // Alt + wheel up
    tui.expect("回看 8 行");
    tui.send("\x1b[<73;80;15M"); // Alt + wheel down
    tui.expect("回看 3 行");

    // Wheel up over the shell pane reveals earlier output and the indicator.
    for _ in 0..30 {
        tui.send("\x1b[<64;80;15M");
    }
    tui.expect("wheel-top");
    tui.expect("回看");

    // Wheel down returns to the latest output.
    for _ in 0..30 {
        tui.send("\x1b[<65;80;15M");
    }
    tui.expect("wheel-bottom");

    // Typing while scrolled back also snaps to the bottom.
    for _ in 0..30 {
        tui.send("\x1b[<64;80;15M");
    }
    tui.expect("wheel-top");
    tui.send("'typed-' + 'ok'\r");
    tui.expect("typed-ok");

    tui.send("exit\r");
    tui.expect("PowerShell 已退出");
    tui.send("q");
    tui.exited();
}

#[test]
fn fullscreen_program_receives_mouse_and_scroll_events_in_its_own_coordinates() {
    let root = tempfile::tempdir().unwrap();
    let mut tui = Tui::start(root.path(), Some("."));
    tui.expect("PS ");
    let probe = std::env::current_exe().unwrap();
    let probe = probe.to_string_lossy().replace('\'', "''");
    tui.send(&format!(
        "& '{probe}' --exact fullscreen_mouse_probe --nocapture --ignored\r"
    ));
    tui.expect("mouse-probe-ready");

    // The shell body starts at (37, 1) in the 120-column outer screen.
    tui.click(46, 8);
    tui.expect("Down(Left) 8 6");
    tui.expect("Up(Left) 8 6");
    tui.send("\x1b[<64;80;15M");
    tui.expect("ScrollUp 42 13");

    // Release outside the pane reaches the program at the nearest pane edge.
    tui.send("\x1b[<0;46;8M\x1b[<32;33;8M\x1b[<0;33;8m");
    tui.expect("Drag(Left) 0 6");
    tui.expect("Up(Left) 0 6");

    tui.send("d");
    tui.expect("mouse-probe-disabled");
    tui.send("\x1b[<65;80;15M");
    tui.expect("PageDown");
    tui.send("\x1b[5;2~");
    tui.expect("PageUp");
    tui.send("q");
    tui.expect("test result: ok.");

    tui.send("exit\r");
    tui.expect("PowerShell 已退出");
    tui.send("q");
    tui.exited();
}

#[test]
#[ignore = "launched in the embedded PowerShell by the fullscreen mouse test"]
fn fullscreen_mouse_probe() {
    use crossterm::{
        event::{self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode},
        execute,
        style::Print,
        terminal::{self, EnterAlternateScreen, LeaveAlternateScreen},
    };

    let mut stdout = std::io::stdout();
    terminal::enable_raw_mode().unwrap();
    execute!(stdout, EnterAlternateScreen, EnableMouseCapture).unwrap();
    execute!(stdout, Print("mouse-probe-ready\r\n")).unwrap();
    while event::poll(Duration::from_secs(10)).unwrap() {
        match event::read().unwrap() {
            Event::Mouse(mouse) => execute!(
                stdout,
                Print(format!(
                    "{:?} {} {}\r\n",
                    mouse.kind, mouse.column, mouse.row
                ))
            )
            .unwrap(),
            Event::Key(key) => match key.code {
                KeyCode::Char('q') => break,
                KeyCode::Char('d') => {
                    execute!(
                        stdout,
                        DisableMouseCapture,
                        Print("mouse-probe-disabled\r\n")
                    )
                    .unwrap();
                }
                code => execute!(stdout, Print(format!("{code:?}\r\n"))).unwrap(),
            },
            _ => {}
        }
    }
    execute!(stdout, DisableMouseCapture, LeaveAlternateScreen).unwrap();
    terminal::disable_raw_mode().unwrap();
}
