//! Settings and the saved session (open tabs, including unsaved text, like Windows 11 Notepad).

use crate::encoding::{Encoding, LineEnding};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeChoice {
    System,
    Light,
    Dark,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: ThemeChoice,
    pub font: String,
    pub font_size: f32,
    pub zoom: u32,
    pub word_wrap: bool,
    pub line_numbers: bool,
    pub status_bar: bool,
    pub markdown_formatted: bool,
    pub spell_check: bool,
    pub spell_lang: String,
    pub highlight_line: bool,
    pub show_whitespace: bool,
    pub tab_width: usize,
    pub tabs_as_spaces: bool,
    pub auto_indent: bool,
    pub caret_blink: bool,
    pub restore_session: bool,
    /// updates itself: looks once a day and installs
    pub check_updates: bool,
    /// "Allow automatic updates?" was answered
    pub updates_asked: bool,
    pub new_file_encoding: Encoding,
    pub new_file_eol: Option<LineEnding>,
    pub recent: Vec<PathBuf>,
    pub last_update_check: i64,
    pub skipped_version: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            theme: ThemeChoice::System,
            font: crate::fonts::default_mono().to_string(),
            font_size: 15.0,
            zoom: 100,
            word_wrap: true,
            line_numbers: false,
            status_bar: true,
            markdown_formatted: true,
            spell_check: false,
            spell_lang: String::new(),
            highlight_line: true,
            show_whitespace: false,
            tab_width: 4,
            tabs_as_spaces: false,
            auto_indent: true,
            caret_blink: true,
            restore_session: true,
            check_updates: true,
            updates_asked: false,
            new_file_encoding: Encoding::Utf8,
            new_file_eol: None,
            recent: Vec::new(),
            last_update_check: 0,
            skipped_version: String::new(),
        }
    }
}

impl Settings {
    /// Asked once, also in copies from before the question; not when somebody already switched it off
    pub fn ask_updates(&self) -> bool {
        self.check_updates && !self.updates_asked
    }
    pub fn auto_update(&self) -> bool {
        self.check_updates && self.updates_asked
    }
}

pub fn config_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(a) = std::env::var_os("APPDATA") {
            return PathBuf::from(a).join("FloppaNotepad");
        }
    }
    #[cfg(not(windows))]
    {
        if let Some(x) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
            return PathBuf::from(x).join("floppa-notepad");
        }
        if let Some(h) = std::env::var_os("HOME") {
            return PathBuf::from(h).join(".config").join("floppa-notepad");
        }
    }
    std::env::temp_dir().join("FloppaNotepad")
}

fn settings_path() -> PathBuf {
    config_dir().join("settings.json")
}

pub fn session_dir() -> PathBuf {
    config_dir().join("session")
}

impl Settings {
    pub fn load() -> Settings {
        std::fs::read(settings_path())
            .ok()
            .and_then(|b| serde_json::from_slice::<Settings>(&b).ok())
            .map(|mut s| {
                s.zoom = s.zoom.clamp(10, 500);
                s.font_size = s.font_size.clamp(6.0, 72.0);
                s.tab_width = s.tab_width.clamp(1, 16);
                s
            })
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let _ = std::fs::create_dir_all(config_dir());
        if let Ok(j) = serde_json::to_vec_pretty(self) {
            write_atomic(&settings_path(), &j);
        }
    }

    pub fn push_recent(&mut self, p: &std::path::Path) {
        self.recent.retain(|r| r != p);
        self.recent.insert(0, p.to_path_buf());
        self.recent.truncate(12);
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct SessionTab {
    pub path: Option<PathBuf>,
    pub untitled_no: u32,
    /// File in the session folder that holds unsaved text (None = the file on disk is current).
    pub unsaved: Option<String>,
    pub encoding: Option<Encoding>,
    pub eol: Option<LineEnding>,
    pub anchor: usize,
    pub head: usize,
    pub top_line: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct Session {
    pub tabs: Vec<SessionTab>,
    pub active: usize,
}

impl Session {
    pub fn load() -> Session {
        std::fs::read(session_dir().join("session.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let _ = std::fs::create_dir_all(session_dir());
        if let Ok(j) = serde_json::to_vec_pretty(self) {
            write_atomic(&session_dir().join("session.json"), &j);
        }
        // remove text files of tabs that are gone
        let keep: Vec<&str> = self.tabs.iter().filter_map(|t| t.unsaved.as_deref()).collect();
        if let Ok(rd) = std::fs::read_dir(session_dir()) {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                if name.ends_with(".txt") && !keep.contains(&name.as_str()) {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
    }
}

pub fn write_atomic(path: &std::path::Path, data: &[u8]) {
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, data).is_ok() && std::fs::rename(&tmp, path).is_ok() {
        return;
    }
    let _ = std::fs::write(path, data);
}
