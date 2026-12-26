use std::{
    ops::RangeInclusive,
    path::Path,
    time::{Duration, Instant},
};

use ratatui::{
    Frame,
    buffer::{Buffer, CellDiffOption},
    layout::{Position, Rect},
    style::{Color, Modifier, Style, Stylize},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph, Widget, Wrap},
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::app::{App, Focus, Modal, QuitAction, Row, SessionAction};
use crate::session::Session;

const ACCENT: Color = Color::LightCyan;
const SECONDARY: Color = Color::Reset;
const ERROR: Color = Color::LightYellow;
pub(crate) const BUTTON: Color = Color::Black;
const ACTIVE_ROW: Color = Color::Blue;
const ROW_SELECTOR: &str = "> ";
const DRAG_HANDLE: &str = "↕️";
const FOLDER_ICON: &str = "📁 ";
const OPEN_FOLDER_ICON: &str = "📂 ";
const TERMINAL_ICON: &str = "💻 ";
const TERMINAL_INDENT: &str = "      "; // Two disclosure columns plus four spaces.
const SIDEBAR_BUTTON_WITH_SHORTCUT: u16 = 18;

pub struct Layout {
    pub history: Option<Rect>,
    pub shell: Option<Rect>,
    detail: Rect,
    shortcuts: Rect,
}

impl Layout {
    pub fn sidebar_toggle(&self) -> Option<(Rect, &'static str)> {
        let (pane, label) = match self.history {
            Some(pane) => (pane, "‹ 收起"),
            None => (self.shell?, "› 展开目录"),
        };
        let width = label.width() as u16;
        if pane.height == 0 || pane.width < width + 14 {
            return None;
        }
        let x = if self.history.is_some() {
            pane.right() - width - 2
        } else {
            pane.x + 2
        };
        Some((Rect::new(x, pane.y, width, 1), label))
    }

    pub fn shell_title(&self, app: &App) -> String {
        let mut title = shell_title(app);
        if self.history.is_none()
            && let Some((button, _)) = self.sidebar_toggle()
        {
            let available = self.shell.unwrap().right() - button.right() - 6;
            title = fit(&title, usize::from(available));
            title.insert_str(0, &" ".repeat(usize::from(button.width) + 1));
        }
        title
    }

    pub fn divider(&self) -> Option<Rect> {
        let shell = self.shell?;
        let history = self.history?;
        Some(Rect::new(history.right() - 1, shell.y, 2, shell.height))
    }

    pub fn sidebar_width(total: u16, requested: u16) -> u16 {
        requested.clamp(25, total.saturating_sub(42).max(25))
    }

    pub fn new(area: Rect, focus: Focus, sidebar_hidden: bool, width: Option<u16>) -> Self {
        let footer_height = area.height.min(2);
        let content = Rect::new(area.x, area.y, area.width, area.height - footer_height);
        let bottom = content.bottom();
        let detail = Rect::new(area.x, bottom, area.width, u16::from(footer_height == 2));
        let shortcuts = Rect::new(
            area.x,
            detail.bottom(),
            area.width,
            u16::from(footer_height > 0),
        );
        let (history, shell) = if sidebar_hidden {
            (None, Some(content))
        } else if content.width >= 80 && content.height >= 8 {
            let default_width = (content.width / 10 * 3).min(42);
            let side = Self::sidebar_width(content.width, width.unwrap_or(default_width));
            (
                Some(Rect::new(content.x, content.y, side, content.height)),
                Some(Rect::new(
                    content.x + side,
                    content.y,
                    content.width - side,
                    content.height,
                )),
            )
        } else {
            match focus {
                Focus::History => (Some(content), None),
                Focus::Shell => (None, Some(content)),
            }
        };
        Self {
            history,
            shell,
            detail,
            shortcuts,
        }
    }
}

pub fn pane_body(area: Rect) -> Rect {
    Block::bordered().inner(area)
}

pub fn exit_button(area: Rect) -> Rect {
    let width = area.width.min(8);
    Rect::new(
        area.right() - width,
        area.bottom().saturating_sub(1),
        width,
        u16::from(area.height > 0),
    )
}

pub fn sidebar_button(area: Rect) -> Rect {
    let exit = exit_button(area);
    let remaining = exit.x - area.x;
    let width = if area.width >= 68 {
        SIDEBAR_BUTTON_WITH_SHORTCUT
    } else if remaining >= 4 {
        remaining.min(10)
    } else {
        0
    };
    Rect::new(exit.x - width, exit.y, width, exit.height)
}

pub fn shell_close_button(pane: Rect, title: &str) -> Option<Rect> {
    if pane.height == 0 || pane.width < 5 {
        return None;
    }
    let column = (title.width() as u16 + 3).min(pane.width - 4);
    Some(Rect::new(pane.x + column, pane.y, 3, 1))
}

pub fn terminal_name(session: &Session, index: usize) -> String {
    session
        .label
        .clone()
        .unwrap_or_else(|| format!("终端 {}", index + 1))
}

fn shell_title(app: &App) -> String {
    let Some(session) = app.active() else {
        return "PowerShell".into();
    };
    let name = session
        .label
        .clone()
        .unwrap_or_else(|| session.name.to_owned());
    if let Some((path, index)) = &app.current
        && let Some(sessions) = app.sessions.get(path)
        && sessions.len() > 1
    {
        format!("{name} {}/{}", index + 1, sessions.len())
    } else {
        name
    }
}

