use crossterm::event::{
    KeyCode, KeyEvent, KeyModifiers as Mod, MouseButton, MouseEvent, MouseEventKind,
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;
use vt100::{MouseProtocolEncoding as Encoding, MouseProtocolMode as Mode};

pub fn shell_key(key: KeyEvent, application_cursor: bool, pi: bool) -> Vec<u8> {
    // Legacy control bytes lose Shift. Only use CSI u for known fullscreen Pi shortcuts.
    if pi && key.modifiers == Mod::SHIFT && key.code == KeyCode::Enter {
        return b"\x1b[13;2u".to_vec();
    }
    if pi
        && key.modifiers == (Mod::CONTROL | Mod::SHIFT)
        && let KeyCode::Char(ch) = key.code
        && matches!(ch.to_ascii_lowercase(), 'g' | 'o' | 'z')
    {
        return format!("\x1b[{};6u", ch.to_ascii_lowercase() as u32).into_bytes();
    }
    let shift = key.modifiers.contains(Mod::SHIFT);
    let alt = key.modifiers.contains(Mod::ALT);
    let ctrl = key.modifiers.contains(Mod::CONTROL);
    let modifier = 1 + u8::from(shift) + 2 * u8::from(alt) + 4 * u8::from(ctrl);
    let navigation = match key.code {
        KeyCode::Up => Some('A'),
        KeyCode::Down => Some('B'),
        KeyCode::Right => Some('C'),
        KeyCode::Left => Some('D'),
        KeyCode::End => Some('F'),
        KeyCode::Home => Some('H'),
        _ => None,
    };
    if let Some(suffix) = navigation {
        return if modifier > 1 {
            format!("\x1b[1;{modifier}{suffix}").into_bytes()
        } else if application_cursor {
            format!("\x1bO{suffix}").into_bytes()
        } else {
            format!("\x1b[{suffix}").into_bytes()
        };
    }
    if let KeyCode::F(number @ 1..=4) = key.code {
        let suffix = char::from(b'P' + number - 1);
        return if modifier > 1 {
            format!("\x1b[1;{modifier}{suffix}").into_bytes()
        } else {
            format!("\x1bO{suffix}").into_bytes()
        };
    }
    let tilde = match key.code {
        KeyCode::Insert => Some(2),
        KeyCode::Delete => Some(3),
        KeyCode::PageUp => Some(5),
        KeyCode::PageDown => Some(6),
        KeyCode::F(n @ 5..=12) => Some([15, 17, 18, 19, 20, 21, 23, 24][usize::from(n - 5)]),
        _ => None,
    };
    if let Some(code) = tilde {
        return if modifier > 1 {
            format!("\x1b[{code};{modifier}~").into_bytes()
        } else {
            format!("\x1b[{code}~").into_bytes()
        };
    }
    if key.code == KeyCode::BackTab || key.code == KeyCode::Tab && shift {
        return b"\x1b[Z".to_vec();
    }

    let mut bytes = Vec::with_capacity(5);
    // Windows can report AltGr text with Ctrl and Alt both set.
    if alt && !ctrl {
        bytes.push(0x1b);
    }
    match key.code {
        KeyCode::Enter => bytes.push(b'\r'),
        KeyCode::Esc => bytes.push(0x1b),
        KeyCode::Tab => bytes.push(b'\t'),
        KeyCode::Backspace => bytes.push(if ctrl { 0x08 } else { 0x7f }),
        KeyCode::Null => bytes.push(0),
        KeyCode::Char(ch) if ctrl && !alt => match ch.to_ascii_uppercase() {
            ' ' | '@' | '2' => bytes.push(0),
            ch @ 'A'..='_' => bytes.push(ch as u8 & 0x1f),
            '?' | '8' => bytes.push(0x7f),
            _ => return Vec::new(),
        },
        KeyCode::Char(ch) => bytes.extend(ch.encode_utf8(&mut [0; 4]).as_bytes()),
        _ => return Vec::new(),
    }
    bytes
}

#[test]
fn only_fullscreen_pi_gets_distinct_shift_shortcuts() {
    for (code, modifiers, legacy, extended) in [
        (KeyCode::Enter, Mod::NONE, "\r", "\x1b[13;2u"),
        (KeyCode::Char('Z'), Mod::CONTROL, "\x1a", "\x1b[122;6u"),
        (KeyCode::Char('g'), Mod::CONTROL, "\x07", "\x1b[103;6u"),
        (KeyCode::Char('O'), Mod::CONTROL, "\x0f", "\x1b[111;6u"),
    ] {
        let shifted = KeyEvent::new(code, modifiers | Mod::SHIFT);
        assert_eq!(shell_key(shifted, false, true), extended.as_bytes());
        assert_eq!(shell_key(shifted, false, false), legacy.as_bytes());
        assert_eq!(
            shell_key(KeyEvent::new(code, modifiers), false, true),
            legacy.as_bytes()
        );
    }
}

pub fn shell_mouse(
    mouse: MouseEvent,
    screen: &vt100::Screen,
    mode: Mode,
    encoding: Encoding,
) -> Option<Vec<u8>> {
    let (rows, cols) = screen.size();
    if mode == Mode::None
        || screen.scrollback() != 0
        || mouse.row >= rows.get()
        || mouse.column >= cols.get()
    {
        return None;
    }
    let button_code = |button| match button {
        MouseButton::Left => 0,
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
    };
    use MouseEventKind::*;
    let (code, suffix) = match mouse.kind {
        Down(button) => (button_code(button), 'M'),
        Up(button) if mode != Mode::Press => {
            if encoding == Encoding::Sgr {
                (button_code(button), 'm')
            } else {
                (3, 'M')
            }
        }
        Drag(button) if matches!(mode, Mode::ButtonMotion | Mode::AnyMotion) => {
            (32 + button_code(button), 'M')
        }
        Moved if mode == Mode::AnyMotion => (35, 'M'),
        ScrollUp => (64, 'M'),
        ScrollDown => (65, 'M'),
        ScrollLeft => (66, 'M'),
        ScrollRight => (67, 'M'),
        _ => return None,
    };
    let code = code
        | (u8::from(mouse.modifiers.contains(Mod::SHIFT)) << 2)
        | (u8::from(mouse.modifiers.contains(Mod::ALT)) << 3)
        | (u8::from(mouse.modifiers.contains(Mod::CONTROL)) << 4);
    let col = u32::from(mouse.column) + 1;
    let row = u32::from(mouse.row) + 1;
    match encoding {
        Encoding::Sgr => Some(format!("\x1b[<{code};{col};{row}{suffix}").into_bytes()),
        Encoding::Default if col <= 223 && row <= 223 => Some(vec![
            b'\x1b',
            b'[',
            b'M',
            code + 32,
            (col + 32) as u8,
            (row + 32) as u8,
        ]),
        Encoding::Utf8 if col <= 2015 && row <= 2015 => {
            let mut bytes = b"\x1b[M".to_vec();
            for value in [u32::from(code), col, row] {
                bytes.extend(
                    char::from_u32(value + 32)?
                        .encode_utf8(&mut [0; 4])
                        .as_bytes(),
                );
            }
            Some(bytes)
        }
        _ => None,
    }
}

#[derive(Default)]
pub struct PathInput {
    pub text: String,
    pub error: String,
    cursor: usize,
}

impl PathInput {
    fn previous(&self) -> usize {
        self.text
            .grapheme_indices(true)
            .map(|(i, _)| i)
            .take_while(|i| *i < self.cursor)
            .last()
            .unwrap_or(0)
    }

    fn next(&self) -> usize {
        self.text
            .grapheme_indices(true)
            .map(|(i, _)| i)
            .find(|i| *i > self.cursor)
            .unwrap_or(self.text.len())
    }

    pub fn edit(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Left => self.cursor = self.previous(),
            KeyCode::Right => self.cursor = self.next(),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = self.text.len(),
            KeyCode::Backspace => {
                let previous = self.previous();
                self.text.replace_range(previous..self.cursor, "");
                self.cursor = previous;
            }
            KeyCode::Delete => self.text.replace_range(self.cursor..self.next(), ""),
            KeyCode::Char('v' | 'V')
                if key.modifiers.contains(Mod::CONTROL) && !key.modifiers.contains(Mod::ALT) =>
            {
                match arboard::Clipboard::new().and_then(|mut clipboard| clipboard.get_text()) {
                    Ok(text) => self.insert(&text),
                    Err(error) => self.error = format!("无法粘贴 {error}"),
                }
            }
            KeyCode::Char(ch)
                if !key.modifiers.contains(Mod::CONTROL) || key.modifiers.contains(Mod::ALT) =>
            {
                self.insert(ch.encode_utf8(&mut [0; 4]));
            }
            _ => {}
        }
    }

    pub fn insert(&mut self, text: &str) {
        if text.chars().any(char::is_control) {
            self.error = "请输入单行内容".into();
            return;
        }
        self.text.insert_str(self.cursor, text);
        self.cursor += text.len();
        self.error.clear();
    }

    pub fn value(&self) -> &str {
        self.text
            .strip_prefix('"')
            .and_then(|text| text.strip_suffix('"'))
            .unwrap_or(&self.text)
    }

    pub fn visible(&self, width: u16) -> (&str, u16) {
        let before = &self.text[..self.cursor];
        let mut used = 0;
        let mut start = self.cursor;
        for (index, grapheme) in before.grapheme_indices(true).rev() {
            used += grapheme.width();
            if used >= usize::from(width) {
                break;
            }
            start = index;
        }
        (&self.text[start..], before[start..].width() as u16)
    }
}
