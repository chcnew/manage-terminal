use std::{
    env, fmt,
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

use time::{Date, OffsetDateTime};

static LOGS: OnceLock<Mutex<Logs>> = OnceLock::new();

struct Logs {
    dir: PathBuf,
    day: Option<Date>,
    runtime: Option<File>,
    mouse: Option<File>,
    trace_mouse: bool,
}

pub fn init() {
    let Ok(mut dir) = env::current_exe() else {
        return;
    };
    dir.set_file_name("logs");
    if let Err(error) = fs::create_dir_all(&dir) {
        eprintln!("无法创建日志目录: {error}");
        return;
    }
    let trace_mouse = env::var("MT_MOUSE_LOG").as_deref() == Ok("1");
    let _ = LOGS.set(Mutex::new(Logs::new(dir, trace_mouse)));
    runtime(format_args!("start mouse_log={trace_mouse}"));
}

pub fn runtime(message: fmt::Arguments<'_>) {
    record(false, message);
}

pub fn mouse(message: fmt::Arguments<'_>) {
    record(true, message);
}

fn record(mouse: bool, message: fmt::Arguments<'_>) {
    let Some(logs) = LOGS.get() else { return };
    let Ok(mut logs) = logs.lock() else { return };
    if mouse && !logs.trace_mouse {
        return;
    }
    let now = OffsetDateTime::now_local().unwrap_or_else(|_| OffsetDateTime::now_utc());
    // Diagnostics must not interrupt a running terminal.
    let _ = logs.write(now, mouse, message);
}

impl Logs {
    fn new(dir: PathBuf, trace_mouse: bool) -> Self {
        Self {
            dir,
            day: None,
            runtime: None,
            mouse: None,
            trace_mouse,
        }
    }

    fn write(
        &mut self,
        now: OffsetDateTime,
        mouse: bool,
        message: fmt::Arguments<'_>,
    ) -> io::Result<()> {
        let day = now.date();
        if self.day != Some(day) {
            self.runtime = None;
            self.mouse = None;
            self.day = Some(day);
            cleanup(&self.dir, day);
        }
        let (prefix, slot) = if mouse {
            ("mouse", &mut self.mouse)
        } else {
            ("mt", &mut self.runtime)
        };
        if slot.is_none() {
            let path = self.dir.join(format!("{prefix}-{day}.log"));
            *slot = Some(File::options().create(true).append(true).open(path)?);
        }
        let (h, m, s, ms) = now.to_hms_milli();
        let line = format!(
            "[{h:02}:{m:02}:{s:02}.{ms:03}] pid={} {:?} {message}\n",
            std::process::id(),
            std::thread::current().id()
        );
        slot.as_mut().unwrap().write_all(line.as_bytes())
    }
}

fn cleanup(dir: &Path, today: Date) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let cutoff = today - time::Duration::days(7);
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some(date) = name
            .strip_prefix("mt-")
            .or_else(|| name.strip_prefix("mouse-"))
            .and_then(|rest| rest.strip_suffix(".log"))
        else {
            continue;
        };
        let mut parts = date.split('-');
        let mut parse = || -> Option<Date> {
            let year = parts.next()?.parse().ok()?;
            let month = parts.next()?.parse::<u8>().ok()?.try_into().ok()?;
            let day = parts.next()?.parse().ok()?;
            Date::from_calendar_date(year, month, day).ok()
        };
        if let Some(day) = parse()
            && day < cutoff
            && day.to_string() == date
        {
            let _ = fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotates_and_only_removes_expired_daily_logs() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let mut logs = Logs::new(dir.to_owned(), true);
        let start = OffsetDateTime::UNIX_EPOCH;
        logs.write(start, false, format_args!("start")).unwrap();
        logs.write(start, true, format_args!("Moved")).unwrap();
        fs::write(dir.join("mouse-1970-01-01-copy.log"), "").unwrap();
        logs.write(start + time::Duration::days(7), false, format_args!("next"))
            .unwrap();
        assert!(
            fs::read_to_string(dir.join("mouse-1970-01-01.log"))
                .unwrap()
                .contains("Moved")
        );
        logs.write(start + time::Duration::days(8), false, format_args!("end"))
            .unwrap();
        assert!(!dir.join("mt-1970-01-01.log").exists());
        assert!(!dir.join("mouse-1970-01-01.log").exists());
        assert!(dir.join("mouse-1970-01-01-copy.log").exists());
        assert!(dir.join("mt-1970-01-08.log").exists());
        assert!(dir.join("mt-1970-01-09.log").exists());
    }
}