// Keep blank lines out of keyboard navigation and mouse targets.
fn history_lines<'a>(app: &App, rows: &'a [Row], height: u16) -> Vec<Option<&'a Row>> {
    let mut lines = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        if height >= 4
            && index > 0
            && matches!(rows[index - 1], Row::Terminal(..))
            && matches!(row, Row::Directory(_))
            && app.parent(row.path()).is_none()
        {
            lines.push(None);
        }
        lines.push(Some(row));
    }
    lines
}

pub fn history_hit(app: &App, pane: Rect, state: &ListState, position: Position) -> Option<Row> {
    let body = history_rows_area(pane_body(pane), matches!(app.modal, Some(Modal::Search(_))));
    if !body.contains(position) {
        return None;
    }
    history_lines(app, &app.visible_rows(), body.height)
        .get(state.offset() + usize::from(position.y - body.y))
        .copied()
        .flatten()
        .cloned()
}

fn history_rows_area(mut body: Rect, searching: bool) -> Rect {
    let header = if searching {
        body.height.min(1)
    } else if body.height >= 12 && body.width >= 20 {
        4 // One row above the wordmark, two below it.
    } else {
        0
    };
    body.y += header;
    body.height -= header;
    body
}

fn draw_sidebar_logo(frame: &mut Frame, body: Rect) {
    let accent = Style::default().fg(ACCENT);
    let logo = Line::from(vec![
        Span::styled("[", accent),
        Span::styled(">_", accent.bold()),
        Span::styled("]", accent),
        Span::raw("  by "),
        Span::styled("ccplayer", accent.bold()),
    ])
    .centered();
    frame.render_widget(logo, dialog_row(body, 1));
}

pub struct PathTooltip {
    pub row: u16,
    bounds: Rect,
    lines: Vec<String>,
    offset: usize,
    show_at: Instant,
}

impl PathTooltip {
    pub fn new(
        app: &App,
        area: Rect,
        history: Rect,
        list: &ListState,
        position: Position,
    ) -> Option<Self> {
        let body = pane_body(history);
        let Row::Directory(path) = history_hit(app, history, list, position)? else {
            return None;
        };
        let text = display_text(&path.to_string_lossy());
        if directory_indent(app, &path) == 0
            && text.width()
                <= history_path_width(
                    body,
                    &history_suffix(app, &path),
                    directory_handle(app, &path).width(),
                )
            || area.height < 6
        {
            return None;
        }

        let right = area.right() - history.right();
        let (x, available) = if right >= 24 {
            (history.right(), right)
        } else {
            (area.x, area.width)
        };
        let width = (text.width() + 2).clamp(6, 94).min(usize::from(available)) as u16;
        if width < 6 {
            return None;
        }
        let lines = wrap_path(&text, usize::from(width - 2));
        let bottom = area.bottom() - 2;
        let height = (lines.len() + 2).min(usize::from(bottom - area.y)) as u16;
        let y = if x == area.x {
            position.y + 1
        } else {
            position.y
        };
        let bounds = Rect::new(x, y.min(bottom - height), width, height);
        Some(Self {
            row: position.y,
            bounds,
            lines,
            offset: 0,
            show_at: Instant::now() + Duration::from_millis(350),
        })
    }

    pub fn ready(&self) -> bool {
        Instant::now() >= self.show_at
    }

    fn content_height(&self) -> usize {
        usize::from(self.bounds.height - 2)
    }

    pub fn scroll(&mut self, step: isize) {
        self.offset = self
            .offset
            .saturating_add_signed(step)
            .min(self.lines.len().saturating_sub(self.content_height()));
    }

    fn draw(&self, frame: &mut Frame) {
        // Resizing may update the frame before the resize event is read.
        if frame.area().intersection(self.bounds) != self.bounds {
            return;
        }
        let mut block = panel("完整路径", true).style(Style::default().fg(Color::White).bg(BUTTON));
        if self.lines.len() > self.content_height() {
            block = block.title_bottom(Line::from(" 滚轮翻看 "));
        }
        let body = block.inner(self.bounds);
        let lines = self
            .lines
            .iter()
            .skip(self.offset)
            .take(self.content_height())
            .map(|text| Line::raw(text.as_str()))
            .collect::<Vec<_>>();
        frame.render_widget(Clear, self.bounds);
        frame.render_widget(block, self.bounds);
        frame.render_widget(Paragraph::new(lines), body);
    }
}

fn wrap_path(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    let mut cells = 0;
    for grapheme in text.graphemes(true) {
        let used = grapheme.width();
        if cells + used > width && !line.is_empty() {
            lines.push(std::mem::take(&mut line));
            cells = 0;
        }
        line.push_str(grapheme);
        cells += used;
    }
    lines.push(line);
    lines
}

pub fn directory_indent(app: &App, path: &Path) -> u16 {
    if app.parent(path).is_some() && !matches!(app.modal, Some(Modal::Search(_))) {
        3
    } else {
        0
    }
}

fn history_suffix(app: &App, path: &Path) -> String {
    let live = app.sessions.get(path);
    let count = live.map_or(0, Vec::len);
    if count > 0 && live.is_some_and(|sessions| sessions.iter().all(Session::closing)) {
        " 关闭中".into()
    } else if !app.history.iter().any(|entry| entry == path) {
        if live.is_some_and(|sessions| sessions.iter().any(|session| session.ready)) {
            " 仅本次".into()
        } else {
            " 启动中".into()
        }
    } else if count > 1 {
        format!(" 运行中×{count}")
    } else if count == 1 {
        " 运行中".into()
    } else {
        String::new()
    }
}

