use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use crossterm::event::{KeyCode, KeyEvent};

use crate::{history, input::PathInput};

pub struct Picker {
    pub root: PathBuf,
    pub folder: PathBuf,
    pub field: PathInput,
    pub selected: usize,
    entries: Vec<PathBuf>,
}

impl Picker {
    pub fn new(root: &Path, folder: &Path) -> Result<Self> {
        let folder = history::directory(folder)?;
        ensure!(folder.starts_with(root), "请选择项目内的目录");
        let mut entries = Vec::new();
        for entry in
            std::fs::read_dir(&folder).with_context(|| format!("无法读取 {}", folder.display()))?
        {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                entries.push(entry.path());
            }
        }
        entries
            .sort_by_cached_key(|path| path.file_name().unwrap().to_string_lossy().to_lowercase());
        Ok(Self {
            root: root.to_owned(),
            folder,
            entries,
            selected: 0,
            field: PathInput::default(),
        })
    }

    pub fn matches(&self) -> impl Iterator<Item = &PathBuf> {
        let query = self.field.value().to_lowercase();
        self.entries.iter().filter(move |path| {
            query.is_empty()
                || path
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .to_lowercase()
                    .contains(&query)
        })
    }

    pub fn key(&mut self, key: KeyEvent) -> Result<Option<PathBuf>> {
        self.field.error.clear();
        match key.code {
            KeyCode::Up => self.selected = self.selected.saturating_sub(1),
            KeyCode::Down => {
                let count = self.matches().count();
                self.selected = (self.selected + 1).min(count.saturating_sub(1));
            }
            KeyCode::Left if self.folder != self.root => {
                let mut parent = Self::new(&self.root, self.folder.parent().unwrap())?;
                parent.selected = parent
                    .entries
                    .iter()
                    .position(|p| p == &self.folder)
                    .unwrap_or(0);
                *self = parent;
            }
            KeyCode::Left => {}
            KeyCode::Enter | KeyCode::Right => {
                let Some(child) = self.matches().nth(self.selected).cloned() else {
                    return Ok(None);
                };
                if key.code == KeyCode::Enter {
                    let path = history::directory(&child)?;
                    ensure!(
                        path != self.root && path.starts_with(&self.root),
                        "请选择项目内的子目录"
                    );
                    return Ok(Some(path));
                }
                *self = Self::new(&self.root, &child)?;
            }
            _ => {
                self.field.edit(key);
                self.selected = 0;
            }
        }
        Ok(None)
    }
}
