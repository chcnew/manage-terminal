use std::{
    env, fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use tempfile::NamedTempFile;

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
enum SavedHistory {
    Recent(Vec<PathBuf>),
    Manual { order: Vec<PathBuf> },
}

pub enum Change {
    Remember,
    Remove,
    MoveUp,
    MoveDown,
}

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
        Ok(self.load()?.0)
    }

    fn load(&self) -> Result<(Vec<PathBuf>, bool)> {
        let file = self.root()?.join("history.json");
        match fs::read(&file) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map(|saved| match saved {
                    SavedHistory::Recent(paths) => (paths, false),
                    SavedHistory::Manual { order } => (order, true),
                })
                .with_context(|| format!("历史格式无效 {}", file.display())),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok((Vec::new(), false)),
            Err(error) => Err(error).with_context(|| format!("无法读取历史 {}", file.display())),
        }
    }

    pub fn update(&self, path: &Path, change: Change) -> Result<Vec<PathBuf>> {
        let root = self.root()?;
        fs::create_dir_all(root)?;
        let lock = fs::File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(root.join("history.lock"))?;
        lock.lock()?;

        let (mut paths, mut manual) = self.load()?;
        match change {
            Change::Remember if manual => {
                if paths.iter().any(|entry| entry == path) {
                    return Ok(paths);
                }
                paths.push(path.to_owned());
            }
            Change::Remember => {
                paths.retain(|entry| entry != path);
                paths.insert(0, path.to_owned());
            }
            Change::Remove => paths.retain(|entry| entry != path),
            Change::MoveUp | Change::MoveDown => {
                let index = paths
                    .iter()
                    .position(|entry| entry == path)
                    .context("只能移动已保存的目录")?;
                let target = if matches!(change, Change::MoveUp) {
                    index.saturating_sub(1)
                } else {
                    (index + 1).min(paths.len() - 1)
                };
                if index == target {
                    return Ok(paths);
                }
                paths.swap(index, target);
                manual = true;
            }
        }
        let mut temp = NamedTempFile::new_in(root)?;
        let saved = if manual {
            SavedHistory::Manual {
                order: paths.clone(),
            }
        } else {
            SavedHistory::Recent(paths.clone())
        };
        serde_json::to_writer_pretty(temp.as_file_mut(), &saved)?;
        temp.write_all(b"\n")?;
        temp.as_file().sync_all()?;
        temp.persist(root.join("history.json"))?;
        Ok(paths)
    }
}