fn directory_handle(app: &App, path: &Path) -> &'static str {
    if matches!(app.modal, Some(Modal::Search(_))) {
        ""
    } else if app.history.iter().any(|p| p == path) {
        DRAG_HANDLE
    } else {
        "  "
    }
}

pub fn handle_hit(app: &App, pane: Rect, path: &Path, column: u16) -> bool {
    let start = pane_body(pane).x + ROW_SELECTOR.width() as u16 + directory_indent(app, path) + 2;
    directory_handle(app, path) == DRAG_HANDLE
        && (start..start + DRAG_HANDLE.width() as u16).contains(&column)
}

fn history_path_width(body: Rect, suffix: &str, prefix_width: usize) -> usize {
    // The selection marker and the expand/collapse control each occupy two cells.
    usize::from(body.width).saturating_sub(4 + prefix_width + FOLDER_ICON.width() + suffix.width())
}

pub fn draw(
    frame: &mut Frame,
    app: &App,
    list_state: &mut ListState,
    tooltip: Option<&PathTooltip>,
) {
    let area = frame.area();
    let layout = app.layout(area);
    let search = match &app.modal {
        Some(Modal::Search(search)) => Some(search),
        _ => None,
    };
    let mut search_path = None;
    if let Some(history) = layout.history {
        let title = if search.is_some() {
            "搜索目录"
        } else if history.width >= 29 {
            concat!("最近目录 v", env!("CARGO_PKG_VERSION"))
        } else {
            "最近目录"
        };
        let panel = panel(title, app.focus == Focus::History);
        let body = panel.inner(history);
        frame.render_widget(panel, history);
        let inner = history_rows_area(body, search.is_some());
        if search.is_none() && inner.y > body.y {
            draw_sidebar_logo(frame, body);
        }
        let rows = app.visible_rows();
        let selected = if let Some(search) = search {
            if !body.is_empty() {
                let (text, col) = search.field.visible(body.width);
                let line = Rect::new(body.x, body.y, body.width, 1);
                let input = if search.field.text.is_empty() {
                    Paragraph::new("输入项目名或路径").fg(SECONDARY)
                } else {
                    Paragraph::new(text)
                };
                frame.render_widget(input, line);
                frame.set_cursor_position(Position::new(body.x + col, body.y));
            }
            let selected = search.selected_index(&rows);
            search_path = selected.map(|index| rows[index].path().clone());
            selected
        } else {
            rows.iter()
                .position(|row| Some(row) == app.selected.as_ref())
        };
        let lines = history_lines(app, &rows, inner.height);
        let selected_line =
            selected.and_then(|index| lines.iter().position(|line| *line == Some(&rows[index])));
        list_state.select(selected_line);
        if rows.is_empty() {
            let message = if search.is_some() {
                "没有匹配的目录"
            } else {
                "按 a 添加目录"
            };
            frame.render_widget(Paragraph::new(message).fg(SECONDARY), inner);
        } else {
            let items = lines.into_iter().map(|line| {
                let Some(row) = line else {
                    return ListItem::new("");
                };
                let active = app.current.as_ref().is_some_and(|(path, slot)| match row {
                    Row::Directory(dir) => {
                        if search.is_some() {
                            path == dir
                        } else {
                            !app.expanded.contains(dir)
                                && (path == dir || app.parent(path) == Some(dir))
                        }
                    }
                    Row::Terminal(dir, index) => path == dir && slot == index,
                });
                let item = match row {
                    Row::Directory(path) => {
                        let (disclosure, icon) = if search.is_some() || !app.expandable(path) {
                            ("  ", FOLDER_ICON)
                        } else if app.expanded.contains(path) {
                            ("- ", OPEN_FOLDER_ICON)
                        } else {
                            ("+ ", FOLDER_ICON)
                        };
                        let active = app
                            .current
                            .as_ref()
                            .is_some_and(|(current, _)| current == path);
                        let suffix = history_suffix(app, path);
                        let indent = directory_indent(app, path);
                        let handle = directory_handle(app, path);
                        let label = if indent > 0 {
                            path.strip_prefix(app.parent(path).unwrap()).unwrap_or(path)
                        } else {
                            path.as_path()
                        };
                        let width = history_path_width(
                            inner,
                            &suffix,
                            handle.width() + usize::from(indent),
                        );
                        let style = if active {
                            Style::default().fg(ACCENT).bold()
                        } else {
                            Style::default()
                        };
                        ListItem::new(Line::from(vec![
                            Span::raw(" ".repeat(indent.into())),
                            Span::styled(disclosure, Style::default().fg(ACCENT)),
                            Span::styled(handle, Style::default().fg(ACCENT)),
                            Span::raw(icon),
                            Span::styled(fit_path(&label.to_string_lossy(), width), style),
                            Span::styled(suffix, Style::default().fg(SECONDARY)),
                        ]))
                    }
                    Row::Terminal(path, index) => {
                        let session = &app.sessions[path][*index];
                        let marker = if active { "* " } else { "  " };
                        let indent = directory_indent(app, path);
                        let suffix = if session.closing() {
                            " 关闭中"
                        } else if !session.ready {
                            " 启动中"
                        } else {
                            ""
                        };
                        let width = usize::from(inner.width).saturating_sub(
                            ROW_SELECTOR.width()
                                + usize::from(indent)
                                + TERMINAL_INDENT.width()
                                + marker.width()
                                + TERMINAL_ICON.width()
                                + suffix.width(),
                        );
                        ListItem::new(Line::from(vec![
                            Span::raw(" ".repeat(indent.into())),
                            Span::raw(TERMINAL_INDENT),
                            Span::styled(marker, Style::default().fg(ACCENT)),
                            Span::raw(TERMINAL_ICON),
                            Span::raw(fit(&terminal_name(session, *index), width)),
                            Span::styled(suffix, Style::default().fg(SECONDARY)),
                        ]))
                    }
                };
                if active {
                    item.bg(ACTIVE_ROW).fg(Color::White).bold()
                } else {
                    item
                }
            });
            // Override all span colors together so the path and suffix share one highlight.
            let selection = if app.focus != Focus::History {
                Style::default().bold()
            } else if app
                .displayed_palette()
                .is_some_and(|palette| palette.is_light())
            {
                Style::default()
                    .bg(Color::Rgb(210, 231, 252))
                    .fg(Color::Rgb(20, 57, 94))
                    .bold()
            } else {
                Style::default()
                    .bg(Color::Rgb(46, 74, 104))
                    .fg(Color::Rgb(240, 247, 255))
                    .bold()
            };
            let list = List::new(items)
                .highlight_symbol(ROW_SELECTOR)
                .highlight_spacing(ratatui::widgets::HighlightSpacing::Always)
                .highlight_style(selection);
            frame.render_stateful_widget(list, inner, list_state);
        }
    }
    if let Some(shell) = layout.shell {
        draw_shell(
            frame,
            app,
            shell,
            layout.shell_title(app),
            tooltip.is_some(),
        );
    }
    // Keep the original pane padding and PTY coordinates on both sides.
    if let Some(divider) = layout.divider() {
        let color = if app.divider_active() {
            ACCENT
        } else {
            Color::DarkGray
        };
        let buffer = frame.buffer_mut();
        let x = divider.x;
        // Reuse the shell corners' style so the horizontal borders stay continuous.
        for (y, joint) in [(divider.y, "┬"), (divider.bottom() - 1, "┴")] {
            buffer[(x, y)].set_symbol(joint).set_fg(color);
            buffer[(x + 1, y)].set_symbol("─");
        }
        for y in divider.y + 1..divider.bottom() - 1 {
            buffer[(x, y)].set_fg(color);
            buffer[(x + 1, y)].reset();
        }
    }
    if let Some((button, label)) = layout.sidebar_toggle() {
        frame.render_widget(Paragraph::new(label).fg(ACCENT).bg(BUTTON).bold(), button);
    }

    let search_error = search
        .map(|search| search.field.error.as_str())
        .filter(|error| !error.is_empty());
    let path = match app.focus {
        Focus::History if search.is_some() => search_path.as_ref(),
        Focus::History => app.selected.as_ref().map(Row::path),
        Focus::Shell => app.current.as_ref().map(|(path, _)| path),
    };
    if let Some(status) = search_error.or(app.status.as_deref()) {
        frame.render_widget(Paragraph::new(status).fg(ERROR), layout.detail);
    } else if let Some(path) = path {
        frame.render_widget(
            Paragraph::new(fit(
                &path.to_string_lossy(),
                usize::from(layout.detail.width),
            ))
            .fg(SECONDARY),
            layout.detail,
        );
    }
    let exit = exit_button(area);
    let sidebar = sidebar_button(area);
    let hints = Rect {
        width: sidebar.x - area.x,
        ..layout.shortcuts
    };
    let shortcuts = match app.focus {
        Focus::History if search.is_some() && hints.width < 34 => "↑↓ Enter Esc",
        Focus::History if search.is_some() => "↑↓ 选择  Enter 打开  Esc 取消",
        Focus::History if hints.width < 39 => "点击/↑↓ s 子目录 / 搜索 Enter a Del F6",
        Focus::History if hints.width < 49 => "/ 搜索  Enter 打开  s 子目录  Del 删除",
        Focus::History if hints.width < 75 => "/ 搜索  Enter 打开  s 子目录  Del 删除  F6 切换",
        Focus::History => {
            "/ 搜索  Enter 打开  Shift+↑↓ 排序  n 新终端  s 子目录  Del 删除  F6 切换"
        }
        Focus::Shell if hints.width < 30 => "Ctrl+F8 菜单  F6 目录",
        Focus::Shell if hints.width < 39 => "Ctrl+F8 菜单  拖选 Ctrl+C 复制",
        Focus::Shell if hints.width < 61 => "Ctrl+F8 菜单  拖选 Ctrl+C 复制  F6 目录",
        Focus::Shell if hints.width < 70 => {
            "Ctrl+F8 菜单  拖选 Ctrl+C 复制  F6 目录  滚轮/Shift+PgUp 回看"
        }
        Focus::Shell if hints.width < 81 => {
            "Ctrl+F8 菜单  拖选 Ctrl+C 复制  F6 目录  滚轮/Shift+PgUp 回看  F2 命名"
        }
        Focus::Shell => {
            "Ctrl+F8 菜单  拖选 Ctrl+C 复制  F6 目录  滚轮/Shift+PgUp 回看  F2 命名  exit 关闭"
        }
    };
    let mut shortcuts = if search.is_none() && shortcuts.width() + 9 <= usize::from(hints.width) {
        format!("{shortcuts}  F9 主题")
    } else {
        shortcuts.to_owned()
    };
    let wheel_hint = "  Ctrl/Alt+滚轮 1/5行";
    if app.focus == Focus::Shell
        && shortcuts.width() + wheel_hint.width() <= usize::from(hints.width)
        && app
            .active()
            .is_some_and(|session| session.screen(|screen| !screen.alternate_screen()))
    {
        shortcuts.push_str(wheel_hint);
    }
    frame.render_widget(Paragraph::new(shortcuts).fg(SECONDARY), hints);
    let sidebar_label = match (sidebar.width, layout.history.is_some()) {
        (SIDEBAR_BUTTON_WITH_SHORTCUT, true) => " Ctrl+F6 隐藏目录 ",
        (SIDEBAR_BUTTON_WITH_SHORTCUT, false) => " Ctrl+F6 显示目录 ",
        (10, true) => " 隐藏目录 ",
        (10, false) => " 显示目录 ",
        _ => "目录",
    };
    frame.render_widget(Paragraph::new(sidebar_label).fg(ACCENT).bg(BUTTON), sidebar);
    let label = if app.focus == Focus::History && exit.width == 8 {
        " q 退出 "
    } else {
        " 退出 "
    };
    frame.render_widget(Paragraph::new(label).fg(Color::White).bg(BUTTON), exit);

    if let Some(modal) = &app.modal {
        draw_modal(frame, modal, app.running_session_count());
    } else if let Some(tooltip) = tooltip {
        tooltip.draw(frame);
    }
}

