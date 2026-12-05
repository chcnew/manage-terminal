use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::Result;
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::{DefaultTerminal, layout::Rect};

use crate::{
    history::{self, History},
    input::{PathInput, shell_key},
    session::{self, Session},
    ui,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    History,
    Shell,
}

pub enum Modal {
    Path(PathInput),
    Quit,
}

pub struct App {
    store: History,
    pub history: Vec<PathBuf>,
    pub sessions: BTreeMap<PathBuf, Session>,
    pub selected: Option<PathBuf>,
    pub current: Option<PathBuf>,
    pub focus: Focus,
    pub modal: Option<Modal>,
    pub status: Option<String>,
}

impl App {
    pub fn new() -> Self {
        let store = History::local();
        let (history, status) = match store.read() {
            Ok(history) => (history, None),
            Err(error) => (Vec::new(), Some(format!("{error:#}"))),
        };
        Self {
            store,
            selected: history.first().cloned(),
            history,
            sessions: BTreeMap::new(),
            current: None,
            focus: Focus::History,
            modal: None,
            status,
        }
    }

    pub fn rows(&self) -> Vec<&PathBuf> {
        self.history
            .iter()
            .chain(
                self.sessions
                    .keys()
                    .filter(|path| !self.history.contains(path)),
            )
            .collect()
    }

    pub fn active(&self) -> Option<&Session> {
        self.current
            .as_ref()
            .and_then(|path| self.sessions.get(path))
    }

    pub fn run(mut self, terminal: &mut DefaultTerminal, initial: Option<PathBuf>) -> Result<()> {
        let mut size = terminal.size()?;
        if let Some(path) = initial {
            let area = Rect::new(0, 0, size.width, size.height);
            if let Err(error) = self.open(&path, area, true) {
                self.status = Some(format!("{error:#}"));
            }
        }

        let mut redraw = true;
        let mut list = ratatui::widgets::ListState::default();
        loop {
            redraw |= self.update_sessions();
            if self.active().is_some_and(Session::dirty) {
                redraw = true;
            }
            if redraw {
                terminal.draw(|frame| ui::draw(frame, &self, &mut list))?;
                redraw = false;
            }
            if !event::poll(Duration::from_millis(25))? {
                continue;
            }
            let ev = event::read()?;
            if let Event::Resize(width, height) = ev {
                size = ratatui::layout::Size::new(width, height);
            }
            let area = Rect::new(0, 0, size.width, size.height);
            match ev {
                Event::Key(key) if key.kind != KeyEventKind::Release => {
                    if self.key(key, area) {
                        return Ok(());
                    }
                }
                Event::Paste(text) => self.paste(text),
                Event::Resize(..) => self.resize(area),
                _ => continue,
            }
            redraw = true;
        }
    }

    fn resize(&self, area: Rect) {
        let layout = ui::Layout::new(area, self.focus);
        if let Some((session, pane)) = self.active().zip(layout.shell) {
            session.resize(ui::shell_body(pane));
        }
    }

    fn update_sessions(&mut self) -> bool {
        let events: Vec<_> = self
            .sessions
            .iter()
            .filter_map(|(path, session)| session.event().map(|event| (path.clone(), event)))
            .collect();
        let changed = !events.is_empty();
        for (path, event) in events {
            match event {
                session::Event::Ready => {
                    let session = self.sessions.get_mut(&path).unwrap();
                    session.ready = true;
                    if session.remember {
                        self.update_history(&path, true);
                    }
                }
                session::Event::Ended(result) => {
                    let selected_index = self
                        .rows()
                        .iter()
                        .position(|row| *row == &path)
                        .unwrap_or(0);
                    if let Some(session) = self.sessions.remove(&path) {
                        session.join();
                    }
                    if self.current.as_ref() == Some(&path) {
                        self.current = None;
                        self.focus = Focus::History;
                        if let Ok(code) = &result {
                            self.status = Some(format!("PowerShell 已退出 ({})", code.exit_code()));
                        }
                    }
                    if self.selected.as_ref() == Some(&path) && !self.history.contains(&path) {
                        self.select_index(selected_index);
                    }
                    if let Err(error) = result {
                        self.status = Some(format!("{}  {error:#}", path.display()));
                    }
                }
            }
        }
        changed
    }

    fn update_history(&mut self, path: &Path, remember: bool) -> bool {
        match self.store.update(path, remember) {
            Ok(history) => {
                self.history = history;
                true
            }
            Err(error) => {
                self.status = Some(format!("无法保存历史  {error:#}"));
                false
            }
        }
    }

