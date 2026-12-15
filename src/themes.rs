use std::{env, fs, path::PathBuf};

use anyhow::{Context, Result};
use ratatui::{buffer::Buffer, style::Color};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use tempfile::NamedTempFile;

// Windows Terminal defaults.json, in foreground, background, ANSI 0..15 order.
const KEYS: [&str; 18] = [
    "foreground",
    "background",
    "black",
    "red",
    "green",
    "yellow",
    "blue",
    "purple",
    "cyan",
    "white",
    "brightBlack",
    "brightRed",
    "brightGreen",
    "brightYellow",
    "brightBlue",
    "brightPurple",
    "brightCyan",
    "brightWhite",
];

#[derive(Clone, Copy)]
pub struct Palette([Color; 18]);

impl Palette {
    fn resolve(&self, color: Color, default: usize) -> Color {
        let index = match color {
            Color::Reset => return self.0[default],
            Color::Indexed(index @ 0..=15) => usize::from(index),
            Color::Black => 0,
            Color::Blue => 4,
            Color::LightYellow => 11,
            Color::LightCyan => 14,
            Color::White => 15,
            other => return other,
        };
        self.0[index + 2]
    }

    pub fn apply(&self, buffer: &mut Buffer) {
        for cell in &mut buffer.content {
            cell.fg = self.resolve(cell.fg, 0);
            cell.bg = self.resolve(cell.bg, 1);
        }
    }
}

const BUILTINS: &[&str] = &[
    "Campbell",
    "Campbell Powershell",
    "One Half Dark",
    "One Half Light",
    "Solarized Dark",
    "Solarized Light",
    "Tango Dark",
    "Tango Light",
    "Vintage",
];

#[derive(Serialize, Deserialize)]
struct Settings {
    theme: String,
}

fn local() -> Result<PathBuf> {
    Ok(PathBuf::from(
        env::var_os("LOCALAPPDATA").context("未设置 LOCALAPPDATA")?,
    ))
}

fn settings_path() -> Result<PathBuf> {
    Ok(local()?.join("manage-terminal/settings.json"))
}

fn terminal_settings() -> Option<serde_json::Value> {
    let root = local().ok()?;
    let text = fs::read_to_string(
        root.join("Packages/Microsoft.WindowsTerminal_8wekyb3d8bbwe/LocalState/settings.json"),
    )
    .or_else(|_| fs::read_to_string(root.join("Microsoft/Windows Terminal/settings.json")))
    .ok()?;
    jsonc_parser::parse_to_serde_value(text.trim_start_matches('\u{feff}'), &Default::default())
        .ok()
}

pub struct Themes {
    palettes: Vec<Palette>,
    pub names: Vec<String>,
    pub saved: usize,
    pub selected: usize,
}

fn rgb(hex: &str) -> Option<Color> {
    let digits = hex.strip_prefix('#')?;
    if digits.len() != 6 {
        return None;
    }
    let [_, r, g, b] = u32::from_str_radix(digits, 16).ok()?.to_be_bytes();
    Some(Color::Rgb(r, g, b))
}

impl Themes {
    pub fn palette(&self) -> Option<Palette> {
        self.selected
            .checked_sub(1)
            .map(|index| self.palettes[index])
    }

    pub fn load() -> Self {
        let mut names = vec!["system".to_owned()];
        let config = terminal_settings().unwrap_or_default();
        let builtins: BTreeMap<String, [String; 18]> =
            serde_json::from_str(include_str!("palettes.json")).unwrap();
        let mut palettes = Vec::new();
        let custom = config["schemes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|scheme| Some((scheme["name"].as_str()?, Some(scheme))));
        for (name, scheme) in custom.chain(BUILTINS.iter().map(|&name| (name, None))) {
            // Windows Terminal treats semicolons as command separators.
            if !name.trim().is_empty()
                && !name.starts_with('-')
                && !name.contains([';', '"'])
                && !name.chars().any(char::is_control)
                && !names.iter().any(|entry| entry.eq_ignore_ascii_case(name))
            {
                names.push(name.to_owned());
                let fallback = builtins.get(name).unwrap_or(&builtins["Campbell"]);
                palettes.push(Palette(std::array::from_fn(|index| {
                    scheme
                        .and_then(|value| value[KEYS[index]].as_str())
                        .and_then(rgb)
                        .unwrap_or_else(|| rgb(&fallback[index]).unwrap())
                })));
            }
        }
        let saved = settings_path()
            .ok()
            .and_then(|path| fs::read(path).ok())
            .and_then(|bytes| serde_json::from_slice::<Settings>(&bytes).ok())
            .and_then(|settings| names.iter().position(|name| name == &settings.theme))
            .unwrap_or(0);
        Self {
            palettes,
            names,
            saved,
            selected: saved,
        }
    }

    pub fn save(&self) -> Result<()> {
        let path = settings_path()?;
        let directory = path.parent().unwrap();
        fs::create_dir_all(directory)?;
        let mut temp = NamedTempFile::new_in(directory)?;
        let settings = Settings {
            theme: self.names[self.selected].clone(),
        };
        serde_json::to_writer_pretty(temp.as_file_mut(), &settings)?;
        temp.as_file().sync_all()?;
        temp.persist(path)?;
        Ok(())
    }
}