fn draw_shell(frame: &mut Frame, app: &App, pane: Rect, label: String, tooltip_shown: bool) {
    let active = app.active();
    let focused = app.focus == Focus::Shell;
    let button = active.and_then(|_| shell_close_button(pane, &label));
    let title = button.map_or_else(
        || label.clone(),
        |button| fit(&label, usize::from((button.x - pane.x).saturating_sub(3))),
    );
    let mut panel = panel(&title, focused);
    let scrollback = active.map_or(0, |session| session.screen(|screen| screen.scrollback()));
    if scrollback > 0 {
        panel = panel.title_bottom(Line::styled(
            format!(" 回看 {scrollback} 行，滚轮向下或输入返回最新 "),
            Style::default().fg(SECONDARY),
        ));
    }
    let area = panel.inner(pane);
    frame.render_widget(panel, pane);
    if let Some(button) = button {
        frame.render_widget(
            Paragraph::new("[X]").fg(Color::White).bg(BUTTON).bold(),
            button,
        );
    }
    let Some(session) = active else {
        let hint = if app.sidebar_hidden {
            "按 Ctrl+F6 显示目录"
        } else {
            "选择目录后按 Enter 打开"
        };
        frame.render_widget(Paragraph::new(hint).fg(SECONDARY), area);
        return;
    };
    if !session.ready {
        frame.render_widget(Paragraph::new("正在启动 PowerShell…").fg(SECONDARY), area);
        return;
    }
    if area.is_empty() {
        return;
    }
    session.screen(|screen| {
        let selection = app
            .shell_selection
            .as_ref()
            .and_then(|selection| selection.cells(screen, area));
        frame.render_widget(
            ShellScreen {
                screen,
                selection,
                links: !tooltip_shown && app.modal.is_none(),
            },
            area,
        );
        if focused
            && !tooltip_shown
            && app.modal.is_none()
            && !screen.hide_cursor()
            && screen.scrollback() == 0
        {
            let (row, col) = screen.cursor_position();
            if row < area.height && col < area.width {
                frame.set_cursor_position(Position::new(area.x + col, area.y + row));
            }
        }
    });
}

