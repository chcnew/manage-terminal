use ratatui::{
    Frame,
    layout::{Position, Rect},
    style::{Color, Modifier, Style, Stylize},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap},
};
use tui_term::widget::{Cursor, PseudoTerminal};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::app::{App, Focus, Modal};

const ACCENT: Color = Color::LightCyan;
const SECONDARY: Color = Color::Gray;
const ERROR: Color = Color::LightYellow;

pub struct Layout {
    pub history: Option<Rect>,
    pub shell: Option<Rect>,
    detail: Rect,
    shortcuts: Rect,
}

impl Layout {
    pub fn new(area: Rect, focus: Focus) -> Self {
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
        let (history, shell) = if content.width >= 80 && content.height >= 8 {
            let side = (content.width / 10 * 3).clamp(25, 42);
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

pub fn shell_body(area: Rect) -> Rect {
    Block::bordered().inner(area)
}

pub fn draw(frame: &mut Frame, app: &App, list_state: &mut ListState) {
    let area = frame.area();
    let layout = Layout::new(area, app.focus);
    if let Some(history) = layout.history {
        let panel = panel("最近目录", app.focus == Focus::History);
        let inner = panel.inner(history);
        frame.render_widget(panel, history);
        let rows = app.rows();
        if rows.is_empty() {
            frame.render_widget(Paragraph::new("按 a 添加目录").fg(SECONDARY), inner);
        } else {
            let selected = rows
                .iter()
                .position(|path| Some(*path) == app.selected.as_ref());
            list_state.select(selected);
            let items = rows.into_iter().map(|path| {
                let active = Some(path) == app.current.as_ref();
                let live = app.sessions.get(path);
                let suffix = if !app.history.contains(path) {
                    if live.is_some_and(|session| session.ready) {
                        " 仅本次"
                    } else {
                        " 启动中"
                    }
                } else if live.is_some() {
                    " 运行中"
                } else {
                    ""
                };
                let prefix = if active { "* " } else { "  " };
                let width =
                    usize::from(inner.width).saturating_sub(2 + prefix.width() + suffix.width());
                ListItem::new(Line::from(vec![
                    Span::styled(prefix, Style::default().fg(ACCENT)),
                    Span::raw(fit(&path.to_string_lossy(), width)),
                    Span::styled(suffix, Style::default().fg(SECONDARY)),
                ]))
            });
            let list = List::new(items)
                .highlight_symbol("> ")
                .highlight_spacing(ratatui::widgets::HighlightSpacing::Always)
                .highlight_style(
                    Style::default().add_modifier(if app.focus == Focus::History {
                        Modifier::REVERSED
                    } else {
                        Modifier::BOLD
                    }),
                );
            frame.render_stateful_widget(list, inner, list_state);
        }
    }
    if let Some(shell) = layout.shell {
        draw_shell(frame, app, shell);
    }

    if let Some(status) = &app.status {
        frame.render_widget(Paragraph::new(status.as_str()).fg(ERROR), layout.detail);
    } else {
        let path = match app.focus {
            Focus::History => app.selected.as_ref(),
            Focus::Shell => app.current.as_ref(),
        };
        if let Some(path) = path {
            frame.render_widget(
                Paragraph::new(fit(
                    &path.to_string_lossy(),
                    usize::from(layout.detail.width),
                ))
                .fg(SECONDARY),
                layout.detail,
            );
        }
    }
    let shortcuts = match (app.focus, area.width < 60) {
        (Focus::History, true) => "↑↓ Enter a Del F6 q",
        (Focus::History, false) => "↑↓ 选择  Enter 打开  a 添加  Del 删除  F6 切换  q 退出",
        (Focus::Shell, true) => "F6 目录  Shift+PgUp/PgDn",
        (Focus::Shell, false) => "F6 目录  Shift+PgUp/PgDn 翻页  exit 关闭会话",
    };
    frame.render_widget(Paragraph::new(shortcuts).fg(SECONDARY), layout.shortcuts);

    if let Some(modal) = &app.modal {
        draw_modal(frame, modal);
    }
}

fn draw_shell(frame: &mut Frame, app: &App, pane: Rect) {
    let active = app.active();
    let focused = app.focus == Focus::Shell;
    let panel = panel(active.map_or("PowerShell", |session| session.name), focused);
    let area = panel.inner(pane);
    frame.render_widget(panel, pane);
    let Some(session) = active else {
        frame.render_widget(
            Paragraph::new("选择目录后按 Enter 打开").fg(SECONDARY),
            area,
        );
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
        frame.render_widget(
            PseudoTerminal::new(screen).cursor(Cursor::default().visibility(false)),
            area,
        );
        if focused && app.modal.is_none() && !screen.hide_cursor() && screen.scrollback() == 0 {
            let (row, col) = screen.cursor_position();
            if row < area.height && col < area.width {
                frame.set_cursor_position(Position::new(area.x + col, area.y + row));
            }
        }
    });
}

fn draw_modal(frame: &mut Frame, modal: &Modal) {
    let area = frame.area();
    let height = area.height.min(7);
    let width = area.width.min(72);
    let rect = Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    );
    let title = match modal {
        Modal::Path(_) => "添加目录",
        Modal::Quit => "退出",
    };
    let block = panel(title, true);
    let body = block.inner(rect);
    frame.render_widget(Clear, rect);
    frame.render_widget(block, rect);
    if body.is_empty() {
        return;
    }
    match modal {
        Modal::Path(field) => {
            let (text, col) = field.visible(body.width);
            let line = Rect::new(body.x, body.y, body.width, 1);
            frame.render_widget(Paragraph::new(text), line);
            frame.set_cursor_position(Position::new(body.x + col, body.y));
            if body.height >= 2 {
                let hint = if field.error.is_empty() {
                    "Enter 打开  Esc 取消  Ctrl+V 粘贴"
                } else {
                    &field.error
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
        Modal::Quit => frame.render_widget(
            Paragraph::new("关闭所有 PowerShell 会话并退出？\nEnter 确认  Esc 取消")
                .wrap(Wrap { trim: false }),
            body,
        ),
    }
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

fn fit(text: &str, width: usize) -> String {
    let text: String = text
        .chars()
        .map(|ch| if ch.is_control() { '�' } else { ch })
        .collect();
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
