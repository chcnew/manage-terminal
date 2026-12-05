use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use anyhow::Result;
use crossterm::event::{
    self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent,
    MouseEventKind,
};
use ratatui::{
    DefaultTerminal,
    layout::{Position, Rect},
    widgets::ListState,
};

use crate::{
    MouseCapture,
    history::{self, History},
    input::{PathInput, shell_key},
    session::{self, Session},
    ui,
};

const DOUBLE_CLICK_INTERVAL: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    History,
    Shell,
}

pub enum Modal {
    Path(PathInput),
    Quit(QuitAction),
    Session(SessionAction),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum QuitAction {
    Close,
    Cancel,
}

impl QuitAction {
    const fn toggle(self) -> Self {
        match self {
            Self::Close => Self::Cancel,
            Self::Cancel => Self::Close,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SessionAction {
    Close,
    Cancel,
    Minimize,
}

impl SessionAction {
    pub const ALL: [Self; 3] = [Self::Close, Self::Cancel, Self::Minimize];

    fn shift(self, step: usize) -> Self {
        Self::ALL[(self as usize + step) % Self::ALL.len()]
    }
}

pub struct App {
    store: History,
    last_directory_click: Option<(PathBuf, u16, Instant)>,
    pub sidebar_hidden: bool,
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
            last_directory_click: None,
            sidebar_hidden: false,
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

    pub fn layout(&self, area: Rect) -> ui::Layout {
        ui::Layout::new(area, self.focus, self.sidebar_hidden)
    }

    fn toggle_sidebar(&mut self, area: Rect) {
        self.sidebar_hidden = self.layout(area).history.is_some();
        if self.sidebar_hidden {
            self.focus = Focus::Shell;
        } else if self.active().is_none() || self.layout(area).history.is_none() {
            self.focus = Focus::History;
        }
    }

    pub fn running_session_count(&self) -> usize {
        self.sessions
            .values()
            .filter(|session| !session.closing())
            .count()
    }

    fn request_quit(&mut self) -> bool {
        if self.running_session_count() == 0 {
            return true;
        }
        self.modal = Some(Modal::Quit(QuitAction::Cancel));
        false
    }

    pub fn run(
        mut self,
        terminal: &mut DefaultTerminal,
        initial: Option<PathBuf>,
        mouse_capture: &mut MouseCapture,
    ) -> Result<()> {
        let size = terminal.size()?;
        let mut area = Rect::new(0, 0, size.width, size.height);
        if let Some(path) = initial
            && let Err(error) = self.open(&path, area, true)
        {
            self.status = Some(format!("{error:#}"));
        }

        let mut redraw = true;
        let mut list = ListState::default();
        let mut tooltip: Option<ui::PathTooltip> = None;
        let mut tooltip_shown = false;
        loop {
            if self.update_sessions() {
                tooltip = None;
                redraw = true;
            }
            let visible_tooltip = tooltip.as_ref().filter(|tip| tip.ready());
            redraw |= visible_tooltip.is_some() != tooltip_shown;
            if self.active().is_some_and(Session::dirty) {
                redraw = true;
            }
            if redraw && !mouse_capture.paused {
                let frame = terminal.draw(|frame| {
                    self.resize(frame.area());
                    ui::draw(frame, &self, &mut list, visible_tooltip);
                })?;
                area = frame.area;
                tooltip_shown = visible_tooltip.is_some();
                redraw = false;
            }
            if !event::poll(Duration::from_millis(25))? {
                continue;
            }
            match event::read()? {
                Event::Key(key)
                    if key.code == KeyCode::F(7)
                        && key.modifiers == KeyModifiers::CONTROL
                        && key.kind != KeyEventKind::Release =>
                {
                    if key.kind == KeyEventKind::Press {
                        self.last_directory_click = None;
                        match mouse_capture.toggle() {
                            Ok(()) if mouse_capture.paused => {}
                            Ok(()) => {
                                terminal.clear()?;
                                self.status = Some("已恢复鼠标操作".into());
                            }
                            Err(error) => {
                                self.status = Some(format!("无法切换字号调整模式  {error}"))
                            }
                        }
                    }
                }
                _ if mouse_capture.paused => continue,
                Event::Key(key) if key.kind != KeyEventKind::Release => {
                    if self.key(key, area) {
                        return Ok(());
                    }
                }
                Event::Paste(text) => {
                    self.last_directory_click = None;
                    self.paste(text);
                }
                Event::Mouse(mouse) if mouse.kind == MouseEventKind::Moved => {
                    let position = Position::new(mouse.column, mouse.row);
                    let pane = self.layout(area).history.filter(|pane| {
                        self.modal.is_none()
                            && mouse.modifiers.is_empty()
                            && ui::pane_body(*pane).contains(position)
                    });
                    if pane.is_none()
                        || self
                            .last_directory_click
                            .as_ref()
                            .is_some_and(|(_, row, _)| *row != position.y)
                    {
                        self.last_directory_click = None;
                    }
                    if pane.is_none() || tooltip.as_ref().is_none_or(|tip| tip.row != position.y) {
                        tooltip = pane.and_then(|pane| {
                            ui::PathTooltip::new(&self, area, pane, &list, position)
                        });
                    }
                    continue;
                }
                Event::Mouse(mouse)
                    if mouse.modifiers.is_empty()
                        && matches!(
                            mouse.kind,
                            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown
                        ) =>
                {
                    self.last_directory_click = None;
                    if let Some(tip) = tooltip.as_mut().filter(|tip| tip.ready()) {
                        tip.scroll(if mouse.kind == MouseEventKind::ScrollUp {
                            -3
                        } else {
                            3
                        });
                        redraw = true;
                    }
                    continue;
                }
                Event::Mouse(mouse)
                    if mouse.kind == MouseEventKind::Down(MouseButton::Left)
                        && mouse.modifiers.is_empty() =>
                {
                    if self.click(mouse, area, &list) {
                        return Ok(());
                    }
                }
                Event::Resize(..)
                | Event::FocusLost
                | Event::Mouse(MouseEvent {
                    kind: MouseEventKind::Down(_) | MouseEventKind::Drag(_),
                    ..
                }) => self.last_directory_click = None,
                _ => continue,
            }
            tooltip = None;
            redraw = true;
        }
    }

    fn click(&mut self, mouse: MouseEvent, area: Rect, list: &ListState) -> bool {
        let previous = self.last_directory_click.take();
        let position = Position::new(mouse.column, mouse.row);
        if let Some(modal) = &self.modal {
            if matches!(modal, Modal::Session(_))
                && let Some((action, _)) = ui::session_buttons(area)
                    .into_iter()
                    .find(|(_, button)| button.contains(position))
            {
                self.modal = None;
                self.apply_session_action(action);
            } else if matches!(modal, Modal::Quit(_))
                && let Some((action, _)) = ui::quit_buttons(area)
                    .into_iter()
                    .find(|(_, button)| button.contains(position))
            {
                self.modal = None;
                return action == QuitAction::Close;
            }
            return false;
        }

        if ui::exit_button(area).contains(position) {
            return self.request_quit();
        }
        if ui::sidebar_button(area).contains(position) {
            self.toggle_sidebar(area);
            return false;
        }
        let layout = self.layout(area);
        if let Some((pane, session)) = layout.shell.zip(self.active())
            && ui::shell_close_button(pane, session.name)
                .is_some_and(|button| button.contains(position))
        {
            self.modal = Some(Modal::Session(SessionAction::Minimize));
            return false;
        }

        let Some(body) = layout.history.map(ui::pane_body) else {
            return false;
        };
        let Some(path) = ui::history_hit(self, body, list, position).cloned() else {
            return false;
        };
        let now = Instant::now();
        let double_click = previous.is_some_and(|(last_path, row, at)| {
            last_path == path && row == mouse.row && now.duration_since(at) <= DOUBLE_CLICK_INTERVAL
        });
        self.selected = Some(path.clone());
        self.focus = Focus::History;
        if double_click {
            self.open_history_path(&path, area);
        } else {
            self.status = None;
            self.last_directory_click = Some((path, mouse.row, now));
        }
        false
    }

    fn open_history_path(&mut self, path: &Path, area: Rect) {
        self.status = None;
        if let Err(error) = self.open(path, area, false) {
            self.status = Some(format!("{error:#}"));
        }
    }

    fn apply_session_action(&mut self, action: SessionAction) {
        match action {
            SessionAction::Cancel => return,
            SessionAction::Close => {
                if let Some(session) = self.active() {
                    session.close();
                }
            }
            SessionAction::Minimize => {}
        }
        self.selected = self.current.take();
        self.focus = Focus::History;
        self.sidebar_hidden = false;
        self.status =
            (action == SessionAction::Minimize).then(|| "会话已最小化，按 Enter 恢复".into());
    }

    fn resize(&self, area: Rect) {
        let layout = self.layout(area);
        if let Some((session, pane)) = self.active().zip(layout.shell) {
            let body = ui::pane_body(pane);
            if !body.is_empty() {
                session.resize(body);
            }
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
                        self.sidebar_hidden = false;
                        if matches!(self.modal, Some(Modal::Session(_))) {
                            self.modal = None;
                        }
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
        let pane = ui::Layout::new(area, Focus::Shell, self.sidebar_hidden)
            .shell
            .unwrap_or_default();
        let body = ui::pane_body(pane);
        if let Some(session) = self.sessions.get_mut(&path) {
            anyhow::ensure!(!session.closing(), "PowerShell 正在关闭，请稍后再打开");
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
        self.last_directory_click = None;
        if let Some(modal) = self.modal.take() {
            match (modal, key.code) {
                (_, KeyCode::Esc) => {}
                (Modal::Quit(action), KeyCode::Enter) if key.kind == KeyEventKind::Press => {
                    return action == QuitAction::Close;
                }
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
                (Modal::Session(action), KeyCode::Enter) if key.kind == KeyEventKind::Press => {
                    self.apply_session_action(action);
                }
                (Modal::Session(action), code) => {
                    let action = match code {
                        KeyCode::Left | KeyCode::Up | KeyCode::BackTab => action.shift(2),
                        KeyCode::Right | KeyCode::Down | KeyCode::Tab => action.shift(1),
                        _ => action,
                    };
                    self.modal = Some(Modal::Session(action));
                }
                (Modal::Quit(action), code) => {
                    let action = match code {
                        KeyCode::Left
                        | KeyCode::Up
                        | KeyCode::Right
                        | KeyCode::Down
                        | KeyCode::Tab
                        | KeyCode::BackTab => action.toggle(),
                        _ => action,
                    };
                    self.modal = Some(Modal::Quit(action));
                }
            }
            return false;
        }

        if key.code == KeyCode::F(6)
            && matches!(key.modifiers, KeyModifiers::NONE | KeyModifiers::CONTROL)
        {
            if key.kind == KeyEventKind::Press {
                if key.modifiers == KeyModifiers::CONTROL {
                    self.toggle_sidebar(area);
                } else if self.sidebar_hidden || self.active().is_some() {
                    self.sidebar_hidden = false;
                    self.focus = match self.focus {
                        Focus::History => Focus::Shell,
                        Focus::Shell => Focus::History,
                    };
                }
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
                    self.open_history_path(&path, area);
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
            KeyCode::Char('x') if key.modifiers.is_empty() && self.active().is_some() => {
                self.modal = Some(Modal::Session(SessionAction::Minimize));
            }
            KeyCode::Char('q') if key.modifiers.is_empty() => {
                return self.request_quit();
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