struct ShellScreen<'a> {
    screen: &'a vt100::Screen,
    links: bool,
    selection: Option<RangeInclusive<(u16, u16)>>,
}

impl Widget for ShellScreen<'_> {
    fn render(self, area: Rect, buffer: &mut Buffer) {
        for y in 0..area.height {
            for x in 0..area.width {
                let Some(source) = self.screen.cell(y, x) else {
                    continue;
                };
                let selected = self
                    .selection
                    .as_ref()
                    .is_some_and(|cells| cells.contains(&(y, x)));
                let target = &mut buffer[(area.x + x, area.y + y)];
                if source.has_contents() && !(source.is_wide() && x + 1 == area.width) {
                    target.set_symbol(source.contents());
                }
                let mut style = Style::default()
                    .fg(shell_color(source.fgcolor()))
                    .bg(shell_color(source.bgcolor()));
                for (enabled, modifier) in [
                    (source.bold(), Modifier::BOLD),
                    (source.dim(), Modifier::DIM),
                    (source.italic(), Modifier::ITALIC),
                    (source.underline(), Modifier::UNDERLINED),
                    (source.inverse() ^ selected, Modifier::REVERSED),
                ] {
                    if enabled {
                        style = style.add_modifier(modifier);
                    }
                }
                target.set_style(style);
            }
        }
        if self.links {
            link_wrapped_urls(self.screen, area, buffer);
        }
    }
}

