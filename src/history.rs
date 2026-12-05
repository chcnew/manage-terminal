use std::{
    env, fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use tempfile::NamedTempFile;

pub fn directory(path: &Path) -> Result<PathBuf> {
    ensure!(!path.as_os_str().is_empty(), "请输入目录路径");
    let path =
        dunce::canonicalize(path).with_context(|| format!("无法访问目录 {}", path.display()))?;
    ensure!(path.is_dir(), "{} 不是目录", path.display());
    Ok(path)
}

pub struct History {
    root: Option<PathBuf>,
}

impl History {
    pub fn local() -> Self {
        Self {
            root: env::var_os("LOCALAPPDATA")
                .map(|value| PathBuf::from(value).join("manage-terminal")),
        }
    }

    fn root(&self) -> Result<&Path> {
        self.root.as_deref().context("未设置 LOCALAPPDATA")
    }

    pub fn read(&self) -> Result<Vec<PathBuf>> {
        let file = self.root()?.join("history.json");
        match fs::read(&file) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .with_context(|| format!("历史格式无效 {}", file.display())),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(Vec::new()),
            Err(error) => Err(error).with_context(|| format!("无法读取历史 {}", file.display())),
        }
    }

    pub fn update(&self, path: &Path, remember: bool) -> Result<Vec<PathBuf>> {
        let root = self.root()?;
        fs::create_dir_all(root)?;
        let lock = fs::File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(root.join("history.lock"))?;
        lock.lock()?;

        let mut paths = self.read()?;
        paths.retain(|entry| entry != path);
        if remember {
            paths.insert(0, path.to_owned());
        }
        let mut temp = NamedTempFile::new_in(root)?;
        serde_json::to_writer_pretty(temp.as_file_mut(), &paths)?;
        temp.write_all(b"\n")?;
        temp.as_file().sync_all()?;
        temp.persist(root.join("history.json"))?;
        Ok(paths)
    }
}
