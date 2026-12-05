mod app;
mod history;
mod input;
mod session;
mod ui;

use std::{env, path::PathBuf};

use anyhow::{Result, bail};

fn main() -> Result<()> {
    let mut args = env::args_os().skip(1);
    let mut path = args.next();
    if path
        .as_deref()
        .is_some_and(|arg| arg == "-h" || arg == "--help")
    {
        println!(
            "用法  manage-terminal [目录路径]\n\n在左侧选择目录，在右侧使用 PowerShell。按 a 添加目录，F6 切换焦点。"
        );
        return Ok(());
    }
    if path.as_deref().is_some_and(|arg| arg == "--") {
        path = args.next();
    }
    if args.next().is_some() {
        bail!("用法  manage-terminal [目录路径]");
    }

    #[cfg(windows)]
    session::use_system_conpty()?;

    let app = app::App::new();
    ratatui::run(|terminal| app.run(terminal, path.map(PathBuf::from)))
}