// The outer terminal sees the pane borders as hard line breaks. Give each
// visible fragment the same OSC 8 target, without changing the PTY contents.
fn link_wrapped_urls(screen: &vt100::Screen, area: Rect, buffer: &mut Buffer) {
    let web_address = |buffer: &Buffer, x: u16, y: u16| {
        ["https://", "http://"].iter().any(|prefix| {
            usize::from(area.right() - x) >= prefix.len()
                && prefix
                    .bytes()
                    .enumerate()
                    .all(|(i, b)| buffer[(x + i as u16, y)].symbol().as_bytes() == [b])
        })
    };
    for y in area.y..area.bottom() {
        for x in area.x..area.right() {
            let cell = &buffer[(x, y)];
            if cell.symbol() != "h"
                || cell.diff_option == CellDiffOption::Skip
                || !web_address(buffer, x, y)
            {
                continue;
            }
            let mut url = String::new();
            let mut parts = Vec::new();
            let mut start = x;
            for row in y..area.bottom() {
                let mut end = start;
                while end < area.right() {
                    let ch = buffer[(end, row)].symbol();
                    if ch.len() != 1
                        || !ch.as_bytes()[0].is_ascii_graphic()
                        || matches!(ch, "\"" | "<" | ">" | "\\")
                    {
                        break;
                    }
                    url.push_str(ch);
                    end += 1;
                }
                if end == start {
                    break;
                }
                // A manually wrapped continuation occupies a line by itself.
                // Don't absorb an instruction such as “Ctrl+click to open”.
                if row != y
                    && start == x
                    && start != area.x
                    && (end..area.right()).any(|col| buffer[(col, row)].symbol() != " ")
                {
                    url.truncate(url.len() - usize::from(end - start));
                    break;
                }
                parts.push((row, start, end));
                if row + 1 == area.bottom() || url.len() > 8192 {
                    break;
                }
                if end == area.right() && screen.row_wrapped(row - area.y) {
                    start = area.x;
                } else if x == area.x + 1
                    && end == area.right() - 1
                    && buffer[(area.x, row)].symbol() == " "
                    && buffer[(end, row)].symbol() == " "
                    && buffer[(area.x, row + 1)].symbol() == " "
                    && buffer[(x, row + 1)].fg == buffer[(x, y)].fg
                    && !web_address(buffer, x, row + 1)
                {
                    // TUI login dialogs explicitly wrap with one cell of padding.
                    start = x;
                } else {
                    break;
                }
            }
            if parts.len() < 2 || url.len() > 8192 {
                continue;
            }
            for (row, left, right) in parts {
                render_link(buffer, row, left, right, &url);
            }
        }
    }
}

// Keep a styled run atomic so differential redraws never emit an opening
// escape without its matching close (or vice versa).
fn render_link(buffer: &mut Buffer, row: u16, mut left: u16, right: u16, url: &str) {
    while left < right {
        let mut end = left + 1;
        while end < right && buffer[(end, row)].style() == buffer[(left, row)].style() {
            end += 1;
        }
        let label: String = (left..end).map(|col| buffer[(col, row)].symbol()).collect();
        let symbol = format!("\x1b]8;;{url}\x1b\\{label}\x1b]8;;\x1b\\");
        buffer[(left, row)]
            .set_symbol(&symbol)
            .set_diff_option(CellDiffOption::ForcedWidth(
                (end - left).try_into().unwrap(),
            ));
        for col in left + 1..end {
            buffer[(col, row)].set_diff_option(CellDiffOption::Skip);
        }
        left = end;
    }
}

fn shell_color(color: vt100::Color) -> Color {
    match color {
        vt100::Color::Default => Color::Reset,
        vt100::Color::Idx(index) => Color::Indexed(index),
        vt100::Color::Rgb(red, green, blue) => Color::Rgb(red, green, blue),
    }
}

