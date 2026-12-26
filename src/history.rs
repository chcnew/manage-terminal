use std::{
    collections::BTreeMap,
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
    Ordered {
        order: Vec<PathBuf>,
        #[serde(default)]
        parents: BTreeMap<PathBuf, PathBuf>,
        #[serde(default = "manual_default")]
        manual: bool,
    },
}

// Older objects with just `order` always used manual sorting.
fn manual_default() -> bool {
    true
}

#[derive(Default)]
pub struct Directories {
    pub paths: Vec<PathBuf>,
    pub parents: BTreeMap<PathBuf, PathBuf>,
}

pub enum Change {
    Remember,
    Child(PathBuf),
    Remove,
    MoveUp,
    MoveDown,
    MoveTo(PathBuf),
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

    pub fn read(&self) -> Result<Directories> {
        Ok(self.load()?.0)
    }

    fn load(&self) -> Result<(Directories, bool)> {
        let file = self.root()?.join("history.json");
        match fs::read(&file) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map(|saved| match saved {
                    SavedHistory::Recent(paths) => (
                        Directories {
                            paths,
                            ..Default::default()
                        },
                        false,
                    ),
                    SavedHistory::Ordered {
                        order,
                        parents,
                        manual,
                    } => (
                        Directories {
                            paths: order,
                            parents,
                        },
                        manual,
                    ),
                })
                .with_context(|| format!("历史格式无效 {}", file.display())),
            Err(error) if error.kind() == ErrorKind::NotFound => {
                Ok((Directories::default(), false))
            }
            Err(error) => Err(error).with_context(|| format!("无法读取历史 {}", file.display())),
        }
    }

    pub fn update(&self, path: &Path, change: Change) -> Result<Directories> {
        let root = self.root()?;
        fs::create_dir_all(root)?;
        let lock = fs::File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(root.join("history.lock"))?;
        lock.lock()?;

        let (mut dirs, mut manual) = self.load()?;
        let Directories { paths, parents } = &mut dirs;
        if let Change::Child(root) = &change {
            ensure!(
                paths.contains(root) && !parents.contains_key(root),
                "项目目录已移除"
            );
            ensure!(
                path != root && path.starts_with(root),
                "请选择项目内的子目录"
            );
            ensure!(
                !parents.values().any(|parent| parent == path),
                "该目录已包含子目录，不能移入其他项目"
            );
            parents.insert(path.to_owned(), root.clone());
            if !paths.iter().any(|entry| entry == path) {
                paths.push(path.to_owned());
            }
        }
        match change {
            Change::Remember | Change::Child(_) => {
                let root = parents.get(path).map_or(path, PathBuf::as_path);
                if !manual {
                    paths.retain(|entry| entry != root);
                    paths.insert(0, root.to_owned());
                } else if !paths.iter().any(|entry| entry == root) {
                    paths.push(root.to_owned());
                } else if matches!(change, Change::Remember) {
                    return Ok(dirs);
                }
            }
            Change::Remove => {
                paths.retain(|entry| entry != path);
                parents.retain(|child, root| child != path && root != path);
            }
            Change::MoveUp | Change::MoveDown | Change::MoveTo(_) => {
                let siblings: Vec<_> = paths
                    .iter()
                    .enumerate()
                    .filter(|(_, entry)| parents.get(*entry) == parents.get(path))
                    .map(|(i, _)| i)
                    .collect();
                let index = siblings
                    .iter()
                    .position(|&i| paths[i] == path)
                    .context("只能移动已保存的目录")?;
                let target = match change {
                    Change::MoveTo(dest) => siblings
                        .iter()
                        .position(|&i| paths[i] == dest)
                        .context("只能在同级目录之间排序")?,
                    Change::MoveUp => index.saturating_sub(1),
                    _ => (index + 1).min(siblings.len() - 1),
                };
                if index == target {
                    return Ok(dirs);
                }
                let from = siblings[index];
                let to = siblings[target];
                let moved = paths.remove(from);
                paths.insert(to, moved);
                manual = true;
            }
        }
        let mut temp = NamedTempFile::new_in(root)?;
        let saved = if manual || !parents.is_empty() {
            SavedHistory::Ordered {
                order: paths.clone(),
                parents: parents.clone(),
                manual,
            }
        } else {
            SavedHistory::Recent(paths.clone())
        };
        serde_json::to_writer_pretty(temp.as_file_mut(), &saved)?;
        temp.write_all(b"\n")?;
        temp.as_file().sync_all()?;
        temp.persist(root.join("history.json"))?;
        Ok(dirs)
    }
}
