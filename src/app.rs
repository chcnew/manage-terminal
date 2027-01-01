use std::{
    collections::{BTreeMap, BTreeSet},
    ops::RangeInclusive,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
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
    history::{self, Change, History},
    input::{PathInput, shell_key, shell_mouse},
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
    Themes(crate::themes::Themes),
    Path(PathInput),
    Rename(PathInput),
    Search(DirectorySearch),
    Subdirs(crate::subdirs::Picker),
    Quit(QuitAction),
    Session(SessionAction),
}

#[derive(Default)]
pub struct DirectorySearch {
    pub field: PathInput,
    selected: Option<Row>,
}

impl DirectorySearch {
    pub fn selected_index(&self, results: &[Row]) -> Option<usize> {
        results
            .iter()
            .position(|row| Some(row) == self.selected.as_ref())
            .or_else(|| (!results.is_empty()).then_some(0))
    }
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

#[derive(Clone, PartialEq, Eq)]
pub enum Row {
    Directory(PathBuf),
    Terminal(PathBuf, usize),
}

impl Row {
    pub fn path(&self) -> &PathBuf {
        match self {
            Self::Directory(path) | Self::Terminal(path, _) => path,
        }
    }
}

pub struct ShellSelection {
    area: Rect,
    anchor: Position,
    end: Option<Position>,
    dragging: bool,
}

impl ShellSelection {
    pub fn cells(&self, screen: &vt100::Screen, area: Rect) -> Option<RangeInclusive<(u16, u16)>> {
        let (rows, cols) = screen.size();
        if area != self.area || (rows.get(), cols.get()) != (area.height, area.width) {
            return None;
        }
        let end = self.end?;
        let anchor = (self.anchor.y - area.y, self.anchor.x - area.x);
        let end = (end.y - area.y, end.x - area.x);
        let ((start_row, mut start_col), (end_row, mut end_col)) =
            (anchor.min(end), anchor.max(end));
        if screen
            .cell(start_row, start_col)
            .is_some_and(vt100::Cell::is_wide_continuation)
        {
            start_col = start_col.saturating_sub(1);
        }
        if end_col + 1 < area.width
            && screen
                .cell(end_row, end_col)
                .is_some_and(vt100::Cell::is_wide)
        {
            end_col += 1;
        }
        Some((start_row, start_col)..=(end_row, end_col))
    }

