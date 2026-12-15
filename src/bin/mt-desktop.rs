#![windows_subsystem = "windows"]

use std::{env, io, path::PathBuf, process::Command};

fn main() -> io::Result<()> {
    let exe = env::current_exe()?.with_file_name("mt.exe");
    let terminal = env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join("Microsoft/WindowsApps/wt.exe");
    let mut command = Command::new(terminal);
    command
        .args([
            "-w",
            "new",
            "new-tab",
            "--inheritEnvironment",
            "-p",
            "Windows PowerShell",
            "-d",
        ])
        .arg(env::current_dir()?);
    command.env("MT_DESKTOP", "1").arg(&exe);
    if command.spawn().is_err() {
        Command::new(exe).env("MT_DESKTOP", "1").spawn()?;
    }
    Ok(())
}
