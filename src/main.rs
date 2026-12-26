mod app;
mod history;
mod input;
mod logs;
mod session;
mod subdirs;
mod themes;
mod ui;

use std::{env, io, path::PathBuf};

use anyhow::{Context, Result, bail};
use crossterm::{
    cursor::Show,
    event::{DisableMouseCapture, EnableMouseCapture},
    execute,
    style::Print,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, enable_raw_mode},
};

pub(crate) struct MouseCapture {
    pub paused: bool,
}

impl MouseCapture {
    pub fn toggle(&mut self) -> io::Result<()> {
        let mut stdout = io::stdout().lock();
        if self.paused {
            execute!(stdout, EnterAlternateScreen, EnableMouseCapture)?;
        } else {
            execute!(stdout, DisableMouseCapture)?;
            enable_raw_mode()?;
            // Windows Terminal can translate the wheel into arrow keys on the alternate screen.
            execute!(
                stdout,
                LeaveAlternateScreen,
                Show,
                Print("\r\nCtrl+滚轮调整字号  Ctrl+F7 返回\r\n")
            )?;
        }
        self.paused = !self.paused;
        Ok(())
    }
}

impl Drop for MouseCapture {
    fn drop(&mut self) {
        let _ = execute!(io::stdout(), DisableMouseCapture);
    }
}

fn main() -> Result<()> {
    let mut args = env::args_os().skip(1);
    let mut path = args.next();
    if path
        .as_deref()
        .is_some_and(|arg| arg == "-V" || arg == "--version")
    {
        println!("mt {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if path
        .as_deref()
        .is_some_and(|arg| arg == "-h" || arg == "--help")
    {
        println!(
            "Manage Terminal v{}  (-V / --version)",
            env!("CARGO_PKG_VERSION")
        );
        println!(
            "用法  manage-terminal [目录路径]\n\n双击左侧目录可打开 PowerShell。右键单击目录或终端行可在文件资源管理器中打开对应目录。按 a 添加目录，s 在子目录新建终端，n 或 Ctrl+Shift+T 同目录新建终端；空格或点击 + / - 展开或收起目录，点击终端行切换；r 或 F2 命名终端；F6 切换焦点，Ctrl+F6 显示或隐藏目录栏。\n在目录列表按 / 搜索，输入项目名或路径，按 ↑↓ 选结果，Enter 打开，Esc 取消。\n在右侧拖选文字后按 Ctrl+C 复制，按 Ctrl+F8 打开会话菜单。"
        );
        return Ok(());
    }
    let desktop = env::var_os("MT_DESKTOP").is_some_and(|value| value == "1");
    if path.as_deref().is_some_and(|arg| arg == "--") {
        path = args.next();
    }
    if args.next().is_some() {
        bail!("用法  manage-terminal [目录路径]");
    }

    logs::init();
    if desktop {
        logs::runtime(format_args!("desktop launch"));
    }
    let result = run(path, desktop);
    match &result {
        Ok(()) => logs::runtime(format_args!("exit")),
        Err(error) => logs::runtime(format_args!("exit error={error}")),
    }
    result
}

fn run(path: Option<std::ffi::OsString>, desktop: bool) -> Result<()> {
    #[cfg(windows)]
    session::use_system_conpty()?;

    let mut app = app::App::new();
    if desktop {
        let themes = themes::Themes::load();
        app.palette = themes.palette();
    }
    // Save the host input mode before Ratatui switches to raw mode.
    execute!(io::stdout(), EnableMouseCapture).context("无法启用鼠标输入")?;
    let mut mouse = MouseCapture { paused: false };
    ratatui::run(|terminal| app.run(terminal, path.map(PathBuf::from), &mut mouse))
}