    fn open(&mut self, path: &Path, area: Rect, explicit: bool) -> Result<()> {
        let path = if !explicit && self.sessions.contains_key(path) {
            path.to_owned()
        } else {
            history::directory(path)?
        };
        let remember = explicit || self.history.contains(&path);
        let pane = ui::Layout::new(area, Focus::Shell)
            .shell
            .unwrap_or_default();
        let body = ui::shell_body(pane);
        if let Some(session) = self.sessions.get_mut(&path) {
            session.resize(body);
            session.remember |= remember;
            if remember && session.ready {
                self.update_history(&path, true);
            }
        } else {
            let session = Session::start(&path, body, true)?;
            self.sessions.insert(path.clone(), session);
        }
        self.selected = Some(path.clone());
        self.current = Some(path);
        self.focus = Focus::Shell;
        Ok(())
    }

    fn select_index(&mut self, index: usize) {
        let rows = self.rows();
        self.selected = rows
            .get(index.min(rows.len().saturating_sub(1)))
            .map(|row| (*row).clone());
    }

    fn key(&mut self, key: KeyEvent, area: Rect) -> bool {
        if let Some(modal) = self.modal.take() {
            match (modal, key.code) {
                (_, KeyCode::Esc) => {}
                (Modal::Quit, KeyCode::Enter) if key.kind == KeyEventKind::Press => return true,
                (Modal::Path(mut field), KeyCode::Enter) if key.kind == KeyEventKind::Press => {
                    self.status = None;
                    if let Err(error) = self.open(Path::new(field.value()), area, true) {
                        field.error = format!("{error:#}");
                        self.modal = Some(Modal::Path(field));
                    }
                }
                (Modal::Path(mut field), _) => {
                    field.edit(key);
                    self.modal = Some(Modal::Path(field));
                }
                (Modal::Quit, _) => self.modal = Some(Modal::Quit),
            }
            return false;
        }

        if key.code == KeyCode::F(6) && key.modifiers.is_empty() {
            if key.kind == KeyEventKind::Press && self.active().is_some() {
                self.focus = match self.focus {
                    Focus::History => Focus::Shell,
                    Focus::Shell => Focus::History,
                };
                self.resize(area);
            }
            return false;
        }
        if self.focus == Focus::Shell {
            self.shell_key(key);
            return false;
        }

        let rows = self.rows();
        let index = rows
            .iter()
            .position(|row| Some(*row) == self.selected.as_ref())
            .unwrap_or(0);
        match key.code {
            KeyCode::Up => self.select_index(index.saturating_sub(1)),
            KeyCode::Down => self.select_index(index + 1),
            KeyCode::Home => self.select_index(0),
            KeyCode::End => self.select_index(rows.len().saturating_sub(1)),
            _ if key.kind != KeyEventKind::Press => {}
            KeyCode::Enter => {
                if let Some(path) = self.selected.clone() {
                    self.status = None;
                    if let Err(error) = self.open(&path, area, false) {
                        self.status = Some(format!("{error:#}"));
                    }
                }
            }
            KeyCode::Delete => {
                if let Some(path) = self
                    .selected
                    .clone()
                    .filter(|path| self.history.contains(path))
                {
                    self.status = None;
                    if self.update_history(&path, false) {
                        if let Some(session) = self.sessions.get_mut(&path) {
                            session.remember = false;
                        } else {
                            self.select_index(index);
                        }
                        self.status = Some("已删除目录历史".into());
                    }
                }
            }
            KeyCode::Char('a') if key.modifiers.is_empty() => {
                self.modal = Some(Modal::Path(PathInput::default()))
            }
            KeyCode::Char('q') if key.modifiers.is_empty() => {
                if self.sessions.is_empty() {
                    return true;
                }
                self.modal = Some(Modal::Quit);
            }
            _ => {}
        }
        false
    }

    fn shell_key(&mut self, key: KeyEvent) {
        if let Some(session) = self.active() {
            match (key.code, key.modifiers) {
                (KeyCode::PageUp, KeyModifiers::SHIFT) => session.scroll(1),
                (KeyCode::PageDown, KeyModifiers::SHIFT) => session.scroll(-1),
                _ => {
                    let bytes =
                        shell_key(key, session.screen(|screen| screen.application_cursor()));
                    if let Err(error) = session.send(bytes) {
                        self.status = Some(format!("{error:#}"));
                    }
                }
            }
        }
    }

    fn paste(&mut self, text: String) {
        if let Some(Modal::Path(field)) = &mut self.modal {
            field.insert(&text);
        } else if self.modal.is_none()
            && self.focus == Focus::Shell
            && let Some(session) = self.active()
        {
            let text = text.replace("\r\n", "\r").replace('\n', "\r");
            let bytes = if session.screen(|screen| screen.bracketed_paste()) {
                format!("\x1b[200~{text}\x1b[201~").into_bytes()
            } else {
                text.into_bytes()
            };
            if let Err(error) = session.send(bytes) {
                self.status = Some(format!("{error:#}"));
            }
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        for session in self.sessions.values() {
            session.close();
        }
        for session in std::mem::take(&mut self.sessions).into_values() {
            session.join();
        }
    }
}