fn draw_modal(frame: &mut Frame, modal: &Modal, running: usize) {
    let area = frame.area();
    let (rect, title) = match modal {
        Modal::Themes(themes) => (
            centered(area, 46, themes.names.len().min(14) as u16 + 4),
            "主题设置",
        ),
        Modal::Subdirs(_) => (centered(area, 68, 16), "在子目录新建终端"),
        Modal::Path(_) => (centered(area, 72, 7), "添加目录"),
        Modal::Rename(_) => (centered(area, 50, 7), "命名终端"),
        Modal::Search(_) => return,
        Modal::Quit(_) => (quit_dialog(area), "退出程序"),
        Modal::Session(_) => (session_dialog(area), "PowerShell"),
    };
    let block = panel(title, true);
    let body = block.inner(rect);
    frame.render_widget(Clear, rect);
    frame.render_widget(block, rect);
    if body.is_empty() {
        return;
    }
    match modal {
        Modal::Themes(themes) => {
            let items = themes.names.iter().enumerate().map(|(index, name)| {
                let marker = if index == themes.saved { "●" } else { " " };
                let label = if index == 0 {
                    "跟随 PowerShell 默认配色"
                } else {
                    name
                };
                ListItem::new(format!(" {marker} {label}"))
            });
            let list = List::new(items)
                .highlight_style(Style::default().bg(ACTIVE_ROW).fg(Color::White).bold());
            let mut state = ListState::default().with_selected(Some(themes.selected));
            let mut rows = body;
            if body.height >= 4 {
                rows.height -= 2;
                frame.render_widget(
                    Paragraph::new(" ↑↓ 预览  Enter 应用并保存  Esc 恢复").fg(SECONDARY),
                    Rect::new(body.x, body.bottom() - 1, body.width, 1),
                );
            }
            frame.render_stateful_widget(list, rows, &mut state);
        }
        Modal::Subdirs(picker) => {
            let width = usize::from(body.width);
            frame.render_widget(
                Paragraph::new(fit_path(&picker.folder.to_string_lossy(), width)).fg(ACCENT),
                dialog_row(body, 0),
            );
            if body.height < 2 {
                return;
            }
            let (text, col) = picker.field.visible(body.width);
            let input = if text.is_empty() {
                "输入名称筛选子目录"
            } else {
                text
            };
            frame.render_widget(Paragraph::new(input), dialog_row(body, 1));
            frame.set_cursor_position(Position::new(body.x + col, body.y + 1));
            if body.height < 4 {
                return;
            }
            let rows = Rect::new(body.x, body.y + 2, body.width, body.height - 3);
            let mut items = picker
                .matches()
                .map(|path| {
                    ListItem::new(format!(
                        "  {}",
                        fit(
                            &path.file_name().unwrap().to_string_lossy(),
                            width.saturating_sub(2)
                        )
                    ))
                })
                .peekable();
            if items.peek().is_none() {
                frame.render_widget(Paragraph::new("没有匹配的子目录"), rows);
            } else {
                let list = List::new(items)
                    .highlight_style(Style::default().bg(ACTIVE_ROW).fg(Color::White).bold());
                let mut state = ListState::default().with_selected(Some(picker.selected));
                frame.render_stateful_widget(list, rows, &mut state);
            }
            let hint = if picker.field.error.is_empty() {
                Paragraph::new("↑↓ 选择  → 进入  ← 返回  Enter 新建终端  Esc 取消")
            } else {
                Paragraph::new(picker.field.error.as_str()).fg(ERROR)
            };
            frame.render_widget(hint, dialog_row(body, body.height - 1));
        }
        Modal::Path(field) | Modal::Rename(field) => {
            let (text, col) = field.visible(body.width);
            let line = Rect::new(body.x, body.y, body.width, 1);
            frame.render_widget(Paragraph::new(text), line);
            frame.set_cursor_position(Position::new(body.x + col, body.y));
            if body.height >= 2 {
                let hint = if !field.error.is_empty() {
                    field.error.as_str()
                } else if matches!(modal, Modal::Path(_)) {
                    "Enter 打开  Esc 取消  Ctrl+V 粘贴"
                } else {
                    "Enter 确认  Esc 取消  留空恢复默认"
                };
                let color = if field.error.is_empty() {
                    SECONDARY
                } else {
                    ERROR
                };
                frame.render_widget(
                    Paragraph::new(hint).fg(color).wrap(Wrap { trim: false }),
                    Rect::new(body.x, body.y + 1, body.width, body.height - 1),
                );
            }
        }
        Modal::Search(_) => {}
        Modal::Quit(selected) => {
            let prompt = if running == 0 {
                "会话已全部结束。关闭程序？".into()
            } else {
                format!("关闭程序会结束 {running} 个 PowerShell 会话。")
            };
            frame.render_widget(Paragraph::new(prompt), dialog_row(body, 0));
            for (action, button) in quit_buttons(area) {
                let label = match action {
                    QuitAction::Close => "关闭",
                    QuitAction::Cancel => "取消",
                };
                draw_dialog_button(frame, button, label, *selected == action);
            }
            frame.render_widget(
                Paragraph::new("↑↓ 选择  Enter 确认  Esc 取消").fg(SECONDARY),
                dialog_row(body, 3),
            );
        }
        Modal::Session(selected) => {
            frame.render_widget(
                Paragraph::new("确定关闭当前会话？"),
                Rect { height: 1, ..body },
            );
            for (action, button) in session_buttons(area) {
                let label = match action {
                    SessionAction::Close => "关闭",
                    SessionAction::Cancel => "取消",
                    SessionAction::Minimize => "最小化",
                };
                draw_dialog_button(frame, button, label, action == *selected);
            }
            if body.height > 4 {
                frame.render_widget(
                    Paragraph::new("↑↓ 选择  Enter 确认  Esc 取消").fg(SECONDARY),
                    Rect::new(body.x, body.y + 4, body.width, 1),
                );
            }
        }
    }
}

fn draw_dialog_button(frame: &mut Frame, button: Rect, label: &str, focused: bool) {
    let marker = if focused { "> " } else { "  " };
    let style = if focused {
        Style::default().fg(Color::Black).bg(ACCENT).bold()
    } else {
        Style::default().fg(Color::White).bg(BUTTON)
    };
    frame.render_widget(
        Paragraph::new(format!("{marker}{label}")).style(style),
        button,
    );
}

fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width);
    let height = height.min(area.height);
    Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    )
}

fn session_dialog(area: Rect) -> Rect {
    centered(area, 44, 8)
}

fn quit_dialog(area: Rect) -> Rect {
    centered(area, 50, 7)
}

pub fn quit_buttons(area: Rect) -> [(QuitAction, Rect); 2] {
    let body = pane_body(quit_dialog(area));
    [
        (QuitAction::Close, dialog_row(body, 1)),
        (QuitAction::Cancel, dialog_row(body, 2)),
    ]
}

pub fn session_buttons(area: Rect) -> [(SessionAction, Rect); 3] {
    let body = pane_body(session_dialog(area));
    SessionAction::ALL.map(|action| (action, dialog_row(body, action as u16 + 1)))
}