    fn text(&self, screen: &vt100::Screen, area: Rect) -> Option<String> {
        let cells = self.cells(screen, area)?;
        let &(start_row, start_col) = cells.start();
        let &(end_row, end_col) = cells.end();
        let mut text = String::new();
        for row in start_row..=end_row {
            let start = if row == start_row { start_col } else { 0 };
            let end = if row == end_row {
                end_col + 1
            } else {
                area.width
            };
            let wrapped = screen.row_wrapped(row);
            let content_end = if !wrapped {
                // Keep spaces within the line, even if the selection ends on one.
                (start..area.width)
                    .rfind(|&col| {
                        screen.cell(row, col).is_some_and(|cell| {
                            cell.is_wide_continuation() || !matches!(cell.contents(), "" | " ")
                        })
                    })
                    .map_or(start, |col| col + 1)
            } else if row < end_row
                && screen
                    .cell(row, area.width - 1)
                    .is_some_and(|cell| cell.contents() == " ")
                && screen.cell(row + 1, 0).is_some_and(vt100::Cell::is_wide)
            {
                // ConPTY fills the last column when the next wide character needs two cells.
                area.width - 1
            } else {
                area.width
            };
            text.push_str(&screen.contents_between(row, start, row, end.min(content_end)));
            if row < end_row && !wrapped {
                text.push('\n');
            }
        }
        Some(text)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Divider {
    Idle,
    Hover,
    Dragging { offset: u16 },
}

pub struct App {
    sidebar_width: Option<u16>,
    divider: Divider,
    dragged_directory: Option<PathBuf>,
    pub palette: Option<crate::themes::Palette>,
    store: History,
    last_directory_click: Option<(PathBuf, u16, Instant)>,
    last_pi_wheel: Option<(MouseEventKind, Instant)>,
    pub shell_selection: Option<ShellSelection>,
    pub sidebar_hidden: bool,
    pub history: Vec<PathBuf>,
    parents: BTreeMap<PathBuf, PathBuf>,
    pending_children: BTreeMap<PathBuf, PathBuf>,
    pub sessions: BTreeMap<PathBuf, Vec<Session>>,
    pub expanded: BTreeSet<PathBuf>,
    pub selected: Option<Row>,
    pub current: Option<(PathBuf, usize)>,
    pub focus: Focus,
    pub modal: Option<Modal>,
    pub status: Option<String>,
}

impl App {
    pub fn new() -> Self {
        let store = History::local();
        let (history, status) = match store.read() {
            Ok(history) => (history, None),
            Err(error) => (Default::default(), Some(format!("{error:#}"))),
        };
        Self {
            store,
            palette: None,
            last_directory_click: None,
            last_pi_wheel: None,
            shell_selection: None,
            sidebar_hidden: false,
            sidebar_width: None,
            divider: Divider::Idle,
            dragged_directory: None,
            selected: history
                .paths
                .iter()
                .find(|p| !history.parents.contains_key(*p))
                .cloned()
                .map(Row::Directory),
            history: history.paths,
            parents: history.parents,
            pending_children: BTreeMap::new(),
            sessions: BTreeMap::new(),
            expanded: BTreeSet::new(),
            current: None,
            focus: Focus::History,
            modal: None,
            status,
        }
    }

    pub fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        let mut children = BTreeMap::<_, Vec<_>>::new();
        for path in self.directory_paths() {
            if let Some(root) = self.parent(path) {
                children.entry(root).or_default().push(path);
            }
        }
        for root in self.directory_paths().filter(|p| self.parent(p).is_none()) {
            self.push_directory(&mut rows, root);
            if self.expanded.contains(root)
                && let Some(paths) = children.get(root)
            {
                for path in paths {
                    self.push_directory(&mut rows, path);
                }
            }
        }
        rows
    }

    fn push_directory(&self, rows: &mut Vec<Row>, path: &PathBuf) {
        rows.push(Row::Directory(path.clone()));
        if self.expanded.contains(path)
            && let Some(sessions) = self.sessions.get(path)
        {
            rows.extend((0..sessions.len()).map(|i| Row::Terminal(path.clone(), i)));
        }
    }

    pub fn parent(&self, path: &Path) -> Option<&PathBuf> {
        self.pending_children
            .get(path)
            .or_else(|| self.parents.get(path))
    }

    pub fn expandable(&self, path: &Path) -> bool {
        self.sessions.contains_key(path)
            || self
                .parents
                .values()
                .chain(self.pending_children.values())
                .any(|p| p == path)
    }

    fn directory_paths(&self) -> impl Iterator<Item = &PathBuf> {
        self.history.iter().chain(
            self.sessions
                .keys()
                .filter(|path| !self.history.contains(path)),
        )
    }

    fn search_rows(&self, field: &PathInput) -> Vec<Row> {
        let query = field.value().replace('/', "\\").to_lowercase();
        self.directory_paths()
            .filter(|path| {
                path.to_string_lossy()
                    .replace('/', "\\")
                    .to_lowercase()
                    .contains(&query)
            })
            .cloned()
            .map(Row::Directory)
            .collect()
    }

    pub fn visible_rows(&self) -> Vec<Row> {
        if let Some(Modal::Search(search)) = &self.modal {
            self.search_rows(&search.field)
        } else {
            self.rows()
        }
    }

    pub fn active(&self) -> Option<&Session> {
        let (path, index) = self.current.as_ref()?;
        self.sessions.get(path)?.get(*index)
    }

    pub fn layout(&self, area: Rect) -> ui::Layout {
        ui::Layout::new(area, self.focus, self.sidebar_hidden, self.sidebar_width)
    }

    pub fn displayed_palette(&self) -> Option<crate::themes::Palette> {
        match &self.modal {
            Some(Modal::Themes(themes)) => themes.palette(),
            _ => self.palette,
        }
    }

    pub fn divider_active(&self) -> bool {
        self.divider != Divider::Idle
    }

    fn divider_mouse(&mut self, mouse: MouseEvent, area: Rect) -> bool {
        let Some(strip) = self.layout(area).divider() else {
            self.divider = Divider::Idle;
            return false;
        };
        let inside = strip.contains(Position::new(mouse.column, mouse.row));
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) if inside && mouse.modifiers.is_empty() => {
                self.divider = Divider::Dragging {
                    offset: mouse.column - strip.x,
                };
                self.shell_selection = None;
                self.last_directory_click = None;
                true
            }
            MouseEventKind::Drag(MouseButton::Left) | MouseEventKind::Up(MouseButton::Left)
                if let Divider::Dragging { offset } = self.divider =>
            {
                let width = mouse
                    .column
                    .saturating_add(1)
                    .saturating_sub(area.x + offset);
                self.sidebar_width = Some(ui::Layout::sidebar_width(area.width, width));
                if mouse.kind == MouseEventKind::Up(MouseButton::Left) {
                    self.divider = Divider::Idle;
                }
                true
            }
            MouseEventKind::Moved => {
                self.divider = if inside {
                    Divider::Hover
                } else {
                    Divider::Idle
                };
                inside
            }
            MouseEventKind::Down(_) => {
                self.divider = Divider::Idle;
                false
            }
            _ => false,
        }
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
            .flatten()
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
        let mut shell_button = None;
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
                    if let Some(palette) = self.displayed_palette() {
                        palette.apply(frame.buffer_mut());
                    }
                })?;
                area = frame.area;
                tooltip_shown = visible_tooltip.is_some();
                redraw = false;
            }
            if !event::poll(Duration::from_millis(25))? {
                continue;
            }
            let input = event::read()?;
            if self.dragged_directory.is_some() {
                redraw = true;
                if self.directory_drag(&input, area, &list) {
                    continue;
                }
            }
            if let Event::Mouse(mouse) = input {
                if !mouse_capture.paused && self.modal.is_none() {
                    let previous = self.divider;
                    let handled = self.divider_mouse(mouse, area);
                    redraw |= previous != self.divider;
                    if handled {
                        tooltip = None;
                        shell_button = None;
                        redraw |= mouse.kind != MouseEventKind::Moved;
                        continue;
                    }
                }
            } else if !matches!(input, Event::Key(key) if key.kind == KeyEventKind::Release) {
                self.divider = Divider::Idle;
            }
            match input {
                Event::Key(key)
                    if key.code == KeyCode::F(7)
                        && key.modifiers == KeyModifiers::CONTROL
                        && key.kind != KeyEventKind::Release =>
                {
                    if key.kind == KeyEventKind::Press {
                        self.last_directory_click = None;
                        self.shell_selection = None;
                        shell_button = None;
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
                Event::FocusLost => {
                    self.last_directory_click = None;
                    self.shell_selection = None;
                    shell_button = None;
                }
                _ if mouse_capture.paused => continue,
                Event::Key(key) if key.kind != KeyEventKind::Release => {
                    let previous = self.active().map(std::ptr::from_ref);
                    if self.key(key, area) {
                        return Ok(());
                    }
                    if self.modal.is_some() || self.active().map(std::ptr::from_ref) != previous {
                        shell_button = None;
                    }
                }
                Event::Paste(text) => {
                    self.last_directory_click = None;
                    self.shell_selection = None;
                    self.paste(text);
                }
                Event::Mouse(mouse) if self.forward_shell_mouse(mouse, area, &mut shell_button) => {
                    self.last_directory_click = None;
                    if mouse.kind == MouseEventKind::Moved {
                        tooltip = None;
                        continue;
                    }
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
                    if matches!(
                        mouse.modifiers,
                        KeyModifiers::NONE | KeyModifiers::CONTROL | KeyModifiers::ALT
                    ) && matches!(
                        mouse.kind,
                        MouseEventKind::ScrollUp | MouseEventKind::ScrollDown
                    ) =>
                {
                    self.last_directory_click = None;
                    let up = mouse.kind == MouseEventKind::ScrollUp;
                    if self.modal.is_none()
                        && let Some(pane) = self.layout(area).shell
                        && pane.contains(Position::new(mouse.column, mouse.row))
                    {
                        self.shell_selection = None;
                        tooltip = None;
                        let lines = match mouse.modifiers {
                            KeyModifiers::CONTROL => 1,
                            KeyModifiers::ALT => 5,
                            _ => 3,
                        };
                        self.scroll_shell(up, session::Scroll::Lines(lines));
                        redraw = true;
                    } else if mouse.modifiers != KeyModifiers::ALT
                        && let Some(tip) = tooltip.as_mut().filter(|tip| tip.ready())
                    {
                        tip.scroll(if up { -3 } else { 3 });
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
                Event::Mouse(mouse)
                    if mouse.kind == MouseEventKind::Down(MouseButton::Right)
                        && mouse.modifiers.is_empty() =>
                {
                    self.last_directory_click = None;
                    let position = Position::new(mouse.column, mouse.row);
                    if matches!(self.modal, None | Some(Modal::Search(_)))
                        && let Some(pane) = self.layout(area).history
                        && let Some(row) = ui::history_hit(&self, pane, &list, position)
                    {
                        self.status = open_in_explorer(row.path())
                            .err()
                            .map(|error| format!("{error:#}"));
                    }
                }
                Event::Mouse(mouse)
                    if matches!(
                        mouse.kind,
                        MouseEventKind::Drag(MouseButton::Left)
                            | MouseEventKind::Up(MouseButton::Left)
                    ) =>
                {
                    if mouse.kind == MouseEventKind::Drag(MouseButton::Left) {
                        self.last_directory_click = None;
                    }
                    if !self.extend_shell_selection(mouse) {
                        continue;
                    }
                }
                Event::Resize(..) => {
                    self.last_directory_click = None;
                    self.shell_selection = None;
                    shell_button = None;
                }
                Event::Mouse(MouseEvent {
                    kind: MouseEventKind::Down(_) | MouseEventKind::Drag(_),
                    ..
                }) => {
                    self.last_directory_click = None;
                }
                _ => continue,
            }
            tooltip = None;
            redraw = true;
        }
    }

    fn forward_shell_mouse(
        &mut self,
        mut mouse: MouseEvent,
        area: Rect,
        pressed: &mut Option<MouseButton>,
    ) -> bool {
        let (x, y, kind, modifiers) = (mouse.column, mouse.row, mouse.kind, mouse.modifiers);
        let skip = |reason: &str| {
            crate::logs::mouse(format_args!(
                "{kind:?} outer=({x},{y}) modifiers={modifiers:?} skipped={reason}"
            ));
            false
        };
        let captured = match mouse.kind {
            MouseEventKind::Down(_) => {
                *pressed = None;
                false
            }
            MouseEventKind::Drag(button) | MouseEventKind::Up(button) => {
                if *pressed != Some(button) {
                    return skip(
                        if self.shell_selection.as_ref().is_some_and(|s| s.dragging) {
                            "selection"
                        } else {
                            "no_matching_press"
                        },
                    );
                }
                if matches!(mouse.kind, MouseEventKind::Up(_)) {
                    *pressed = None;
                }
                true
            }
            _ => false,
        };
        if self.modal.is_some() {
            return skip("modal");
        }
        if self.shell_selection.as_ref().is_some_and(|s| s.dragging) {
            return skip("selection");
        }
        let (Some(session), Some(pane)) = (
            self.active().filter(|session| session.ready),
            self.layout(area).shell,
        ) else {
            return skip("no_ready_shell");
        };
        let body = ui::pane_body(pane);
        if body.is_empty() || !captured && !body.contains(Position::new(mouse.column, mouse.row)) {
            crate::logs::mouse(format_args!(
                "{kind:?} outer=({x},{y}) body={body:?} skipped=outside"
            ));
            return false;
        }
        mouse.column = mouse.column.clamp(body.x, body.right() - 1) - body.x;
        mouse.row = mouse.row.clamp(body.y, body.bottom() - 1) - body.y;
        let (bytes, mode, encoding, size, history, alternate, pi) =
            session.input_screen(|screen, pi| {
                use vt100::{MouseProtocolEncoding as Encoding, MouseProtocolMode as Mode};
                // ConPTY can consume Pi's tracking sequences while still accepting SGR input.
                let (mode, encoding) = if pi && screen.mouse_protocol_mode() == Mode::None {
                    (Mode::AnyMotion, Encoding::Sgr)
                } else {
                    (
                        screen.mouse_protocol_mode(),
                        screen.mouse_protocol_encoding(),
                    )
                };
                (
                    shell_mouse(mouse, screen, mode, encoding),
                    mode,
                    encoding,
                    screen.size(),
                    screen.scrollback(),
                    screen.alternate_screen(),
                    pi,
                )
            });
        let trace = |outcome: &str| {
            crate::logs::mouse(format_args!(
                "{kind:?} outer=({x},{y}) local=({},{}) body={body:?} screen={}x{} modifiers={modifiers:?} captured={captured} mode={mode:?} encoding={encoding:?} alternate={alternate} pi={pi} scrollback={history} {outcome}",
                mouse.column, mouse.row, size.1, size.0
            ));
        };
        let Some(bytes) = bytes else {
            trace(if mode == vt100::MouseProtocolMode::None {
                "skipped=mouse_disabled"
            } else if history != 0 {
                "skipped=scrollback"
            } else if mouse.row >= size.0.get() || mouse.column >= size.1.get() {
                "skipped=outside_screen"
            } else {
                "skipped=unsupported_event_or_encoding"
            });
            return false;
        };
        let pi_wheel = pi && matches!(kind, MouseEventKind::ScrollUp | MouseEventKind::ScrollDown);
        // Pi accelerates wheel events less than 100 ms apart. Coalesce fast
        // Ctrl+wheel bursts instead of blocking input or building up a backlog.
        if pi_wheel
            && modifiers == KeyModifiers::CONTROL
            && self.last_pi_wheel.is_some_and(|(previous, at)| {
                previous == kind && at.elapsed() < Duration::from_millis(120)
            })
        {
            trace("skipped=slow_wheel");
            return true;
        }
        let result = session.send(bytes);
        if pi_wheel && result.is_ok() {
            self.last_pi_wheel = Some((kind, Instant::now()));
        }
        match &result {
            Ok(()) => trace("queued=true"),
            Err(error) => {
                trace("queued=false");
                crate::logs::runtime(format_args!("mouse send error={error}"));
            }
        }
        if let MouseEventKind::Down(button) = mouse.kind {
            self.focus = Focus::Shell;
            if result.is_ok() {
                *pressed = Some(button);
            }
        }
        if matches!(
            mouse.kind,
            MouseEventKind::Down(_) | MouseEventKind::ScrollUp | MouseEventKind::ScrollDown
        ) {
            self.shell_selection = None;
        }
        if let Err(error) = result {
            self.status = Some(format!("{error:#}"));
        }
        true
    }

    fn click(&mut self, mouse: MouseEvent, area: Rect, list: &ListState) -> bool {
        let previous = self.last_directory_click.take();
        self.shell_selection = None;
        let position = Position::new(mouse.column, mouse.row);
        if matches!(self.modal, None | Some(Modal::Search(_))) {
            if ui::exit_button(area).contains(position) {
                self.modal = None;
                return self.request_quit();
            }
            if ui::sidebar_button(area).contains(position)
                || self
                    .layout(area)
                    .sidebar_toggle()
                    .is_some_and(|(button, _)| button.contains(position))
            {
                self.modal = None;
                self.toggle_sidebar(area);
                return false;
            }
        }
        if matches!(self.modal, Some(Modal::Search(_))) {
            let row = self
                .layout(area)
                .history
                .and_then(|pane| ui::history_hit(self, pane, list, position));
            if let Some(Modal::Search(search)) = &mut self.modal
                && let Some(row) = row
            {
                search.selected = Some(row);
                search.field.error.clear();
                self.status = None;
            }
            return false;
        }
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

        let layout = self.layout(area);
        if let Some((pane, _)) = layout.shell.zip(self.active())
            && ui::shell_close_button(pane, &layout.shell_title(self))
                .is_some_and(|button| button.contains(position))
        {
            self.open_session_actions(SessionAction::Close);
            return false;
        }

        if let Some(body) = layout.shell.map(ui::pane_body)
            && body.contains(position)
            && self.active().is_some_and(|session| session.ready)
        {
            self.focus = Focus::Shell;
            self.shell_selection = Some(ShellSelection {
                area: body,
                anchor: position,
                end: None,
                dragging: true,
            });
            return false;
        }

        let Some(pane) = layout.history else {
            return false;
        };
        let Some(row) = ui::history_hit(self, pane, list, position) else {
            return false;
        };
        let now = Instant::now();
        let path = match row {
            Row::Terminal(path, index) => {
                self.activate(path, index);
                return false;
            }
            Row::Directory(path) => path,
        };
        let double_click = previous.is_some_and(|(last_path, row, at)| {
            last_path == path && row == mouse.row && now.duration_since(at) <= DOUBLE_CLICK_INTERVAL
        });
        // Only the +/- cell toggles expansion; the rest of the row selects.
        let toggle = position.x == ui::pane_body(pane).x + 2 + ui::directory_indent(self, &path)
            && self.expandable(&path);
        self.selected = Some(Row::Directory(path.clone()));
        self.focus = Focus::History;
        if ui::handle_hit(self, pane, &path, position.x) {
            self.dragged_directory = Some(path);
            self.status = Some("拖到同级目录后松开排序  Esc 取消".into());
        } else if toggle {
            self.toggle_expanded(&path);
            self.status = None;
        } else if double_click {
            self.open_history_path(&path, area);
        } else {
            self.status = None;
            self.last_directory_click = Some((path, mouse.row, now));
        }
        false
    }

    fn directory_drag(&mut self, input: &Event, area: Rect, list: &ListState) -> bool {
        if matches!(input, Event::Key(key) if key.kind == KeyEventKind::Release) {
            return true;
        }
        let source = self.dragged_directory.take().unwrap();
        let consumed = match input {
            Event::Mouse(mouse)
                if matches!(
                    mouse.kind,
                    MouseEventKind::Drag(MouseButton::Left) | MouseEventKind::Up(MouseButton::Left)
                ) =>
            {
                let target = self
                    .layout(area)
                    .history
                    .and_then(|pane| {
                        ui::history_hit(self, pane, list, Position::new(mouse.column, mouse.row))
                    })
                    .map(|row| row.path().clone())
                    .filter(|path| {
                        self.history.contains(path) && self.parent(path) == self.parent(&source)
                    });
                if mouse.kind == MouseEventKind::Drag(MouseButton::Left) {
                    self.selected = Some(Row::Directory(target.unwrap_or_else(|| source.clone())));
                    self.dragged_directory = Some(source);
                    return true;
                }
                self.status = None;
                if let Some(dest) = target
                    && dest != source
                    && self.update_history(&source, Change::MoveTo(dest))
                {
                    self.status = Some("已保存目录顺序".into());
                }
                true
            }
            _ => {
                self.status = None;
                matches!(input, Event::Key(key) if key.code == KeyCode::Esc)
            }
        };
        self.selected = Some(Row::Directory(source));
        consumed
    }

    fn extend_shell_selection(&mut self, mouse: MouseEvent) -> bool {
        let Some(selection) = self
            .shell_selection
            .as_mut()
            .filter(|selection| selection.dragging)
        else {
            return false;
        };
        let area = selection.area;
        let position = Position::new(
            mouse.column.clamp(area.x, area.right() - 1),
            mouse.row.clamp(area.y, area.bottom() - 1),
        );
        if position != selection.anchor || selection.end.is_some() {
            selection.end = Some(position);
        }
        if mouse.kind == MouseEventKind::Up(MouseButton::Left) {
            selection.dragging = false;
            if selection.end.is_none() {
                let (area, anchor) = (selection.area, selection.anchor);
                self.shell_selection = None;
                self.move_shell_cursor(area, anchor);
            }
        }
        true
    }

    fn move_shell_cursor(&mut self, area: Rect, position: Position) {
        let Some(session) = self.active().filter(|session| session.ready) else {
            return;
        };
        let bytes = session.screen(|screen| cursor_move_bytes(screen, area, position));
        if !bytes.is_empty()
            && let Err(error) = session.send(bytes)
        {
            self.status = Some(format!("{error:#}"));
        }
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
                // Keep `current` on the closing session so the Ended event can
                // switch to a sibling terminal (or clear it when none remain).
                return;
            }
            SessionAction::Minimize => {}
        }
        self.selected = self.current.take().map(|(path, _)| Row::Directory(path));
        self.focus = Focus::History;
        self.sidebar_hidden = false;
        self.status = Some("会话已最小化，按 Enter 恢复".into());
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
        let mut changed = false;
        // Re-scan after every event so slot indices stay valid when sessions end.
        while let Some((path, index, event)) = self.next_session_event() {
            changed = true;
            match event {
                session::Event::Ready => {
                    let remember = {
                        let session = &mut self.sessions.get_mut(&path).unwrap()[index];
                        session.ready = true;
                        session.remember
                    };
                    if remember {
                        let change = self
                            .pending_children
                            .remove(&path)
                            .map_or(Change::Remember, Change::Child);
                        self.update_history(&path, change);
                    }
                }
                session::Event::Ended(result) => {
                    let selected_index = self
                        .rows()
                        .iter()
                        .position(|row| row.path() == &path)
                        .unwrap_or(0);
                    let was_current = self
                        .current
                        .as_ref()
                        .is_some_and(|(current, slot)| current == &path && *slot == index);
                    let remaining = {
                        let sessions = self.sessions.get_mut(&path).unwrap();
                        sessions.remove(index).join();
                        sessions.len()
                    };
                    if remaining == 0 {
                        self.sessions.remove(&path);
                        self.pending_children.remove(&path);
                        if !self.expandable(&path) {
                            self.expanded.remove(&path);
                        }
                    }
                    let fix_selected = match &mut self.selected {
                        Some(Row::Terminal(selected, slot)) if selected == &path => {
                            if remaining == 0 || *slot == index {
                                Some(Row::Directory(path.clone()))
                            } else {
                                if *slot > index {
                                    *slot -= 1;
                                }
                                None
                            }
                        }
                        _ => None,
                    };
                    if let Some(row) = fix_selected {
                        self.selected = Some(row);
                    }
                    if was_current {
                        self.shell_selection = None;
                        if remaining == 0 {
                            self.current = None;
                            self.focus = Focus::History;
                            self.sidebar_hidden = false;
                        } else {
                            self.current = Some((path.clone(), index.min(remaining - 1)));
                        }
                        if matches!(self.modal, Some(Modal::Session(_) | Modal::Rename(_))) {
                            self.modal = None;
                        }
                        if let Ok(code) = &result {
                            self.status = Some(format!("PowerShell 已退出 ({})", code.exit_code()));
                        }
                    } else if let Some((current, slot)) = &mut self.current
                        && current == &path
                        && *slot > index
                    {
                        *slot -= 1;
                    }
                    if remaining == 0
                        && self
                            .selected
                            .as_ref()
                            .is_some_and(|row| row.path() == &path)
                        && !self.history.contains(&path)
                    {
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

    fn next_session_event(&self) -> Option<(PathBuf, usize, session::Event)> {
        self.sessions.iter().find_map(|(path, sessions)| {
            sessions.iter().enumerate().find_map(|(index, session)| {
                session.event().map(|event| (path.clone(), index, event))
            })
        })
    }

    fn update_history(&mut self, path: &Path, change: Change) -> bool {
        match self.store.update(path, change) {
            Ok(history) => {
                self.history = history.paths;
                self.parents = history.parents;
                self.pending_children
                    .retain(|_, root| self.history.contains(root));
                true
            }
            Err(error) => {
                self.status = Some(format!("无法保存历史  {error:#}"));
                false
            }
        }
    }

    fn open(&mut self, path: &Path, area: Rect, explicit: bool) -> Result<()> {
        self.open_session(path, area, explicit, false)
    }

    fn open_new_session(&mut self, path: &Path, area: Rect) {
        self.status = None;
        if let Err(error) = self.open_session(path, area, false, true) {
            self.status = Some(format!("{error:#}"));
        }
    }

    fn open_session(&mut self, path: &Path, area: Rect, explicit: bool, new: bool) -> Result<()> {
        let path = if !explicit && self.sessions.contains_key(path) {
            path.to_owned()
        } else {
            history::directory(path)?
        };
        let remember = explicit || self.history.contains(&path);
        let pane = ui::Layout::new(area, Focus::Shell, self.sidebar_hidden, self.sidebar_width)
            .shell
            .unwrap_or_default();
        let body = ui::pane_body(pane);
        let reuse = if new {
            None
        } else {
            self.sessions
                .get(&path)
                .and_then(|sessions| sessions.iter().rposition(|session| !session.closing()))
        };
        let index = if let Some(index) = reuse {
            let session = &mut self.sessions.get_mut(&path).unwrap()[index];
            session.resize(body);
            session.remember |= remember;
            if remember && session.ready {
                self.update_history(&path, Change::Remember);
            }
            index
        } else {
            anyhow::ensure!(
                new || self.sessions.get(&path).is_none_or(Vec::is_empty),
                "PowerShell 正在关闭，请稍后再打开"
            );
            let session = Session::start(&path, body, true)?;
            let sessions = self.sessions.entry(path.clone()).or_default();
            sessions.push(session);
            sessions.len() - 1
        };
        if let Some(root) = self.parent(&path).cloned() {
            self.expanded.insert(root);
        }
        self.selected = Some(if new {
            self.expanded.insert(path.clone());
            Row::Terminal(path.clone(), index)
        } else {
            Row::Directory(path.clone())
        });
        self.current = Some((path, index));
        self.focus = Focus::Shell;
        Ok(())
    }

    fn activate(&mut self, path: PathBuf, index: usize) {
        if self
            .sessions
            .get(&path)
            .and_then(|sessions| sessions.get(index))
            .is_some_and(|session| !session.closing())
        {
            self.current = Some((path.clone(), index));
            self.selected = Some(Row::Terminal(path, index));
            self.focus = Focus::Shell;
            self.status = None;
        } else {
            self.status = Some("PowerShell 正在关闭，请稍后再打开".into());
        }
    }

    fn toggle_expanded(&mut self, path: &Path) {
        if !self.expanded.remove(path) {
            self.expanded.insert(path.to_owned());
        }
    }

    fn rename_terminal(&mut self, path: PathBuf, index: usize) {
        let Some(session) = self
            .sessions
            .get(&path)
            .and_then(|sessions| sessions.get(index))
        else {
            return;
        };
        if session.closing() {
            self.status = Some("PowerShell 正在关闭，请稍后再打开".into());
            return;
        }
        let name = session
            .label
            .clone()
            .unwrap_or_else(|| format!("终端 {}", index + 1));
        let mut field = PathInput::default();
        field.insert(&name);
        self.current = Some((path, index));
        self.modal = Some(Modal::Rename(field));
    }

    fn request_close_terminal(&mut self, path: PathBuf, index: usize) {
        if self
            .sessions
            .get(&path)
            .and_then(|sessions| sessions.get(index))
            .is_some_and(|session| !session.closing())
        {
            self.current = Some((path, index));
            self.open_session_actions(SessionAction::Minimize);
        }
    }

    fn open_session_actions(&mut self, default_action: SessionAction) {
        if self.active().is_some_and(|session| !session.closing()) {
            self.modal = Some(Modal::Session(default_action));
        }
    }

    fn select_index(&mut self, index: usize) {
        let rows = self.rows();
        self.selected = rows.get(index.min(rows.len().saturating_sub(1))).cloned();
    }

    fn search_key(&mut self, mut search: DirectorySearch, key: KeyEvent, area: Rect) {
        search.field.error.clear();
        self.status = None;
        match key.code {
            KeyCode::Up | KeyCode::Down | KeyCode::Enter => {
                let results = self.search_rows(&search.field);
                if let Some(index) = search.selected_index(&results) {
                    match key.code {
                        KeyCode::Enter if key.kind == KeyEventKind::Press => {
                            match self.open(results[index].path(), area, false) {
                                Ok(()) => return,
                                Err(error) => search.field.error = format!("{error:#}"),
                            }
                        }
                        KeyCode::Up => {
                            search.selected = Some(results[index.saturating_sub(1)].clone())
                        }
                        KeyCode::Down => {
                            search.selected =
                                Some(results[(index + 1).min(results.len() - 1)].clone())
                        }
                        _ => {}
                    }
                }
            }
            _ => {
                let previous = search.field.text.clone();
                search.field.edit(key);
                if search.field.text != previous {
                    search.selected = None;
                }
            }
        }
        self.modal = Some(Modal::Search(search));
    }

    fn key(&mut self, key: KeyEvent, area: Rect) -> bool {
        self.last_directory_click = None;
        if matches!(key.code, KeyCode::Char('c' | 'C'))
            && (key.modifiers == KeyModifiers::CONTROL
                || key.modifiers == (KeyModifiers::CONTROL | KeyModifiers::SHIFT))
            && self.copy_shell_selection(area)
        {
            return false;
        }
        self.shell_selection = None;
        if key.code == KeyCode::F(6)
            && matches!(key.modifiers, KeyModifiers::NONE | KeyModifiers::CONTROL)
            && matches!(self.modal, None | Some(Modal::Search(_)))
        {
            if key.kind == KeyEventKind::Press {
                self.modal = None;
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
        if key.code == KeyCode::F(9) && key.modifiers.is_empty() && self.modal.is_none() {
            if key.kind == KeyEventKind::Press {
                self.modal = Some(Modal::Themes(crate::themes::Themes::load()));
            }
            return false;
        }
        if key.code == KeyCode::F(8)
            && key.modifiers == KeyModifiers::CONTROL
            && self.modal.is_none()
            && self.focus == Focus::Shell
        {
            if key.kind == KeyEventKind::Press {
                self.open_session_actions(SessionAction::Minimize);
            }
            return false;
        }
        if let Some(modal) = self.modal.take() {
            match (modal, key.code) {
                (_, KeyCode::Esc) => {}
                (Modal::Themes(themes), KeyCode::Enter) if key.kind == KeyEventKind::Press => {
                    self.status = Some(match themes.save() {
                        Ok(()) => {
                            self.palette = themes.palette();
                            "主题已保存并应用".into()
                        }
                        Err(error) => format!("无法保存主题  {error:#}"),
                    });
                }
                (Modal::Themes(mut themes), code) => {
                    let last = themes.names.len() - 1;
                    match code {
                        KeyCode::Up => themes.selected = themes.selected.saturating_sub(1),
                        KeyCode::Down => themes.selected = (themes.selected + 1).min(last),
                        KeyCode::Home => themes.selected = 0,
                        KeyCode::End => themes.selected = last,
                        _ => {}
                    }
                    self.modal = Some(Modal::Themes(themes));
                }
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
                (Modal::Rename(field), KeyCode::Enter) if key.kind == KeyEventKind::Press => {
                    let name = field.text.trim();
                    if let Some((path, index)) = &self.current
                        && let Some(session) = self
                            .sessions
                            .get_mut(path)
                            .and_then(|sessions| sessions.get_mut(*index))
                    {
                        session.label = (!name.is_empty()).then(|| name.to_owned());
                    }
                }
                (Modal::Rename(mut field), _) => {
                    field.edit(key);
                    self.modal = Some(Modal::Rename(field));
                }
                (Modal::Search(search), _) => self.search_key(search, key, area),
                (Modal::Subdirs(mut picker), _) => {
                    let result = picker.key(key).and_then(|path| {
                        let Some(path) = path else { return Ok(false) };
                        anyhow::ensure!(
                            !self.parents.values().any(|p| p == &path),
                            "该目录已包含子目录，不能移入其他项目"
                        );
                        self.open_session(&path, area, true, true)?;
                        self.pending_children
                            .insert(path.clone(), picker.root.clone());
                        self.expanded.insert(picker.root.clone());
                        self.expanded.insert(path);
                        Ok(true)
                    });
                    match result {
                        Ok(true) => return false,
                        Ok(false) => {}
                        Err(error) => picker.field.error = format!("{error:#}"),
                    }
                    self.modal = Some(Modal::Subdirs(picker));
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

        if key.code == KeyCode::F(2) && key.modifiers.is_empty() {
            if key.kind == KeyEventKind::Press {
                let target = match self.focus {
                    Focus::Shell => self.current.clone(),
                    Focus::History => match self.selected.clone() {
                        Some(Row::Terminal(path, index)) => Some((path, index)),
                        _ => None,
                    },
                };
                if let Some((path, index)) = target {
                    self.rename_terminal(path, index);
                }
            }
            return false;
        }
        if key.kind == KeyEventKind::Press
            && matches!(key.code, KeyCode::Char('t' | 'T'))
            && key.modifiers == (KeyModifiers::CONTROL | KeyModifiers::SHIFT)
        {
            let path = match self.focus {
                Focus::History => self.selected.as_ref().map(|row| row.path().clone()),
                Focus::Shell => self.current.as_ref().map(|(path, _)| path.clone()),
            };
            if let Some(path) = path {
                self.open_new_session(&path, area);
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
            .position(|row| Some(row) == self.selected.as_ref())
            .unwrap_or(0);
        match key.code {
            KeyCode::Up | KeyCode::Down if key.modifiers == KeyModifiers::SHIFT => {
                if let Some(row) = self.selected.clone() {
                    let change = if key.code == KeyCode::Up {
                        Change::MoveUp
                    } else {
                        Change::MoveDown
                    };
                    self.last_directory_click = None;
                    self.update_history(row.path(), change);
                }
            }
            KeyCode::Up => self.select_index(index.saturating_sub(1)),
            KeyCode::Down => self.select_index(index + 1),
            KeyCode::Home => self.select_index(0),
            KeyCode::End => self.select_index(rows.len().saturating_sub(1)),
            _ if key.kind != KeyEventKind::Press => {}
            KeyCode::Enter => match self.selected.clone() {
                Some(Row::Directory(path)) => self.open_history_path(&path, area),
                Some(Row::Terminal(path, index)) => self.activate(path, index),
                None => {}
            },
            KeyCode::Char(' ') if key.modifiers.is_empty() => {
                if let Some(Row::Directory(path)) = self.selected.clone()
                    && self.expandable(&path)
                {
                    self.toggle_expanded(&path);
                }
            }
            KeyCode::Right => {
                if let Some(Row::Directory(path)) = self.selected.clone()
                    && self.expandable(&path)
                {
                    if self.expanded.contains(&path) {
                        self.selected = rows.get(index + 1).cloned();
                    } else {
                        self.expanded.insert(path);
                    }
                }
            }
            KeyCode::Left => match self.selected.clone() {
                Some(Row::Terminal(path, _)) => {
                    self.selected = Some(Row::Directory(path));
                }
                Some(Row::Directory(path)) => {
                    if !self.expanded.remove(&path)
                        && let Some(root) = self.parent(&path)
                    {
                        self.selected = Some(Row::Directory(root.clone()));
                    }
                }
                None => {}
            },
            KeyCode::Delete => match self.selected.clone() {
                Some(Row::Directory(path)) if self.history.contains(&path) => {
                    self.status = None;
                    if self.update_history(&path, Change::Remove) {
                        if let Some(sessions) = self.sessions.get_mut(&path) {
                            for session in sessions {
                                session.remember = false;
                            }
                        } else {
                            self.select_index(index);
                        }
                        self.status = Some("已删除目录历史".into());
                    }
                }
                Some(Row::Terminal(path, index)) => self.request_close_terminal(path, index),
                _ => {}
            },
            KeyCode::Char('a') if key.modifiers.is_empty() => {
                self.modal = Some(Modal::Path(PathInput::default()))
            }
            KeyCode::Char('/')
                if matches!(key.modifiers, KeyModifiers::NONE | KeyModifiers::SHIFT) =>
            {
                self.status = None;
                self.modal = Some(Modal::Search(DirectorySearch::default()));
            }
            KeyCode::Char('s') if key.modifiers.is_empty() => {
                self.status = None;
                if let Some(path) = self.selected.as_ref().map(Row::path) {
                    let root = self.parent(path).unwrap_or(path);
                    if !self.history.contains(root) {
                        self.status = Some("请先添加项目目录".into());
                    } else {
                        match crate::subdirs::Picker::new(root, path) {
                            Ok(picker) => self.modal = Some(Modal::Subdirs(picker)),
                            Err(error) => self.status = Some(format!("{error:#}")),
                        }
                    }
                }
            }
            KeyCode::Char('n') if key.modifiers.is_empty() => {
                if let Some(row) = self.selected.clone() {
                    self.open_new_session(row.path(), area);
                }
            }
            KeyCode::Char('r') if key.modifiers.is_empty() => {
                if let Some(Row::Terminal(path, index)) = self.selected.clone() {
                    self.rename_terminal(path, index);
                }
            }
            KeyCode::Char('x') if key.modifiers.is_empty() => match self.selected.clone() {
                Some(Row::Terminal(path, index)) => self.request_close_terminal(path, index),
                _ => self.open_session_actions(SessionAction::Minimize),
            },
            KeyCode::Char('q') if key.modifiers.is_empty() => {
                return self.request_quit();
            }
            _ => {}
        }
        false
    }

    fn copy_shell_selection(&mut self, area: Rect) -> bool {
        let (Some(selection), Some(session), Some(pane)) = (
            &self.shell_selection,
            self.active(),
            self.layout(area).shell,
        ) else {
            return false;
        };
        let Some(text) = session.screen(|screen| selection.text(screen, ui::pane_body(pane)))
        else {
            return false;
        };
        if !text.is_empty() {
            #[cfg(windows)]
            let text = text.replace('\n', "\r\n");
            self.status = Some(
                match arboard::Clipboard::new().and_then(|mut clipboard| clipboard.set_text(text)) {
                    Ok(()) => "已复制到剪贴板".into(),
                    Err(error) => format!("无法复制到剪贴板  {error}"),
                },
            );
        }
        true
    }

    fn shell_key(&mut self, key: KeyEvent) {
        if key.modifiers == KeyModifiers::SHIFT
            && matches!(key.code, KeyCode::PageUp | KeyCode::PageDown)
        {
            self.scroll_shell(key.code == KeyCode::PageUp, session::Scroll::Page);
        } else if let Some(session) = self.active() {
            let bytes =
                session.input_screen(|screen, pi| shell_key(key, screen.application_cursor(), pi));
            if let Err(error) = session.send(bytes) {
                self.status = Some(format!("{error:#}"));
            }
        }
    }

    fn scroll_shell(&mut self, up: bool, step: session::Scroll) {
        if let Some(session) = self.active().filter(|session| session.ready)
            && let Err(error) = session.scroll(up, step)
        {
            self.status = Some(format!("{error:#}"));
        }
    }

    fn paste(&mut self, text: String) {
        if let Some(Modal::Search(search)) = &mut self.modal {
            search.field.insert(&text);
            search.selected = None;
        } else if let Some(Modal::Subdirs(picker)) = &mut self.modal {
            picker.field.insert(&text);
            picker.selected = 0;
        } else if let Some(Modal::Path(field) | Modal::Rename(field)) = &mut self.modal {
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

/// A plain click on the cursor's row moves the shell cursor by arrow keys.
fn cursor_move_bytes(screen: &vt100::Screen, area: Rect, position: Position) -> Vec<u8> {
    if screen.scrollback() != 0 || screen.alternate_screen() || screen.hide_cursor() {
        return Vec::new();
    }
    let (row, col) = screen.cursor_position();
    if position.y - area.y != row {
        return Vec::new();
    }
    let col = col.min(area.width);
    let mut target = (position.x - area.x).min(area.width);
    if target < area.width
        && screen
            .cell(row, target)
            .is_some_and(vt100::Cell::is_wide_continuation)
    {
        target -= 1;
    }
    if target > col {
        // Clicking blank space lands at the end of the visible input, so arrow
        // keys never run past it (e.g. into an inline prediction).
        let content_end = (0..area.width)
            .rfind(|&x| {
                screen
                    .cell(row, x)
                    .is_some_and(|cell| !matches!(cell.contents(), "" | " "))
            })
            .map_or(0, |x| x + 1);
        target = target.min(content_end.max(col));
    }
    let (lo, hi, direction) = if target > col {
        (col, target, 'C')
    } else if target < col {
        (target, col, 'D')
    } else {
        return Vec::new();
    };
    let steps = (lo..hi)
        .filter(|&x| {
            !screen
                .cell(row, x)
                .is_some_and(vt100::Cell::is_wide_continuation)
        })
        .count();
    if steps == 0 {
        return Vec::new();
    }
    let sequence = if screen.application_cursor() {
        format!("\x1bO{direction}")
    } else {
        format!("\x1b[{direction}")
    };
    sequence.repeat(steps).into_bytes()
}

fn open_in_explorer(path: &Path) -> Result<()> {
    let directory = history::directory(path)?;
    let windows = std::env::var_os("SystemRoot").context("未设置 SystemRoot")?;
    std::process::Command::new(PathBuf::from(windows).join("explorer.exe"))
        .arg(&directory)
        .spawn()
        .with_context(|| format!("无法用文件资源管理器打开 {}", directory.display()))?;
    Ok(())
}

impl Drop for App {
    fn drop(&mut self) {
        for session in self.sessions.values().flatten() {
            session.close();
        }
        for session in std::mem::take(&mut self.sessions).into_values().flatten() {
            session.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU16;

    use super::*;

    #[test]
    fn click_moves_the_cursor_by_graphemes_on_the_same_row() {
        let area = Rect::new(0, 0, 12, 3);
        let mut parser = vt100::Parser::new(
            NonZeroU16::new(area.height).unwrap(),
            NonZeroU16::new(area.width).unwrap(),
            0,
        );
        parser.process(b"PS> abc");
        // Cursor rests after "abc"; clicking the 'a' steps left three times.
        assert_eq!(
            cursor_move_bytes(parser.screen(), area, Position::new(4, 0)),
            b"\x1b[D\x1b[D\x1b[D"
        );
        // Other rows and the cursor's own cell do nothing.
        assert!(cursor_move_bytes(parser.screen(), area, Position::new(4, 1)).is_empty());
        assert!(cursor_move_bytes(parser.screen(), area, Position::new(7, 0)).is_empty());
        // Clicking blank space clamps to the end of the visible text.
        parser.process(b"\x1b[2D"); // cursor onto 'b'
        assert_eq!(
            cursor_move_bytes(parser.screen(), area, Position::new(11, 0)),
            b"\x1b[C\x1b[C"
        );
    }

    #[test]
    fn click_counts_wide_characters_once_and_honors_cursor_mode() {
        let area = Rect::new(0, 0, 12, 3);
        let mut parser = vt100::Parser::new(
            NonZeroU16::new(area.height).unwrap(),
            NonZeroU16::new(area.width).unwrap(),
            0,
        );
        parser.process("PS> 中文x".as_bytes());
        // Clicking either half of 文 lands on its first cell: two steps left.
        for column in [6, 7] {
            assert_eq!(
                cursor_move_bytes(parser.screen(), area, Position::new(column, 0)),
                b"\x1b[D\x1b[D"
            );
        }
        parser.process(b"\x1b[?1h");
        assert_eq!(
            cursor_move_bytes(parser.screen(), area, Position::new(4, 0)),
            b"\x1bOD\x1bOD\x1bOD"
        );
    }

    #[test]
    fn shell_selection_preserves_wide_text_and_logical_line_breaks() {
        let area = Rect::new(30, 1, 6, 4);
        let mut parser = vt100::Parser::new(
            NonZeroU16::new(area.height).unwrap(),
            NonZeroU16::new(area.width).unwrap(),
            0,
        );
        parser.process("a中文bcd\r\n下z".as_bytes());
        let selection = ShellSelection {
            area,
            anchor: Position::new(area.x, area.y + 2),
            end: Some(Position::new(area.x + 2, area.y)),
            dragging: false,
        };

        assert_eq!(
            selection.cells(parser.screen(), area),
            Some((0, 1)..=(2, 1))
        );
        assert_eq!(
            selection.text(parser.screen(), area).as_deref(),
            Some("中文bcd\n下")
        );
    }

    #[test]
    fn shell_selection_removes_line_end_padding_and_keeps_indentation() {
        let area = Rect::new(30, 1, 16, 4);
        let mut parser = vt100::Parser::new(
            NonZeroU16::new(area.height).unwrap(),
            NonZeroU16::new(area.width).unwrap(),
            0,
        );
        parser.process(b"first    \r\n   \r\n  two  words   \r\nlast   ");
        let mut selection = ShellSelection {
            area,
            anchor: Position::new(area.x, area.y),
            end: Some(Position::new(area.right() - 1, area.bottom() - 1)),
            dragging: false,
        };
        assert_eq!(
            selection.text(parser.screen(), area).as_deref(),
            Some("first\n\n  two  words\nlast")
        );

        selection.anchor = Position::new(area.x + 2, area.y + 2);
        selection.end = Some(Position::new(area.x + 6, area.y + 2));
        assert_eq!(
            selection.text(parser.screen(), area).as_deref(),
            Some("two  ")
        );
    }

    #[test]
    fn shell_selection_joins_soft_wraps_without_wide_character_padding() {
        let area = Rect::new(30, 1, 6, 5);
        let mut parser = vt100::Parser::new(
            NonZeroU16::new(area.height).unwrap(),
            NonZeroU16::new(area.width).unwrap(),
            0,
        );
        // ConPTY inserts a space when a wide character will not fit in the last column.
        parser.process("abcde 中文\r\nalpha beta\r\nend".as_bytes());
        let selection = ShellSelection {
            area,
            anchor: Position::new(area.x, area.y),
            end: Some(Position::new(area.x + 2, area.bottom() - 1)),
            dragging: false,
        };

        assert_eq!(
            selection.text(parser.screen(), area).as_deref(),
            Some("abcde中文\nalpha beta\nend")
        );
    }
}