fn dialog_row(body: Rect, row: u16) -> Rect {
    Rect::new(
        body.x,
        body.y + row.min(body.height),
        body.width,
        u16::from(row < body.height),
    )
}

fn panel(title: &str, focused: bool) -> Block<'_> {
    let style = if focused {
        Style::default().fg(ACCENT).bold()
    } else {
        Style::default().fg(SECONDARY)
    };
    Block::default()
        .borders(Borders::ALL)
        .title(Line::styled(format!(" {title} "), style))
        .border_style(style)
}

fn display_text(text: &str) -> String {
    text.chars()
        .map(|ch| if ch.is_control() { '�' } else { ch })
        .collect()
}

fn fit_path(text: &str, width: usize) -> String {
    if text.width() <= width || text.as_bytes().get(1) != Some(&b':') {
        return fit(text, width);
    }
    let mut separators = text.match_indices(['\\', '/']);
    let Some((2, _)) = separators.next() else {
        return fit(text, width);
    };
    let end = separators.next().map_or(3, |(i, _)| i + 1);
    for prefix in [&text[..end], &text[..3]] {
        if prefix.width() + 2 <= width {
            let tail = fit(&text[prefix.len()..], width - prefix.width());
            // Drop a partial intermediate folder, but keep a long file name's ending.
            if let Some(index) = tail.find(['\\', '/']) {
                return format!("{}…{}", display_text(prefix), &tail[index..]);
            }
            return format!("{}{tail}", display_text(prefix));
        }
    }
    fit(text, width)
}

fn fit(text: &str, width: usize) -> String {
    let text = display_text(text);
    if text.width() <= width {
        return text;
    }
    if width == 0 {
        return String::new();
    }
    let mut remaining = width - 1;
    let mut start = text.len();
    for (index, grapheme) in text.grapheme_indices(true).rev() {
        let cells = grapheme.width();
        if cells > remaining {
            break;
        }
        remaining -= cells;
        start = index;
    }
    format!("…{}", &text[start..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrapped_login_link_targets_the_full_url_on_every_row() {
        use std::num::NonZeroU16;
        let url = "https://example.test/login?next=https%3A%2F%2Flocalhost&state=abc&challenge=abc_0123-xyz";
        let mut parser =
            vt100::Parser::new(NonZeroU16::new(6).unwrap(), NonZeroU16::new(34).unwrap(), 0);
        let mut input = String::from("\x1b[?1049h\x1b[33m");
        for chunk in url.as_bytes().chunks(32) {
            input.push_str(&format!(" {}\r\n", std::str::from_utf8(chunk).unwrap()));
        }
        input.push_str("\x1b[0m Ctrl+click to open");
        parser.process(input.as_bytes());
        let area = Rect::new(20, 1, 34, 6);
        let mut buffer = Buffer::empty(Rect::new(0, 0, 60, 8));
        ShellScreen {
            screen: parser.screen(),
            selection: None,
            links: true,
        }
        .render(area, &mut buffer);
        use ratatui::backend::{Backend, CrosstermBackend};
        let mut output = Vec::new();
        CrosstermBackend::new(&mut output)
            .draw(Buffer::empty(buffer.area).diff(&buffer).into_iter())
            .unwrap();
        let output = String::from_utf8(output).unwrap();
        for chunk in url.as_bytes().chunks(32) {
            let label = std::str::from_utf8(chunk).unwrap();
            assert!(output.contains(&format!("\x1b]8;;{url}\x1b\\{label}\x1b]8;;\x1b\\")));
        }
        assert_eq!(buffer[(21, 4)].symbol(), "C");
    }

    #[test]
    fn wrapped_login_link_preserves_selection_and_stops_at_hard_break() {
        use std::num::NonZeroU16;
        let url = "https://example.test/abc?x=1&y=2";
        let mut parser =
            vt100::Parser::new(NonZeroU16::new(4).unwrap(), NonZeroU16::new(16).unwrap(), 0);
        parser.process(format!("{url}\r\nnext-line").as_bytes());
        let area = Rect::new(0, 0, 16, 4);
        let mut buffer = Buffer::empty(area);
        ShellScreen {
            screen: parser.screen(),
            selection: Some((0, 5)..=(1, 6)),
            links: true,
        }
        .render(area, &mut buffer);
        for pos in [(0, 0), (5, 0), (0, 1), (7, 1)] {
            assert!(
                buffer[pos]
                    .symbol()
                    .starts_with(&format!("\x1b]8;;{url}\x1b\\"))
            );
        }
        assert!(buffer[(5, 0)].modifier.contains(Modifier::REVERSED));
        assert_eq!(buffer[(0, 2)].symbol(), "n");
    }

    #[test]
    fn sidebar_keeps_drive_first_folder_and_tail() {
        let path = r"C:\Users\ccplayer\AppData\Local\Temp\file.png";
        assert_eq!(fit_path(path, 80), path);
        assert_eq!(fit_path(path, 25), r"C:\Users\…\Temp\file.png");
        assert_eq!(fit_path(path, 16), r"C:\Users\…le.png");
        assert_eq!(fit_path(r"D:\代码\项目\服务\api", 14), r"D:\代码\…\api");
        for width in 0..40 {
            assert!(fit_path(path, width).width() <= width);
        }
    }
}
