//! The window: tabs, menus, find bar, status bar, settings page and dialogs.

use crate::doc::{Doc, EditKind, Sel};
use crate::editor::{self, Editor};
use crate::encoding::{Encoding, LineEnding};
use crate::find::{ByteToChar, Matcher, Query};
use crate::settings::{Session, SessionTab, Settings, ThemeChoice};
use crate::{fonts, system, update};
use eframe::egui::{
    self, pos2, vec2, Align, Button, Color32, CornerRadius, FontFamily, FontId, Key, KeyboardShortcut, Layout, Margin, Modifiers, Rect,
    RichText, Sense, Stroke, Ui, ViewportCommand,
};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const ACCENT: Color32 = Color32::from_rgb(0xE0, 0x6C, 0x4C);
const AMBER: Color32 = Color32::from_rgb(0xF5, 0xA5, 0x24);
const MAX_MATCHES: usize = 100_000;

struct Tab {
    id: u64,
    doc: Doc,
    loading: Option<Receiver<Result<Doc, String>>>,
    changed_on_disk: bool,
    /// None = follow the setting for Markdown files
    md_view: Option<bool>,
}

struct FindState {
    open: bool,
    replace: bool,
    query: Query,
    with: String,
    matches: Vec<(usize, usize)>,
    key: Option<(u64, u64, Query)>,
    error: Option<String>,
    focus: bool,
    last_refresh: Instant,
    repaint_soon: bool,
    all_tabs: bool,
    /// matches in the other tabs: (query, [(tab id, revision, count)])
    others: Option<(Query, Vec<(u64, u64, usize)>)>,
}

impl Default for FindState {
    fn default() -> Self {
        FindState {
            open: false,
            replace: false,
            query: Query::default(),
            with: String::new(),
            matches: Vec::new(),
            key: None,
            error: None,
            focus: false,
            last_refresh: Instant::now(),
            repaint_soon: false,
            all_tabs: false,
            others: None,
        }
    }
}

enum Dialog {
    Unsaved { tab_id: u64, quit_after: bool },
    GoTo { text: String, bad: bool, focus: bool },
    Message { title: String, text: String },
    AnsiLoss { tab_id: u64, save_as: bool },
    Confirm { title: String, text: String, ok: String, action: ConfirmAction },
}

#[derive(Clone, Copy)]
enum ConfirmAction {
    Redirect(bool),
    RemoveStoreNotepad,
}

#[derive(PartialEq, Clone, Copy)]
enum Page {
    Editor,
    Settings,
}

#[derive(Default)]
struct UpdateState {
    rx: Option<Receiver<Result<update::Info, String>>>,
    available: Option<update::Info>,
    /// installs by itself, without a restart
    quiet: Option<(update::Info, Receiver<Result<(), String>>)>,
    installing: Option<Receiver<Result<PathBuf, String>>>,
    message: Option<String>,
    manual: bool,
}

pub struct App {
    tabs: Vec<Tab>,
    active: usize,
    next_id: u64,
    settings: Settings,
    saved_settings: Settings,
    editor: Editor,
    font_defs: egui::FontDefinitions,
    bold_font: Option<bool>,
    spell: Option<crate::spell::Spell>,
    /// last check sent: (tab id, revision, visible range)
    spell_sent: Option<(u64, u64, usize, usize)>,
    /// misspelled ranges and the (tab id, revision) they belong to
    spell_bad: (Option<(u64, u64)>, Vec<(usize, usize)>),
    /// right-click menu: char index, screen position, word under it (if misspelled), suggestions
    ctx_menu: Option<(usize, egui::Pos2, Option<(usize, usize, String)>, Option<Vec<String>>)>,
    last_visible: (usize, usize),
    /// Linux print dialog: printers, chosen one, copies
    #[allow(dead_code)]
    print_dlg: Option<(Vec<String>, usize, u32)>,
    applied_font: String,
    fallbacks: bool,
    find: FindState,
    md: Option<crate::markdown::Rendered>,
    hay: Option<(u64, u64, String)>,
    dialogs: Vec<Dialog>,
    page: Page,
    inbox: Arc<Mutex<Vec<PathBuf>>>,
    session_due: Option<Instant>,
    toast: Option<(String, Instant)>,
    upd: UpdateState,
    sys: system::Status,
    sys_rx: Option<Receiver<bool>>,
    sys_busy: Option<Receiver<Result<String, String>>>,
    title: String,
    allow_close: bool,
    last_focus: bool,
    counts_cache: Option<(u64, u64, usize, usize)>,
    owns_ipc: bool,
    applied_theme: Option<ThemeChoice>,
    quit_ctx_close: bool,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, args: crate::Args) -> Self {
        let settings = Settings::load();
        let font_defs = fonts::definitions(&settings.font);
        cc.egui_ctx.set_fonts(font_defs.clone());
        cc.egui_ctx.options_mut(|o| {
            o.zoom_with_keyboard = false;
        });
        let inbox = Arc::new(Mutex::new(Vec::new()));
        let mut app = App {
            tabs: Vec::new(),
            active: 0,
            next_id: 1,
            saved_settings: settings.clone(),
            settings,
            editor: Editor::new(),
            applied_font: String::new(),
            font_defs,
            bold_font: None,
            spell: None,
            spell_sent: None,
            spell_bad: (None, Vec::new()),
            ctx_menu: None,
            last_visible: (0, 0),
            print_dlg: None,
            fallbacks: false,
            find: FindState::default(),
            md: None,
            hay: None,
            dialogs: Vec::new(),
            page: Page::Editor,
            inbox: inbox.clone(),
            session_due: None,
            toast: None,
            upd: UpdateState::default(),
            sys: system::Status::default(),
            sys_rx: None,
            sys_busy: None,
            title: String::new(),
            allow_close: false,
            last_focus: true,
            counts_cache: None,
            owns_ipc: !args.new_window,
            applied_theme: None,
            quit_ctx_close: false,
        };
        app.applied_font = app.settings.font.clone();
        if app.owns_ipc {
            let ctx = cc.egui_ctx.clone();
            crate::ipc::listen(inbox, move || ctx.request_repaint());
        }
        if app.settings.restore_session && !args.new_window {
            app.restore_session();
        }
        for f in &args.files {
            app.open_path(f.clone());
        }
        if app.tabs.is_empty() {
            app.new_tab();
        }
        if args.after_update {
            app.toast(format!("Updated to version {}", crate::VERSION));
        }
        // update check: once a day, a few seconds after start, in the background
        let now = chrono::Utc::now().timestamp();
        if app.settings.auto_update() && !packaged() && now - app.settings.last_update_check > 20 * 3600 {
            app.start_update_check(false, Duration::from_secs(4));
        }
        app
    }

    // ---------------- tabs & files ----------------

    fn cur(&mut self) -> &mut Tab {
        let i = self.active.min(self.tabs.len().saturating_sub(1));
        &mut self.tabs[i]
    }

    fn next_untitled(&self) -> u32 {
        let mut n = 1;
        while self.tabs.iter().any(|t| t.doc.path.is_none() && t.doc.untitled_no == n) {
            n += 1;
        }
        n
    }

    fn new_tab(&mut self) {
        let mut d = Doc::new_untitled(self.next_untitled());
        d.encoding = self.settings.new_file_encoding;
        if let Some(e) = self.settings.new_file_eol {
            d.eol = e;
        }
        self.push_tab(d, None);
        self.editor.want_focus = true;
    }

    fn push_tab(&mut self, doc: Doc, loading: Option<Receiver<Result<Doc, String>>>) {
        let id = self.next_id;
        self.next_id += 1;
        // replace a single empty untitled tab (like opening a file in a fresh Notepad)
        if self.tabs.len() == 1 && self.tabs[0].doc.is_empty_untitled() && !self.tabs[0].doc.is_dirty() && self.tabs[0].loading.is_none() {
            self.tabs.clear();
        }
        self.tabs.push(Tab { id, doc, loading, changed_on_disk: false, md_view: None });
        self.active = self.tabs.len() - 1;
        self.page = Page::Editor;
        self.schedule_session();
    }

    fn open_path(&mut self, path: PathBuf) {
        let path = std::fs::canonicalize(&path).map(strip_unc).unwrap_or(path);
        if let Some(i) = self.tabs.iter().position(|t| t.doc.path.as_deref().map(|p| same_path(p, &path)).unwrap_or(false)) {
            self.active = i;
            self.page = Page::Editor;
            return;
        }
        if !path.exists() {
            // Notepad behavior: a new file with that name, created on first save
            let mut d = Doc::new_untitled(0);
            d.path = Some(path.clone());
            self.push_tab(d, None);
            self.toast(format!("New file: {}", path.display()));
            return;
        }
        if path.is_dir() {
            return;
        }
        let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        self.settings.push_recent(&path);
        if size < 4 << 20 {
            match Doc::open(path.clone()) {
                Ok(d) => {
                    let warn = d.had_decode_errors;
                    self.push_tab(d, None);
                    if warn {
                        self.toast("Some bytes in this file weren't valid text and are shown as replacement characters.".into());
                    }
                }
                Err(e) => self.error("Couldn't open the file", &format!("{}\n\n{e}", path.display())),
            }
        } else {
            // big files load in the background, the window stays responsive
            let (tx, rx) = channel();
            let p = path.clone();
            std::thread::spawn(move || {
                let _ = tx.send(Doc::open(p).map_err(|e| e.to_string()));
            });
            let mut d = Doc::new_untitled(0);
            d.path = Some(path);
            self.push_tab(d, Some(rx));
        }
        self.editor.want_focus = true;
    }

    fn open_dialog(&mut self) {
        let mut dlg = rfd::FileDialog::new().add_filter("Text documents", &["txt"]).add_filter("All files", &["*"]);
        if let Some(dir) = self.tabs.get(self.active).and_then(|t| t.doc.path.as_ref()).and_then(|p| p.parent()) {
            dlg = dlg.set_directory(dir);
        }
        if let Some(files) = dlg.pick_files() {
            for f in files {
                self.open_path(f);
            }
        }
    }

    /// Saves a tab. Returns false if the user cancelled or it failed.
    fn save_tab(&mut self, idx: usize, save_as: bool) -> bool {
        let Some(tab) = self.tabs.get(idx) else { return false };
        if tab.loading.is_some() {
            return false;
        }
        if tab.doc.encoding == Encoding::Ansi && crate::encoding::ansi_would_lose(&tab.doc.rope.to_string()) {
            self.dialogs.push(Dialog::AnsiLoss { tab_id: tab.id, save_as });
            return false;
        }
        self.save_tab_now(idx, save_as)
    }

    fn save_tab_now(&mut self, idx: usize, save_as: bool) -> bool {
        let tab = &self.tabs[idx];
        let target = if save_as || tab.doc.path.is_none() {
            let name = match &tab.doc.path {
                Some(p) => p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                None => {
                    let t = tab.doc.title();
                    let clean: String = t.chars().filter(|c| !r#"\/:*?"<>|"#.contains(*c)).collect();
                    format!("{}.txt", if clean.trim().is_empty() { "Untitled".into() } else { clean.trim().to_string() })
                }
            };
            let mut dlg = rfd::FileDialog::new().set_file_name(&name).add_filter("Text documents", &["txt"]).add_filter("All files", &["*"]);
            if let Some(dir) = tab.doc.path.as_ref().and_then(|p| p.parent()) {
                dlg = dlg.set_directory(dir);
            }
            match dlg.save_file() {
                Some(p) => p,
                None => return false,
            }
        } else {
            tab.doc.path.clone().unwrap()
        };
        let tab = &mut self.tabs[idx];
        match tab.doc.save_to(target.clone()) {
            Ok(()) => {
                tab.changed_on_disk = false;
                self.settings.push_recent(&target);
                self.schedule_session();
                true
            }
            Err(e) => {
                self.error("Couldn't save the file", &format!("{}\n\n{e}\n\nTry \"Save as\" to save it somewhere else.", target.display()));
                false
            }
        }
    }

    fn save_all(&mut self) {
        for i in 0..self.tabs.len() {
            if self.tabs[i].doc.is_dirty() && !self.save_tab(i, false) {
                break;
            }
        }
    }

    fn request_close_tab(&mut self, idx: usize) {
        let Some(t) = self.tabs.get(idx) else { return };
        if t.doc.is_dirty() && !(t.doc.is_empty_untitled()) {
            self.active = idx;
            self.dialogs.push(Dialog::Unsaved { tab_id: t.id, quit_after: false });
        } else {
            self.close_tab_now(idx);
        }
    }

    fn close_tab_now(&mut self, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        self.tabs.remove(idx);
        if self.tabs.is_empty() {
            self.new_tab();
        }
        if self.active > idx || self.active >= self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
        self.editor.want_focus = true;
        self.schedule_session();
    }

    fn tab_index(&self, id: u64) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    fn reload(&mut self, idx: usize) {
        let Some(t) = self.tabs.get_mut(idx) else { return };
        let Some(p) = t.doc.path.clone() else { return };
        match Doc::open(p) {
            Ok(mut d) => {
                let sel = t.doc.sel;
                let n = d.len();
                d.sel = Sel::new(sel.anchor.min(n), sel.head.min(n));
                d.top_line = t.doc.top_line;
                t.doc = d;
                t.changed_on_disk = false;
            }
            Err(e) => self.toast(format!("Couldn't reload: {e}")),
        }
    }

    // ---------------- session ----------------

    fn schedule_session(&mut self) {
        if self.session_due.is_none() {
            self.session_due = Some(Instant::now() + Duration::from_millis(1500));
        }
    }

    fn save_session(&mut self) {
        if !self.owns_ipc {
            return; // extra windows don't overwrite the main window's session
        }
        let _ = std::fs::create_dir_all(crate::settings::session_dir());
        let mut s = Session { tabs: Vec::new(), active: self.active };
        for t in &self.tabs {
            if t.loading.is_some() {
                s.tabs.push(SessionTab { path: t.doc.path.clone(), ..Default::default() });
                continue;
            }
            if t.doc.is_empty_untitled() && self.tabs.len() > 1 {
                continue;
            }
            let mut st = SessionTab {
                path: t.doc.path.clone(),
                untitled_no: t.doc.untitled_no,
                unsaved: None,
                encoding: Some(t.doc.encoding),
                eol: Some(t.doc.eol),
                anchor: t.doc.sel.anchor,
                head: t.doc.sel.head,
                top_line: t.doc.top_line,
            };
            if self.settings.restore_session && t.doc.is_dirty() && t.doc.len() < 64 << 20 {
                let name = format!("tab-{}.txt", t.id);
                crate::settings::write_atomic(&crate::settings::session_dir().join(&name), t.doc.rope.to_string().as_bytes());
                st.unsaved = Some(name);
            }
            s.tabs.push(st);
        }
        if !self.settings.restore_session {
            s.tabs.retain(|t| t.path.is_some());
        }
        s.save();
    }

    fn restore_session(&mut self) {
        let s = Session::load();
        for st in s.tabs {
            let mut doc = if let Some(name) = &st.unsaved {
                let text = std::fs::read_to_string(crate::settings::session_dir().join(name)).unwrap_or_default();
                let mut d = Doc::new_untitled(st.untitled_no);
                d.rope = ropey::Rope::from_str(&text);
                d.path = st.path.clone();
                if let Some(p) = &st.path {
                    d.disk_mtime = std::fs::metadata(p).and_then(|m| m.modified()).ok();
                }
                d.mark_dirty();
                d
            } else if let Some(p) = &st.path {
                match Doc::open(p.clone()) {
                    Ok(d) => d,
                    Err(_) => continue, // the file is gone: drop the tab
                }
            } else {
                continue;
            };
            if let Some(e) = st.encoding {
                doc.encoding = e;
            }
            if let Some(e) = st.eol {
                doc.eol = e;
            }
            let n = doc.len();
            doc.sel = Sel::new(st.anchor.min(n), st.head.min(n));
            doc.top_line = st.top_line.min(doc.rope.len_lines().saturating_sub(1));
            let id = self.next_id;
            self.next_id += 1;
            self.tabs.push(Tab { id, doc, loading: None, changed_on_disk: false, md_view: None });
        }
        self.active = s.active.min(self.tabs.len().saturating_sub(1));
    }

    // ---------------- helpers ----------------

    fn toast(&mut self, s: String) {
        self.toast = Some((s, Instant::now()));
    }

    fn error(&mut self, title: &str, text: &str) {
        self.dialogs.push(Dialog::Message { title: title.into(), text: text.into() });
    }

    fn editor_style(&self, ctx: &egui::Context) -> editor::Style {
        let dark = ctx.style_of(ctx.theme()).visuals.dark_mode;
        let size = (self.settings.font_size * self.settings.zoom as f32 / 100.0).clamp(4.0, 200.0);
        let font = FontId::new(size, FontFamily::Monospace);
        if dark {
            editor::Style {
                font,
                text: Color32::from_rgb(0xDD, 0xDE, 0xE1),
                bg: Color32::from_rgb(0x1E, 0x1F, 0x22),
                gutter_bg: Color32::from_rgb(0x1B, 0x1C, 0x1F),
                line_no: Color32::from_rgb(0x5F, 0x63, 0x6A),
                line_no_active: Color32::from_rgb(0xB8, 0xBB, 0xC0),
                selection: Color32::from_rgba_unmultiplied(0xE0, 0x6C, 0x4C, 0x66),
                current_line: Color32::from_rgb(0x25, 0x27, 0x2B),
                caret: AMBER,
                match_bg: Color32::from_rgba_unmultiplied(0xF5, 0xA5, 0x24, 0x45),
                match_active: Color32::from_rgba_unmultiplied(0xF5, 0xA5, 0x24, 0xA0),
                whitespace: Color32::from_rgb(0x4A, 0x4D, 0x53),
                scrollbar: Color32::from_rgb(0x46, 0x49, 0x50),
                ..self.style_flags()
            }
        } else {
            editor::Style {
                font,
                text: Color32::from_rgb(0x1E, 0x1E, 0x1E),
                bg: Color32::WHITE,
                gutter_bg: Color32::from_rgb(0xF7, 0xF7, 0xF8),
                line_no: Color32::from_rgb(0xA0, 0xA3, 0xA8),
                line_no_active: Color32::from_rgb(0x40, 0x42, 0x46),
                selection: Color32::from_rgba_unmultiplied(0xE0, 0x6C, 0x4C, 0x48),
                current_line: Color32::from_rgb(0xF6, 0xF4, 0xF0),
                caret: Color32::from_rgb(0x1E, 0x1E, 0x1E),
                match_bg: Color32::from_rgba_unmultiplied(0xF5, 0xA5, 0x24, 0x55),
                match_active: Color32::from_rgba_unmultiplied(0xF5, 0x8A, 0x10, 0xB0),
                whitespace: Color32::from_rgb(0xC4, 0xC6, 0xCA),
                scrollbar: Color32::from_rgb(0xC9, 0xCB, 0xCF),
                ..self.style_flags()
            }
        }
    }

    fn style_flags(&self) -> editor::Style {
        let s = &self.settings;
        editor::Style {
            font: FontId::monospace(14.0),
            text: Color32::WHITE,
            bg: Color32::BLACK,
            gutter_bg: Color32::BLACK,
            line_no: Color32::GRAY,
            line_no_active: Color32::WHITE,
            selection: Color32::BLUE,
            current_line: Color32::BLACK,
            caret: Color32::WHITE,
            match_bg: Color32::YELLOW,
            match_active: Color32::YELLOW,
            whitespace: Color32::GRAY,
            scrollbar: Color32::GRAY,
            word_wrap: s.word_wrap,
            line_numbers: s.line_numbers,
            highlight_line: s.highlight_line,
            show_whitespace: s.show_whitespace,
            tab_width: s.tab_width,
            tabs_as_spaces: s.tabs_as_spaces,
            auto_indent: s.auto_indent,
            caret_blink: s.caret_blink,
        }
    }

    fn apply_theme(&mut self, ctx: &egui::Context) {
        if self.applied_theme == Some(self.settings.theme) {
            return;
        }
        self.applied_theme = Some(self.settings.theme);
        ctx.set_theme(match self.settings.theme {
            ThemeChoice::System => egui::ThemePreference::System,
            ThemeChoice::Light => egui::ThemePreference::Light,
            ThemeChoice::Dark => egui::ThemePreference::Dark,
        });
        for (theme, mut v) in [(egui::Theme::Dark, egui::Visuals::dark()), (egui::Theme::Light, egui::Visuals::light())] {
            let dark = theme == egui::Theme::Dark;
            v.selection.bg_fill = if dark { Color32::from_rgb(0x8A, 0x45, 0x32) } else { Color32::from_rgb(0xF6, 0xC9, 0xB8) };
            v.selection.stroke = Stroke::new(1.0, if dark { Color32::WHITE } else { Color32::BLACK });
            v.hyperlink_color = if dark { AMBER } else { Color32::from_rgb(0xB0, 0x4A, 0x2E) };
            v.panel_fill = if dark { Color32::from_rgb(0x17, 0x18, 0x1A) } else { Color32::from_rgb(0xF3, 0xF3, 0xF3) };
            v.window_fill = if dark { Color32::from_rgb(0x23, 0x24, 0x28) } else { Color32::WHITE };
            v.extreme_bg_color = if dark { Color32::from_rgb(0x12, 0x13, 0x15) } else { Color32::WHITE };
            v.window_corner_radius = CornerRadius::same(10);
            v.menu_corner_radius = CornerRadius::same(8);
            v.text_cursor.stroke = Stroke::new(1.6, if dark { AMBER } else { Color32::BLACK });
            ctx.set_visuals_of(theme, v);
        }
        ctx.all_styles_mut(|s| {
            s.spacing.button_padding = vec2(8.0, 4.0);
            s.spacing.item_spacing = vec2(8.0, 6.0);
            s.spacing.menu_margin = Margin::same(6);
        });
    }

    fn apply_fonts(&mut self, ctx: &egui::Context) {
        if self.applied_font != self.settings.font {
            self.applied_font = self.settings.font.clone();
            self.font_defs = fonts::definitions(&self.settings.font);
            if self.fallbacks {
                self.fallbacks = false;
                fonts::add_fallbacks(ctx, &mut self.font_defs);
                self.fallbacks = true;
            }
            ctx.set_fonts(self.font_defs.clone());
            self.editor.reset_fonts();
            self.bold_font = None;
        }
        if self.editor.missing_glyph && !self.fallbacks {
            self.fallbacks = true;
            if fonts::add_fallbacks(ctx, &mut self.font_defs) {
                self.editor.reset_fonts();
                ctx.request_repaint();
            }
        }
    }

    fn zoom(&mut self, steps: i32) {
        const LEVELS: [u32; 17] = [10, 25, 50, 67, 75, 80, 90, 100, 110, 125, 150, 175, 200, 250, 300, 400, 500];
        let cur = self.settings.zoom;
        let i = LEVELS.iter().position(|z| *z >= cur).unwrap_or(LEVELS.len() - 1) as i32;
        let i = if LEVELS[i as usize] != cur && steps < 0 { i } else { i + steps.signum() };
        self.settings.zoom = LEVELS[i.clamp(0, LEVELS.len() as i32 - 1) as usize];
    }

    // ---------------- find ----------------

    fn open_find(&mut self, replace: bool) {
        self.find.open = true;
        self.find.replace = replace || (self.find.replace && self.find.open);
        self.find.focus = true;
        let t = self.cur();
        if !t.doc.sel.is_empty() && t.doc.sel.end() - t.doc.sel.start() < 200 {
            let s = t.doc.selected_text();
            if !s.contains('\n') {
                self.find.query.text = s;
            }
        }
        self.page = Page::Editor;
    }

    fn haystack(&mut self) -> &str {
        let i = self.active;
        let (id, rev) = (self.tabs[i].id, self.tabs[i].doc.revision);
        if self.hay.as_ref().map(|h| (h.0, h.1)) != Some((id, rev)) {
            self.hay = Some((id, rev, self.tabs[i].doc.rope.to_string()));
        }
        &self.hay.as_ref().unwrap().2
    }

    fn refresh_matches(&mut self) {
        if !self.find.open || self.tabs[self.active].loading.is_some() {
            self.find.matches.clear();
            self.find.key = None;
            self.hay = None; // don't keep a copy of the text around while not searching
            return;
        }
        let key = (self.tabs[self.active].id, self.tabs[self.active].doc.revision, self.find.query.clone());
        if self.find.key.as_ref() == Some(&key) {
            return;
        }
        // huge files: while typing in the text, search again only after a short pause
        let same_query = self.find.key.as_ref().map(|k| (k.0, &k.2) == (key.0, &key.2)).unwrap_or(false);
        if same_query && self.tabs[self.active].doc.len() > 8 << 20 {
            if self.find.last_refresh.elapsed() < Duration::from_millis(500) {
                self.find.repaint_soon = true;
                return;
            }
        }
        self.find.last_refresh = Instant::now();
        self.find.key = Some(key);
        self.find.matches.clear();
        self.find.error = None;
        if self.find.query.text.is_empty() {
            return;
        }
        match Matcher::new(&self.find.query) {
            Ok(m) => {
                let q = self.find.query.clone();
                let _ = q;
                let hay = self.haystack().to_string();
                let mut conv = ByteToChar::new(&hay);
                let found: Vec<(usize, usize)> = m.all(&hay, MAX_MATCHES).into_iter().map(|(s, e)| (conv.conv(s), conv.conv(e))).collect();
                self.find.matches = found;
            }
            Err(e) => self.find.error = Some(e),
        }
    }

    fn find_step(&mut self, forward: bool) {
        if self.find.query.text.is_empty() {
            self.open_find(false);
            return;
        }
        let was_open = self.find.open;
        self.find.open = true;
        self.refresh_matches();
        self.find.open = was_open;
        if self.find.all_tabs && self.tabs.len() > 1 {
            let sel = self.cur().doc.sel;
            let ms = &self.find.matches;
            let at_last = ms.is_empty() || if forward { ms.iter().all(|(s, _)| *s < sel.end()) } else { ms.iter().all(|(_, e)| *e > sel.start()) };
            if at_last {
                if self.jump_other_tab(forward) {
                    return;
                }
            }
        }
        if self.find.matches.is_empty() {
            self.toast(format!("Can't find \"{}\"", self.find.query.text));
            return;
        }
        let sel = self.cur().doc.sel;
        let ms = &self.find.matches;
        let idx = if forward {
            ms.iter().position(|(s, _)| *s >= sel.end()).or_else(|| {
                if (sel.start(), sel.end()) != ms[0] {
                    Some(0)
                } else {
                    None
                }
            })
        } else {
            ms.iter().rposition(|(_, e)| *e <= sel.start()).or(Some(ms.len() - 1))
        };
        let wrapped = match idx {
            Some(i) => {
                let (s, e) = ms[i];
                let wrapped = if forward { s < sel.end() } else { e > sel.start() };
                let d = &mut self.cur().doc;
                d.sel = Sel::new(s, e);
                d.reveal = true;
                d.want_x = None;
                wrapped
            }
            None => false,
        };
        if wrapped {
            self.toast("Search started again from the other end".into());
        }
    }

    /// Next (or previous) tab after the current one that has a match; selects its first (or last) match.
    fn jump_other_tab(&mut self, forward: bool) -> bool {
        let Ok(m) = Matcher::new(&self.find.query) else { return false };
        let n = self.tabs.len();
        for step in 1..n {
            let i = if forward { (self.active + step) % n } else { (self.active + n - step) % n };
            if self.tabs[i].loading.is_some() {
                continue;
            }
            let hay = self.tabs[i].doc.rope.to_string();
            let found = m.all(&hay, MAX_MATCHES);
            let pick = if forward { found.first() } else { found.last() };
            if let Some(&(bs, be)) = pick {
                let mut conv = ByteToChar::new(&hay);
                let (cs, ce) = (conv.conv(bs), conv.conv(be));
                self.active = i;
                let d = &mut self.tabs[i].doc;
                d.sel = Sel::new(cs, ce);
                d.reveal = true;
                d.want_x = None;
                self.find.key = None;
                self.refresh_matches();
                return true;
            }
        }
        false
    }

    /// How many matches the other tabs have (cached per tab revision).
    fn other_tabs_count(&mut self) -> usize {
        let q = self.find.query.clone();
        if q.text.is_empty() {
            return 0;
        }
        let Ok(m) = Matcher::new(&q) else { return 0 };
        let mut cache = match self.find.others.take() {
            Some((cq, c)) if cq == q => c,
            _ => Vec::new(),
        };
        let mut total = 0;
        let mut fresh = Vec::new();
        for (i, t) in self.tabs.iter().enumerate() {
            if i == self.active || t.loading.is_some() {
                continue;
            }
            let rev = t.doc.revision;
            let c = match cache.iter().find(|c| c.0 == t.id && c.1 == rev) {
                Some(c) => c.2,
                None if t.doc.len() <= 8 << 20 => m.all(&t.doc.rope.to_string(), MAX_MATCHES).len(),
                None => 0,
            };
            total += c;
            fresh.push((t.id, rev, c));
        }
        cache = fresh;
        self.find.others = Some((q, cache));
        total
    }

    /// Spell check bookkeeping for the active tab: start the checker, send the visible lines, take results.
    fn spell_frame(&mut self, ctx: &egui::Context) {
        if !self.settings.spell_check || self.tabs[self.active].doc.len() > 8 << 20 {
            self.editor.spell.clear();
            if !self.settings.spell_check {
                self.spell = None;
                self.spell_sent = None;
            }
            return;
        }
        if self.spell.is_none() {
            self.spell = Some(crate::spell::Spell::start(self.settings.spell_lang.clone(), ctx.clone()));
            self.spell_sent = None;
        }
        let i = self.active;
        let (id, rev) = (self.tabs[i].id, self.tabs[i].doc.revision);
        for r in self.spell.as_mut().unwrap().poll() {
            match r {
                crate::spell::Resp::Checked { key, bad, .. } => {
                    if key.0 == id {
                        self.spell_bad = (Some(key), bad);
                    }
                }
                crate::spell::Resp::Suggestions(w, list) => {
                    if let Some(m) = &mut self.ctx_menu {
                        if m.2.as_ref().map(|x| x.2 == w).unwrap_or(false) {
                            m.3 = Some(list);
                        }
                    }
                }
                _ => {}
            }
        }
        // check a bit more than what's on screen, so scrolling doesn't flash
        let d = &self.tabs[i].doc;
        let (vs, ve) = self.last_visible;
        let l0 = d.line_of(vs.min(d.len())).saturating_sub(20);
        let l1 = (d.line_of(ve.min(d.len())) + 40).min(d.rope.len_lines().saturating_sub(1));
        let (a, b) = (d.line_start(l0), d.line_end(l1));
        if self.spell_sent != Some((id, rev, a, b)) {
            self.spell_sent = Some((id, rev, a, b));
            let text = d.rope.slice(a..b).to_string();
            self.spell.as_ref().unwrap().send(crate::spell::Req::Check { key: (id, rev), base: a, text });
        }
        if self.spell_bad.0.map(|k| k.0) != Some(id) {
            self.editor.spell.clear();
            return;
        }
        // don't mark the word being typed right now
        let head = d.sel.head;
        let fresh = self.spell_bad.0 == Some((id, rev));
        self.editor.spell = self.spell_bad.1.iter().copied().filter(|&(s, e)| fresh && !(s <= head && head <= e) || !fresh && e < head.saturating_sub(1) || !fresh && s > head + 1).collect();
    }

    /// Right-click menu in the text: spelling suggestions (if any), then the usual edit actions.
    fn context_menu_ui(&mut self, ctx: &egui::Context) {
        let Some((_, pos, word, sugg)) = self.ctx_menu.clone() else { return };
        let mut close = false;
        let area = egui::Area::new(egui::Id::unique("text-menu")).order(egui::Order::Foreground).fixed_pos(pos).constrain(true).show(ctx, |ui| {
            egui::Frame::menu(ui.style()).show(ui, |ui| {
                ui.set_min_width(190.0);
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                let w = &mut ui.visuals_mut().widgets;
                w.inactive.weak_bg_fill = Color32::TRANSPARENT;
                w.inactive.bg_stroke = Stroke::NONE;
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.with_layout(Layout::top_down_justified(Align::LEFT), |ui| {
                if let Some((s, e, w)) = &word {
                    match &sugg {
                        None => {
                            ui.label(RichText::new("Looking for suggestions...").weak());
                        }
                        Some(list) if list.is_empty() => {
                            ui.label(RichText::new("No suggestions").weak());
                        }
                        Some(list) => {
                            for sug in list {
                                if ui.button(RichText::new(sug).strong()).clicked() {
                                    let d = &mut self.cur().doc;
                                    d.replace(*s, *e, sug, EditKind::Other, None);
                                    d.break_undo_group();
                                    close = true;
                                }
                            }
                        }
                    }
                    if ui.button(format!("Add \"{w}\" to dictionary")).clicked() {
                        if let Some(sp) = &self.spell {
                            sp.send(crate::spell::Req::Add(w.clone()));
                        }
                        self.spell_sent = None;
                        close = true;
                    }
                    if ui.button("Ignore").clicked() {
                        if let Some(sp) = &self.spell {
                            sp.send(crate::spell::Req::Ignore(w.clone()));
                        }
                        self.spell_sent = None;
                        close = true;
                    }
                    ui.separator();
                }
                let (can_undo, has_sel) = {
                    let d = &self.tabs[self.active].doc;
                    (d.can_undo(), !d.sel.is_empty())
                };
                if ui.add_enabled(can_undo, Button::new("Undo").shortcut_text("Ctrl+Z")).clicked() {
                    self.cur().doc.undo();
                    close = true;
                }
                ui.separator();
                if ui.add_enabled(has_sel, Button::new("Cut").shortcut_text("Ctrl+X")).clicked() {
                    self.editor.want_focus = true;
                    ui.ctx().send_viewport_cmd(ViewportCommand::RequestCut);
                    close = true;
                }
                if ui.add_enabled(has_sel, Button::new("Copy").shortcut_text("Ctrl+C")).clicked() {
                    self.editor.want_focus = true;
                    ui.ctx().send_viewport_cmd(ViewportCommand::RequestCopy);
                    close = true;
                }
                if ui.add(Button::new("Paste").shortcut_text("Ctrl+V")).clicked() {
                    self.editor.want_focus = true;
                    ui.ctx().send_viewport_cmd(ViewportCommand::RequestPaste);
                    close = true;
                }
                if ui.add_enabled(has_sel, Button::new("Delete").shortcut_text("Del")).clicked() {
                    let d = &mut self.cur().doc;
                    let s = d.sel;
                    d.replace(s.start(), s.end(), "", EditKind::Other, None);
                    close = true;
                }
                if crate::system::has_emoji() && ui.add(Button::new("Emoji").shortcut_text("Win+.")).clicked() {
                    self.editor.want_focus = true;
                    crate::system::emoji();
                    close = true;
                }
                ui.separator();
                if ui.add(Button::new("Select all").shortcut_text("Ctrl+A")).clicked() {
                    let d = &mut self.cur().doc;
                    let n = d.len();
                    d.sel = Sel::new(0, n);
                    close = true;
                }
                });
            });
        });
        // click elsewhere or Esc closes it
        let outside = ctx.input(|i| i.pointer.any_pressed()) && !area.response.contains_pointer() && !area.response.hovered();
        let pressed_here = ctx.input(|i| i.pointer.any_pressed()) && ctx.pointer_interact_pos().map(|p| area.response.rect.contains(p)).unwrap_or(false);
        if close || ctx.input(|i| i.key_pressed(Key::Escape)) || (outside && !pressed_here && self.ctx_menu.as_ref().map(|m| m.1) == Some(pos) && area.response.rect.area() > 0.0 && !ctx.input(|i| i.pointer.secondary_pressed())) {
            self.ctx_menu = None;
            self.editor.want_focus = true;
        }
    }

    fn print_title(&self) -> String {
        let d = &self.tabs[self.active].doc;
        d.path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Untitled".into())
    }

    fn print(&mut self) {
        if self.tabs[self.active].loading.is_some() {
            return;
        }
        #[cfg(windows)]
        {
            let title = self.print_title();
            let d = &self.tabs[self.active].doc;
            let text = d.rope.to_string();
            let sel = d.selected_text();
            let sel = if sel.is_empty() { None } else { Some(sel.as_str()) };
            if let Err(e) = crate::print::print(&title, &text, sel, &self.settings.font, self.settings.tab_width.max(1)) {
                self.error("Couldn't print", &e);
            }
        }
        #[cfg(not(windows))]
        {
            let list = crate::print::printers();
            if list.is_empty() {
                self.error("No printer", "No printer is set up on this computer (CUPS shows none).");
            } else {
                self.print_dlg = Some((list, 0, 1));
            }
        }
    }

    #[cfg(not(windows))]
    fn print_dialog_ui(&mut self, ctx: &egui::Context) {
        let Some((list, mut pick, mut copies)) = self.print_dlg.take() else { return };
        let mut keep = true;
        let mut go = false;
        egui::Modal::new(egui::Id::unique("print-dlg")).show(ctx, |ui| {
            ui.set_width(340.0);
            ui.heading("Print");
            ui.add_space(6.0);
            egui::ComboBox::from_label("Printer").selected_text(list[pick].clone()).show_ui(ui, |ui| {
                for (i, p) in list.iter().enumerate() {
                    ui.selectable_value(&mut pick, i, p);
                }
            });
            ui.add(egui::DragValue::new(&mut copies).range(1..=99).prefix("Copies: "));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.add(Button::new(RichText::new("Print").color(Color32::WHITE)).fill(ACCENT)).clicked() {
                    go = true;
                }
                if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                    keep = false;
                }
            });
        });
        if go {
            let title = self.print_title();
            let d = &self.tabs[self.active].doc;
            let sel = d.selected_text();
            let text = if sel.is_empty() { d.rope.to_string() } else { sel };
            match crate::print::print_to(&list[pick], &title, &text, copies) {
                Ok(()) => self.toast(format!("Sent to {}", list[pick])),
                Err(e) => self.error("Couldn't print", &e),
            }
            return;
        }
        if keep {
            self.print_dlg = Some((list, pick, copies));
        }
    }

    fn is_markdown(&self, i: usize) -> bool {
        self.tabs[i].doc.path.as_ref().and_then(|p| p.extension()).map(|e| {
            let e = e.to_string_lossy().to_ascii_lowercase();
            e == "md" || e == "markdown" || e == "mdown" || e == "mkd"
        }).unwrap_or(false)
    }

    /// Is the active tab showing the formatted Markdown view?
    fn md_formatted(&self) -> bool {
        let i = self.active;
        self.is_markdown(i) && self.tabs[i].md_view.unwrap_or(self.settings.markdown_formatted)
    }

    fn set_md_formatted(&mut self, on: bool) {
        let i = self.active;
        self.tabs[i].md_view = Some(on);
        self.settings.markdown_formatted = on;
        if !on {
            self.editor.want_focus = true;
        }
    }

    fn current_match_index(&self) -> Option<usize> {
        let s = self.tabs[self.active].doc.sel;
        self.find.matches.binary_search(&(s.start(), s.end())).ok()
    }

    fn replace_one(&mut self) {
        self.refresh_matches();
        if let Some(i) = self.current_match_index() {
            let (s, e) = self.find.matches[i];
            let rep = self.replacement_for(s, e);
            let d = &mut self.cur().doc;
            d.replace(s, e, &rep, EditKind::Other, None);
            d.break_undo_group();
            self.refresh_matches();
        }
        self.find_step(true);
    }

    fn replacement_for(&mut self, s: usize, e: usize) -> String {
        let q = self.find.query.clone();
        let with = self.find.with.clone();
        if !q.regex {
            return with;
        }
        let Ok(m) = Matcher::new(&q) else { return with };
        let hay = self.haystack().to_string();
        let bs = char_to_byte(&hay, s);
        let be = char_to_byte(&hay, e);
        m.replacement(&hay, bs, be, &with, true)
    }

    fn replace_all(&mut self) {
        let q = self.find.query.clone();
        let Ok(m) = Matcher::new(&q) else { return };
        let hay = self.haystack().to_string();
        let found = m.all(&hay, usize::MAX);
        if found.is_empty() {
            self.toast(format!("Can't find \"{}\"", q.text));
            return;
        }
        let mut out = String::with_capacity(hay.len());
        let mut last = 0;
        for (s, e) in &found {
            out.push_str(&hay[last..*s]);
            out.push_str(&m.replacement(&hay, *s, *e, &self.find.with, q.regex));
            last = *e;
        }
        out.push_str(&hay[last..]);
        // one undo step: replace only the changed span
        let first = found[0].0;
        let last_end = found[found.len() - 1].1;
        let tail = hay.len() - last_end;
        let new_mid = &out[first..out.len() - tail];
        let cs = hay[..first].chars().count();
        let ce = cs + hay[first..last_end].chars().count();
        let d = &mut self.cur().doc;
        let caret = d.sel.head.min(cs);
        d.replace(cs, ce, new_mid, EditKind::Other, Some(Sel::caret(caret)));
        d.break_undo_group();
        self.toast(format!("Replaced {} match{}", found.len(), if found.len() == 1 { "" } else { "es" }));
    }

    // ---------------- edit commands ----------------

    fn transform_selection(&mut self, f: impl Fn(&str) -> String) {
        let d = &mut self.cur().doc;
        if d.sel.is_empty() {
            return;
        }
        let s = d.sel;
        let t = f(&d.selected_text());
        let n = t.chars().count();
        d.replace(s.start(), s.end(), &t, EditKind::Other, Some(Sel::new(s.start(), s.start() + n)));
        d.break_undo_group();
    }

    fn transform_lines(&mut self, f: impl Fn(Vec<String>) -> Vec<String>) {
        let d = &mut self.cur().doc;
        let (start, end) = if d.sel.is_empty() || d.line_of(d.sel.start()) == d.line_of(d.sel.end()) {
            (0, d.len())
        } else {
            let l0 = d.line_of(d.sel.start());
            let l1 = d.line_of(d.sel.end());
            (d.line_start(l0), d.line_end(l1))
        };
        let text = d.rope.slice(start..end).to_string();
        let lines: Vec<String> = text.split('\n').map(|s| s.to_string()).collect();
        let new = f(lines).join("\n");
        if new != text {
            let n = new.chars().count();
            d.replace(start, end, &new, EditKind::Other, Some(Sel::new(start, start + n)));
            d.break_undo_group();
        }
    }

    fn insert_time_date(&mut self) {
        let now = chrono::Local::now();
        let s = now.format("%H:%M %d.%m.%Y").to_string();
        self.cur().doc.insert_text(&s);
        self.cur().doc.break_undo_group();
    }

    // ---------------- updates ----------------

    fn start_update_check(&mut self, manual: bool, delay: Duration) {
        if packaged() {
            if manual {
                self.toast("Updates come with \"Update FloppaOS\".".into());
            }
            return;
        }
        if self.upd.rx.is_some() {
            return;
        }
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            std::thread::sleep(delay);
            let _ = tx.send(update::check());
        });
        self.upd.rx = Some(rx);
        self.upd.manual = manual;
        if manual {
            self.upd.message = Some("Checking for updates...".into());
        }
    }

    /// The first start: may the app update itself? Until it is answered nothing is looked for.
    fn ask_updates(&mut self, ctx: &egui::Context) {
        if !self.settings.ask_updates() || packaged() {
            return;
        }
        let mut answer = None;
        egui::Modal::new(egui::Id::unique("ask-updates")).show(ctx, |ui| {
            ui.set_width(430.0);
            ui.label(RichText::new("Allow automatic updates?").size(18.0).strong());
            ui.add_space(6.0);
            ui.label("Yes: Floppa Notepad looks for a new version once a day and installs it by itself. It counts from the next start, nothing closes while you use it.");
            ui.add_space(4.0);
            ui.label("No: it never looks. You click Check now in the settings, see what is new, and decide.");
            ui.add_space(4.0);
            ui.label(RichText::new("Every update is checked before it replaces anything. You can change this any time in the settings.").weak().small());
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.add(Button::new(RichText::new("Yes, update automatically").color(Color32::WHITE)).fill(ACCENT)).clicked() {
                    answer = Some(true);
                }
                if ui.button("No, I update myself").clicked() {
                    answer = Some(false);
                }
            });
        });
        if let Some(yes) = answer {
            self.settings.check_updates = yes;
            self.settings.updates_asked = true;
            self.settings.save();
            if yes {
                self.start_update_check(false, Duration::ZERO);
            }
        }
    }

    fn poll_background(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.upd.rx {
            if let Ok(r) = rx.try_recv() {
                self.upd.rx = None;
                self.settings.last_update_check = chrono::Utc::now().timestamp();
                match r {
                    Ok(info) if update::newer(&info.version, crate::VERSION) && !self.upd.manual && self.settings.auto_update() => {
                        let (tx, rx) = channel();
                        let i = info.clone();
                        std::thread::spawn(move || {
                            let _ = tx.send(update::install(&i).map(|_| ()));
                        });
                        self.upd.quiet = Some((info, rx));
                    }
                    Ok(info) if update::newer(&info.version, crate::VERSION) => {
                        if self.upd.manual || info.version != self.settings.skipped_version {
                            self.upd.message = None;
                            self.upd.available = Some(info);
                        }
                    }
                    Ok(_) => {
                        if self.upd.manual {
                            self.upd.message = Some(format!("You have the newest version ({}).", crate::VERSION));
                        }
                    }
                    Err(e) => {
                        if self.upd.manual {
                            self.upd.message = Some(format!("Couldn't check for updates: {e}"));
                        }
                    }
                }
            } else {
                ctx.request_repaint_after(Duration::from_millis(300));
            }
        }
        if let Some(r) = self.upd.quiet.as_ref().map(|q| q.1.try_recv()) {
            match r {
                Ok(r) => {
                    let (info, _) = self.upd.quiet.take().unwrap();
                    match r {
                        Ok(()) => self.toast(format!("Version {} is in place. It counts from the next start", info.version)),
                        // by itself it didn't work: the bar offers it
                        Err(_) => self.upd.available = Some(info),
                    }
                }
                Err(_) => ctx.request_repaint_after(Duration::from_millis(500)),
            }
        }
        if let Some(rx) = &self.upd.installing {
            if let Ok(r) = rx.try_recv() {
                self.upd.installing = None;
                match r {
                    Ok(exe) => {
                        self.save_session();
                        self.settings.save();
                        crate::ipc::clear();
                        let _ = std::process::Command::new(exe).arg("--updated").spawn();
                        self.allow_close = true;
                        ctx.send_viewport_cmd(ViewportCommand::Close);
                    }
                    Err(e) => self.upd.message = Some(e),
                }
            } else {
                ctx.request_repaint_after(Duration::from_millis(200));
            }
        }
        if let Some(rx) = &self.sys_rx {
            if let Ok(v) = rx.try_recv() {
                self.sys.store_notepad = Some(v);
                self.sys_rx = None;
            } else {
                ctx.request_repaint_after(Duration::from_millis(300));
            }
        }
        if let Some(rx) = &self.sys_busy {
            if let Ok(r) = rx.try_recv() {
                self.sys_busy = None;
                match r {
                    Ok(msg) => self.toast(msg),
                    Err(e) => self.error("That didn't work", &e),
                }
                self.refresh_sys();
            } else {
                ctx.request_repaint_after(Duration::from_millis(200));
            }
        }
        // finished background loads
        let mut warn = None;
        for t in self.tabs.iter_mut() {
            if let Some(rx) = &t.loading {
                match rx.try_recv() {
                    Ok(Ok(d)) => {
                        if d.had_decode_errors {
                            warn = Some("Some bytes in this file weren't valid text and are shown as replacement characters.".to_string());
                        }
                        t.doc = d;
                        t.loading = None;
                    }
                    Ok(Err(e)) => {
                        t.loading = None;
                        warn = Some(format!("Couldn't open the file: {e}"));
                    }
                    Err(_) => ctx.request_repaint_after(Duration::from_millis(100)),
                }
            }
        }
        if let Some(w) = warn {
            self.toast(w);
        }
    }

    fn refresh_sys(&mut self) {
        self.sys = system::status();
        #[cfg(windows)]
        {
            let (tx, rx) = channel();
            std::thread::spawn(move || {
                let _ = tx.send(system::store_notepad_installed());
            });
            self.sys_rx = Some(rx);
        }
    }

    fn run_sys(&mut self, f: impl FnOnce() -> Result<String, String> + Send + 'static) {
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(f());
        });
        self.sys_busy = Some(rx);
    }

    // ---------------- shortcuts ----------------

    fn shortcuts(&mut self, ctx: &egui::Context) {
        let c = Modifiers::COMMAND;
        let cs = Modifiers::COMMAND | Modifiers::SHIFT;
        let hit = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(m, k)));
        if hit(cs, Key::N) {
            spawn_new_window();
        } else if hit(c, Key::N) || hit(c, Key::T) {
            self.new_tab();
        }
        if hit(c, Key::O) {
            self.open_dialog();
        }
        if hit(c, Key::P) {
            self.print();
        }
        if hit(cs, Key::M) && self.is_markdown(self.active) {
            let f = self.md_formatted();
            self.set_md_formatted(!f);
        }
        if hit(Modifiers::COMMAND | Modifiers::ALT, Key::S) {
            self.save_all();
        } else if hit(cs, Key::S) {
            let i = self.active;
            self.save_tab(i, true);
        } else if hit(c, Key::S) {
            let i = self.active;
            self.save_tab(i, false);
        }
        if hit(c, Key::W) || hit(c, Key::F4) {
            let i = self.active;
            self.request_close_tab(i);
        }
        if hit(c, Key::F) {
            self.open_find(false);
        }
        if hit(c, Key::H) {
            self.open_find(true);
        }
        if hit(c, Key::G) {
            self.goto_dialog();
        }
        if hit(Modifiers::SHIFT, Key::F3) {
            self.find_step(false);
        } else if hit(Modifiers::NONE, Key::F3) {
            self.find_step(true);
        }
        if hit(Modifiers::NONE, Key::F5) && self.page == Page::Editor {
            self.insert_time_date();
        }
        if hit(cs, Key::Tab) {
            self.active = (self.active + self.tabs.len() - 1) % self.tabs.len();
            self.editor.want_focus = true;
        } else if hit(c, Key::Tab) {
            self.active = (self.active + 1) % self.tabs.len();
            self.editor.want_focus = true;
        }
        if hit(cs, Key::PageUp) || hit(c, Key::PageUp) && false {
            self.active = (self.active + self.tabs.len() - 1) % self.tabs.len();
        }
        let nums = [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9];
        for (i, k) in nums.iter().enumerate() {
            if hit(c, *k) {
                self.active = if i == 8 { self.tabs.len() - 1 } else { i.min(self.tabs.len() - 1) };
                self.editor.want_focus = true;
            }
        }
        if hit(c, Key::Plus) || hit(c, Key::Equals) {
            self.zoom(1);
        }
        if hit(c, Key::Minus) {
            self.zoom(-1);
        }
        if hit(c, Key::Num0) {
            self.settings.zoom = 100;
        }
        if hit(Modifiers::ALT, Key::Z) {
            self.settings.word_wrap = !self.settings.word_wrap;
        }
        if hit(c, Key::Comma) {
            self.open_settings();
        }
        if self.find.open && ctx.input(|i| i.key_pressed(Key::Escape)) && self.dialogs.is_empty() {
            self.find.open = false;
            self.editor.want_focus = true;
        }
        if self.page == Page::Settings && ctx.input(|i| i.key_pressed(Key::Escape)) && self.dialogs.is_empty() {
            self.page = Page::Editor;
            self.editor.want_focus = true;
        }
    }

    fn goto_dialog(&mut self) {
        let d = &self.tabs[self.active].doc;
        let line = d.line_of(d.sel.head) + 1;
        self.dialogs.push(Dialog::GoTo { text: line.to_string(), bad: false, focus: true });
    }

    fn open_settings(&mut self) {
        self.page = Page::Settings;
        self.refresh_sys();
    }

    // ---------------- UI pieces ----------------

    fn tab_strip(&mut self, ui: &mut Ui) {
        let dark = ui.visuals().dark_mode;
        let h = 34.0;
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
        let painter = ui.painter_at(rect);
        let mut x = rect.left() + 6.0;
        let plus_w = 30.0;
        let gear_w = 34.0;
        let avail = rect.width() - plus_w - gear_w - 18.0;
        let n = self.tabs.len().max(1);
        let tab_w = (avail / n as f32).clamp(70.0, 220.0);
        let mut close_req = None;
        let mut activate = None;
        let mut middle_close = None;
        let text_col = ui.visuals().text_color();
        let weak = ui.visuals().weak_text_color();
        let active_fill = if dark { Color32::from_rgb(0x1E, 0x1F, 0x22) } else { Color32::WHITE };
        let hover_fill = if dark { Color32::from_rgb(0x22, 0x23, 0x27) } else { Color32::from_rgb(0xE8, 0xE8, 0xEA) };
        // scroll the strip so the active tab is visible when there are too many
        let visible_n = ((avail / tab_w).floor() as usize).max(1);
        let first = if self.active >= visible_n { self.active + 1 - visible_n } else { 0 };
        for (i, t) in self.tabs.iter().enumerate().skip(first) {
            if x + tab_w > rect.left() + avail + 6.0 {
                break;
            }
            let r = Rect::from_min_size(pos2(x, rect.top() + 4.0), vec2(tab_w - 4.0, h - 4.0));
            let resp = ui.interact(r, ui.scope_id().with(("tab", t.id)), Sense::click());
            let active = i == self.active;
            if active {
                painter.rect_filled(r, CornerRadius { nw: 8, ne: 8, sw: 0, se: 0 }, active_fill);
                painter.line_segment([pos2(r.left() + 8.0, r.top() + 1.0), pos2(r.right() - 8.0, r.top() + 1.0)], Stroke::new(2.0, ACCENT));
            } else if resp.hovered() {
                painter.rect_filled(r.shrink2(vec2(0.0, 2.0)), 6.0, hover_fill);
            }
            let close_r = Rect::from_center_size(pos2(r.right() - 14.0, r.center().y), vec2(20.0, 20.0));
            let close_resp = ui.interact(close_r, ui.scope_id().with(("close", t.id)), Sense::click());
            let dirty = t.doc.is_dirty() && !t.doc.is_empty_untitled();
            let title = if t.loading.is_some() { format!("{} (loading)", t.doc.title()) } else { t.doc.title() };
            let max_text = r.width() - 40.0;
            let g = painter.layout(title, FontId::proportional(13.5), if active { text_col } else { weak }, f32::INFINITY);
            let g = if g.size().x > max_text {
                let mut s: String = g.job.text.clone();
                loop {
                    s.pop();
                    let gg = painter.layout(format!("{s}..."), FontId::proportional(13.5), if active { text_col } else { weak }, f32::INFINITY);
                    if gg.size().x <= max_text || s.is_empty() {
                        break gg;
                    }
                }
            } else {
                g
            };
            painter.galley(pos2(r.left() + 12.0, r.center().y - g.size().y / 2.0), g, text_col);
            if close_resp.hovered() || (resp.hovered() && !dirty) || (active && !dirty) {
                if close_resp.hovered() {
                    painter.rect_filled(close_r, 4.0, if dark { Color32::from_rgb(0x3A, 0x3C, 0x42) } else { Color32::from_rgb(0xD8, 0xD8, 0xDC) });
                }
                draw_x(&painter, close_r.center(), 4.0, if close_resp.hovered() { text_col } else { weak });
            } else if dirty {
                painter.circle_filled(close_r.center(), 4.0, if active { ACCENT } else { weak });
            }
            if close_resp.clicked() {
                close_req = Some(i);
            } else if resp.clicked() {
                activate = Some(i);
            }
            if resp.middle_clicked() {
                middle_close = Some(i);
            }
            resp.on_hover_text(t.doc.path.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "Not saved yet".into()));
            x += tab_w;
        }
        // + new tab
        let pr = Rect::from_center_size(pos2(x + plus_w / 2.0, rect.center().y + 2.0), vec2(26.0, 26.0));
        let presp = ui.interact(pr, ui.scope_id().with("plus"), Sense::click());
        if presp.hovered() {
            painter.rect_filled(pr, 6.0, hover_fill);
        }
        draw_plus(&painter, pr.center(), 6.0, text_col);
        if presp.on_hover_text("New tab (Ctrl+N)").clicked() {
            self.new_tab();
        }
        // settings button on the far right
        let gr = Rect::from_center_size(pos2(rect.right() - gear_w / 2.0 - 4.0, rect.center().y + 2.0), vec2(28.0, 26.0));
        let gresp = ui.interact(gr, ui.scope_id().with("gear"), Sense::click());
        if gresp.hovered() || self.page == Page::Settings {
            painter.rect_filled(gr, 6.0, hover_fill);
        }
        draw_gear(&painter, gr.center(), text_col, if gresp.hovered() || self.page == Page::Settings { hover_fill } else { ui.visuals().panel_fill });
        if gresp.on_hover_text("Settings").clicked() {
            if self.page == Page::Settings {
                self.page = Page::Editor;
                self.editor.want_focus = true;
            } else {
                self.open_settings();
            }
        }
        if let Some(i) = activate {
            self.active = i;
            self.page = Page::Editor;
            self.editor.want_focus = true;
        }
        if let Some(i) = close_req.or(middle_close) {
            self.request_close_tab(i);
        }
    }

    fn menu_bar(&mut self, ui: &mut Ui) {
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| {
                if item(ui, "New tab", "Ctrl+N") {
                    self.new_tab();
                }
                if item(ui, "New window", "Ctrl+Shift+N") {
                    spawn_new_window();
                }
                if item(ui, "Open...", "Ctrl+O") {
                    self.open_dialog();
                }
                ui.menu_button("Recent files", |ui| {
                    let recent = self.settings.recent.clone();
                    if recent.is_empty() {
                        ui.label(RichText::new("Nothing yet").weak());
                    }
                    for p in recent {
                        if ui.button(p.display().to_string()).clicked() {
                            self.open_path(p);
                        }
                    }
                    if !self.settings.recent.is_empty() {
                        ui.separator();
                        if ui.button("Clear list").clicked() {
                            self.settings.recent.clear();
                        }
                    }
                });
                ui.separator();
                if item(ui, "Save", "Ctrl+S") {
                    let i = self.active;
                    self.save_tab(i, false);
                }
                if item(ui, "Save as...", "Ctrl+Shift+S") {
                    let i = self.active;
                    self.save_tab(i, true);
                }
                if item(ui, "Save all", "Ctrl+Alt+S") {
                    self.save_all();
                }
                ui.separator();
                if item(ui, "Print...", "Ctrl+P") {
                    self.print();
                }
                ui.separator();
                let has_path = self.tabs[self.active].doc.path.is_some();
                if ui.add_enabled(has_path, Button::new("Reload from disk")).clicked() {
                    let i = self.active;
                    if self.tabs[i].doc.is_dirty() {
                        self.toast("This tab has unsaved changes: save or undo them first.".into());
                    } else {
                        self.reload(i);
                    }
                }
                if ui.add_enabled(has_path, Button::new("Show in folder")).clicked() {
                    if let Some(p) = self.tabs[self.active].doc.path.clone() {
                        show_in_folder(&p);
                    }
                }
                ui.separator();
                if item(ui, "Close tab", "Ctrl+W") {
                    let i = self.active;
                    self.request_close_tab(i);
                }
                if ui.button("Close window").clicked() {
                    ui.ctx().send_viewport_cmd(ViewportCommand::Close);
                }
            });
            ui.menu_button("Edit", |ui| {
                let (can_undo, can_redo, has_sel) = {
                    let d = &self.tabs[self.active].doc;
                    (d.can_undo(), d.can_redo(), !d.sel.is_empty())
                };
                if ui.add_enabled(can_undo, Button::new("Undo").shortcut_text("Ctrl+Z")).clicked() {
                    self.cur().doc.undo();
                }
                if ui.add_enabled(can_redo, Button::new("Redo").shortcut_text("Ctrl+Y")).clicked() {
                    self.cur().doc.redo();
                }
                ui.separator();
                if item(ui, "Cut", "Ctrl+X") {
                    self.editor.want_focus = true;
                    ui.ctx().send_viewport_cmd(ViewportCommand::RequestCut);
                }
                if item(ui, "Copy", "Ctrl+C") {
                    self.editor.want_focus = true;
                    ui.ctx().send_viewport_cmd(ViewportCommand::RequestCopy);
                }
                if item(ui, "Paste", "Ctrl+V") {
                    self.editor.want_focus = true;
                    ui.ctx().send_viewport_cmd(ViewportCommand::RequestPaste);
                }
                if ui.add_enabled(has_sel, Button::new("Delete").shortcut_text("Del")).clicked() {
                    let d = &mut self.cur().doc;
                    let s = d.sel;
                    d.replace(s.start(), s.end(), "", EditKind::Other, None);
                }
                ui.separator();
                if item(ui, "Find...", "Ctrl+F") {
                    self.open_find(false);
                }
                if item(ui, "Find next", "F3") {
                    self.find_step(true);
                }
                if item(ui, "Find previous", "Shift+F3") {
                    self.find_step(false);
                }
                if item(ui, "Replace...", "Ctrl+H") {
                    self.open_find(true);
                }
                if item(ui, "Go to line...", "Ctrl+G") {
                    self.goto_dialog();
                }
                ui.separator();
                if item(ui, "Select all", "Ctrl+A") {
                    self.cur().doc.select_all();
                }
                if item(ui, "Time/Date", "F5") {
                    self.insert_time_date();
                }
                if item(ui, "Duplicate line", "Ctrl+D") {
                    let d = &mut self.cur().doc;
                    let l = d.line_of(d.sel.head);
                    let (ls, le) = (d.line_start(l), d.line_end(l));
                    let t = format!("\n{}", d.rope.slice(ls..le));
                    let h = d.sel.head - ls + le + 1;
                    d.replace(le, le, &t, EditKind::Other, Some(Sel::caret(h)));
                }
                ui.menu_button("Convert", |ui| {
                    if ui.add_enabled(has_sel, Button::new("UPPERCASE")).clicked() {
                        self.transform_selection(|s| s.to_uppercase());
                    }
                    if ui.add_enabled(has_sel, Button::new("lowercase")).clicked() {
                        self.transform_selection(|s| s.to_lowercase());
                    }
                    if ui.add_enabled(has_sel, Button::new("Title Case")).clicked() {
                        self.transform_selection(title_case);
                    }
                    ui.separator();
                    if ui.button("Sort lines A to Z").clicked() {
                        self.transform_lines(|mut l| {
                            l.sort_by_key(|a| a.to_lowercase());
                            l
                        });
                    }
                    if ui.button("Sort lines Z to A").clicked() {
                        self.transform_lines(|mut l| {
                            l.sort_by_key(|a| std::cmp::Reverse(a.to_lowercase()));
                            l
                        });
                    }
                    if ui.button("Remove duplicate lines").clicked() {
                        self.transform_lines(|l| {
                            let mut seen = std::collections::HashSet::new();
                            l.into_iter().filter(|x| seen.insert(x.clone())).collect()
                        });
                    }
                    if ui.button("Remove empty lines").clicked() {
                        self.transform_lines(|l| l.into_iter().filter(|x| !x.trim().is_empty()).collect());
                    }
                    if ui.button("Trim trailing spaces").clicked() {
                        self.transform_lines(|l| l.into_iter().map(|x| x.trim_end().to_string()).collect());
                    }
                    ui.label(RichText::new("Line tools work on the selected lines, or the whole file.").weak().small());
                });
            });
            ui.menu_button("View", |ui| {
                ui.menu_button("Zoom", |ui| {
                    if item(ui, "Zoom in", "Ctrl+Plus") {
                        self.zoom(1);
                    }
                    if item(ui, "Zoom out", "Ctrl+Minus") {
                        self.zoom(-1);
                    }
                    if item(ui, "Reset zoom", "Ctrl+0") {
                        self.settings.zoom = 100;
                    }
                });
                ui.checkbox(&mut self.settings.word_wrap, "Word wrap").on_hover_text("Alt+Z");
                ui.checkbox(&mut self.settings.line_numbers, "Line numbers");
                ui.checkbox(&mut self.settings.status_bar, "Status bar");
                ui.checkbox(&mut self.settings.spell_check, "Spell check");
                if self.is_markdown(self.active) {
                    let mut f = self.md_formatted();
                    if ui.checkbox(&mut f, "Formatted Markdown").on_hover_text("Ctrl+Shift+M").changed() {
                        self.set_md_formatted(f);
                    }
                }
                ui.checkbox(&mut self.settings.show_whitespace, "Show spaces and tabs");
                ui.checkbox(&mut self.settings.highlight_line, "Highlight current line");
                ui.separator();
                ui.label(RichText::new("Theme").weak());
                ui.radio_value(&mut self.settings.theme, ThemeChoice::System, "Use system setting");
                ui.radio_value(&mut self.settings.theme, ThemeChoice::Light, "Light");
                ui.radio_value(&mut self.settings.theme, ThemeChoice::Dark, "Dark");
            });
        });
    }

    fn find_bar(&mut self, ui: &mut Ui) {
        let mut changed = false;
        let mut go_next = false;
        let mut go_prev = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let fe = ui.add(egui::TextEdit::singleline(&mut self.find.query.text).hint_text("Find").desired_width(220.0).id(egui::Id::unique("find-field")));
            if self.find.focus {
                fe.request_focus();
                // select what's in the box so typing replaces it
                if let Some(mut st) = egui::TextEdit::load_state(ui.ctx(), fe.id) {
                    let n = self.find.query.text.chars().count();
                    st.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(n))));
                    st.store(ui.ctx(), fe.id);
                }
                self.find.focus = false;
            }
            if fe.changed() {
                changed = true;
            }
            if fe.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                if ui.input(|i| i.modifiers.shift) {
                    go_prev = true;
                } else {
                    go_next = true;
                }
                fe.request_focus();
            }
            let count = self.find.matches.len();
            let info = if let Some(e) = &self.find.error {
                RichText::new(e.clone()).color(Color32::from_rgb(0xE0, 0x55, 0x55))
            } else if self.find.query.text.is_empty() {
                RichText::new("").weak()
            } else if count == 0 {
                RichText::new("No results").weak()
            } else {
                let cur = self.current_match_index().map(|i| format!("{} of ", i + 1)).unwrap_or_default();
                RichText::new(format!("{cur}{}{}", count, if count >= MAX_MATCHES { "+" } else { "" })).weak()
            };
            if ui.add(Button::new("Previous")).on_hover_text("Shift+F3").clicked() {
                go_prev = true;
            }
            if ui.add(Button::new("Next")).on_hover_text("F3 or Enter").clicked() {
                go_next = true;
            }
            changed |= ui.toggle_value(&mut self.find.query.match_case, "Aa").on_hover_text("Match case").changed();
            changed |= ui.toggle_value(&mut self.find.query.whole_word, "Whole word").changed();
            changed |= ui.toggle_value(&mut self.find.query.regex, ".*").on_hover_text("Regular expression").changed();
            if self.tabs.len() > 1 {
                ui.toggle_value(&mut self.find.all_tabs, "All tabs").on_hover_text("Next and Previous also go through your other tabs");
            }
            ui.label(info);
            if self.find.all_tabs && self.tabs.len() > 1 && self.find.error.is_none() && !self.find.query.text.is_empty() {
                let o = self.other_tabs_count();
                if o > 0 {
                    ui.label(RichText::new(format!("+ {o} in other tabs")).weak());
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Close").on_hover_text("Esc").clicked() {
                    self.find.open = false;
                    self.editor.want_focus = true;
                }
                let label = if self.find.replace { "Hide replace" } else { "Replace" };
                if ui.button(label).clicked() {
                    self.find.replace = !self.find.replace;
                }
            });
        });
        if self.find.replace {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let re = ui.add(egui::TextEdit::singleline(&mut self.find.with).hint_text("Replace with").desired_width(220.0));
                if re.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    self.replace_one();
                    re.request_focus();
                }
                if ui.button("Replace").clicked() {
                    self.replace_one();
                }
                if ui.button("Replace all").clicked() {
                    self.replace_all();
                }
                if self.find.query.regex {
                    ui.label(RichText::new("Use $1, $2 for groups, \\n for a line break").weak().small());
                }
            });
        }
        if changed {
            self.find.key = None;
            self.refresh_matches();
            // jump to the first match at or after the caret while typing
            let pos = self.tabs[self.active].doc.sel.start();
            if let Some(&(s, e)) = self.find.matches.iter().find(|(s, _)| *s >= pos).or(self.find.matches.first()) {
                let d = &mut self.cur().doc;
                d.sel = Sel::new(s, e);
                d.reveal = true;
            }
        }
        if go_next {
            self.find_step(true);
        }
        if go_prev {
            self.find_step(false);
        }
    }

    fn status_bar(&mut self, ui: &mut Ui) {
        let i = self.active;
        let (line, col, sel_chars, rev, id, len, enc, eol, big) = {
            let d = &self.tabs[i].doc;
            let h = d.sel.head;
            let l = d.line_of(h);
            let col = h - d.line_start(l) + 1;
            let sel_chars = d.sel.end() - d.sel.start();
            (l + 1, col, sel_chars, d.revision, self.tabs[i].id, d.len(), d.encoding, d.eol, d.len() > 8 << 20)
        };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 18.0;
            ui.label(format!("Ln {line}, Col {col}"));
            if sel_chars > 0 {
                ui.label(format!("{sel_chars} selected"));
            }
            if !big {
                if self.counts_cache.map(|c| (c.0, c.1)) != Some((id, rev)) {
                    let (chars, words) = self.tabs[i].doc.counts();
                    self.counts_cache = Some((id, rev, chars, words));
                }
                let (_, _, chars, words) = self.counts_cache.unwrap();
                ui.label(format!("{} characters, {} words", fmt_num(chars), fmt_num(words)));
            } else {
                ui.label(format!("{} characters", fmt_num(len)));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if self.is_markdown(i) {
                    let f = self.md_formatted();
                    if ui.selectable_label(!f, "Plain text").on_hover_text("Edit the Markdown text").clicked() {
                        self.set_md_formatted(false);
                    }
                    if ui.selectable_label(f, "Formatted").on_hover_text("Show headings, bold text, lists and links (Ctrl+Shift+M)").clicked() {
                        self.set_md_formatted(true);
                    }
                }
                ui.menu_button(enc.label(), |ui| {
                    ui.label(RichText::new("Save with encoding").weak());
                    for e in Encoding::ALL {
                        if ui.selectable_label(enc == e, e.label()).clicked() {
                            self.cur().doc.encoding = e;
                            self.cur().doc.mark_dirty();
                            ui.close();
                        }
                    }
                });
                ui.menu_button(eol.label(), |ui| {
                    ui.label(RichText::new("Line endings").weak());
                    for e in LineEnding::ALL {
                        if ui.selectable_label(eol == e, e.label()).clicked() {
                            self.cur().doc.eol = e;
                            self.cur().doc.mark_dirty();
                            ui.close();
                        }
                    }
                });
                if ui.add(egui::Label::new(format!("{}%", self.settings.zoom)).sense(Sense::click())).on_hover_text("Click to reset zoom").clicked() {
                    self.settings.zoom = 100;
                }
            });
        });
    }

    fn settings_page(&mut self, ui: &mut Ui) {
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.add_space(14.0);
            let w = ui.available_width().min(760.0);
            let pad = ((ui.available_width() - w) / 2.0).max(16.0);
            egui::Frame::new().inner_margin(Margin { left: pad as i8, right: 16, top: 0, bottom: 24 }).show(ui, |ui| {
                ui.set_max_width(w);
                ui.horizontal(|ui| {
                    if ui.button("Back to editor").clicked() {
                        self.page = Page::Editor;
                        self.editor.want_focus = true;
                    }
                    ui.heading(RichText::new("Settings").strong());
                });
                ui.add_space(10.0);

                section(ui, "Appearance", |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Theme");
                        ui.selectable_value(&mut self.settings.theme, ThemeChoice::System, "System");
                        ui.selectable_value(&mut self.settings.theme, ThemeChoice::Light, "Light");
                        ui.selectable_value(&mut self.settings.theme, ThemeChoice::Dark, "Dark");
                    });
                    ui.horizontal(|ui| {
                        ui.label("Font");
                        egui::ComboBox::from_id_salt("font").selected_text(self.settings.font.clone()).show_ui(ui, |ui| {
                            for f in fonts::MONO_FONTS {
                                let available = f.files.is_empty() || fonts::find_font_file(f.files).is_some();
                                if available {
                                    ui.selectable_value(&mut self.settings.font, f.name.to_string(), f.name);
                                }
                            }
                        });
                        ui.label("Size");
                        ui.add(egui::DragValue::new(&mut self.settings.font_size).range(6.0..=72.0).speed(0.25).suffix(" pt"));
                    });
                    ui.horizontal(|ui| {
                        ui.label("Zoom");
                        let mut z = self.settings.zoom as f32;
                        if ui.add(egui::Slider::new(&mut z, 10.0..=500.0).suffix("%").step_by(5.0)).changed() {
                            self.settings.zoom = z as u32;
                        }
                    });
                    ui.checkbox(&mut self.settings.status_bar, "Show the status bar");
                });

                section(ui, "Editor", |ui| {
                    ui.checkbox(&mut self.settings.word_wrap, "Word wrap (long lines continue on the next row)");
                    ui.checkbox(&mut self.settings.line_numbers, "Line numbers");
                    ui.checkbox(&mut self.settings.highlight_line, "Highlight the line with the cursor");
                    ui.checkbox(&mut self.settings.show_whitespace, "Show spaces and tabs");
                    ui.checkbox(&mut self.settings.spell_check, "Spell check (red wavy line under words that look misspelled)");
                    if self.settings.spell_check {
                        if let Some(sp) = &self.spell {
                            if let Some(e) = &sp.failed {
                                ui.label(RichText::new(e.clone()).weak());
                            } else if !sp.langs.is_empty() {
                                let mut pick = sp.lang.clone();
                                egui::ComboBox::from_label("Spelling language").selected_text(pick.clone()).show_ui(ui, |ui| {
                                    for l in sp.langs.clone() {
                                        ui.selectable_value(&mut pick, l.clone(), l);
                                    }
                                });
                                if pick != sp.lang {
                                    self.settings.spell_lang = pick;
                                    self.spell = None; // restarts with the new language
                                    self.spell_sent = None;
                                }
                            }
                        }
                        ui.label(RichText::new(if cfg!(windows) { "Uses the spell checker built into Windows and the languages Windows has." } else { "Uses the dictionaries installed on this system (Hunspell)." }).weak().small());
                    }
                    ui.checkbox(&mut self.settings.auto_indent, "Keep the indentation on a new line");
                    ui.checkbox(&mut self.settings.caret_blink, "Blinking cursor");
                    ui.horizontal(|ui| {
                        ui.label("Tab width");
                        ui.add(egui::DragValue::new(&mut self.settings.tab_width).range(1..=16));
                        ui.checkbox(&mut self.settings.tabs_as_spaces, "Insert spaces instead of tabs");
                    });
                });

                section(ui, "Files", |ui| {
                    ui.checkbox(&mut self.settings.restore_session, "Reopen my tabs when I start the app, including unsaved text");
                    ui.label(RichText::new("With this on, closing the window never asks about unsaved changes: they're kept and come back next time.").weak().small());
                    ui.horizontal(|ui| {
                        ui.label("New files use");
                        egui::ComboBox::from_id_salt("newenc").selected_text(self.settings.new_file_encoding.label()).show_ui(ui, |ui| {
                            for e in Encoding::ALL {
                                ui.selectable_value(&mut self.settings.new_file_encoding, e, e.label());
                            }
                        });
                        let cur = self.settings.new_file_eol.map(|e| e.label()).unwrap_or("System default");
                        egui::ComboBox::from_id_salt("neweol").selected_text(cur).show_ui(ui, |ui| {
                            ui.selectable_value(&mut self.settings.new_file_eol, None, "System default");
                            for e in LineEnding::ALL {
                                ui.selectable_value(&mut self.settings.new_file_eol, Some(e), e.label());
                            }
                        });
                    });
                });

                self.integration_section(ui);

                section(ui, "Updates", |ui| {
                    if ui.checkbox(&mut self.settings.check_updates, "Update automatically (looks once a day, the new version counts from the next start)").changed() {
                        self.settings.updates_asked = true;
                    }
                    ui.horizontal(|ui| {
                        if ui.add_enabled(self.upd.rx.is_none(), Button::new("Check now")).clicked() {
                            self.start_update_check(true, Duration::ZERO);
                        }
                        if let Some(m) = &self.upd.message {
                            ui.label(m.clone());
                        }
                    });
                });

                section(ui, "About", |ui| {
                    ui.horizontal(|ui| {
                        let tex = app_icon(ui.ctx());
                        ui.add(egui::Image::new((tex.id(), vec2(48.0, 48.0))));
                        ui.vertical(|ui| {
                            ui.label(RichText::new(format!("Floppad {}", crate::VERSION)).strong().size(16.0));
                            ui.label("Fast, lightweight notepad. No AI, no account, no bloat.");
                            ui.label(RichText::new("Free and open source (MIT license). Made by KianFloppa.").weak());
                        });
                    });
                    ui.horizontal_wrapped(|ui| {
                        if ui.link("Website").clicked() {
                            system::open_url(crate::SITE);
                        }
                        if ui.link("Source code on GitHub").clicked() {
                            system::open_url(crate::GITHUB);
                        }
                        if ui.link("Report a problem").clicked() {
                            system::open_url(&format!("{}/issues", crate::GITHUB));
                        }
                    });
                    ui.add_space(4.0);
                    let b = Button::new(RichText::new("Support me on Patreon").color(Color32::WHITE).strong()).fill(ACCENT);
                    if ui.add(b).clicked() {
                        system::open_url(crate::PATREON);
                    }
                    ui.label(RichText::new("Floppad stays free. Support on Patreon helps me keep working on my projects.").weak().small());
                });
            });
        });
    }

    #[cfg(windows)]
    fn integration_section(&mut self, ui: &mut Ui) {
        let busy = self.sys_busy.is_some();
        section(ui, "Make it your notepad", |ui| {
            let st = self.sys.clone();
            row(ui, "1. Install", if st.installed { "Installed for this user." } else { "Copies the app to your programs folder, adds it to the Start menu and \"Open with\"." }, |ui| {
                let label = if st.installed && st.running_installed { "Reinstall" } else if st.installed { "Update installed copy" } else { "Install" };
                if ui.add_enabled(!busy, Button::new(label)).clicked() {
                    self.run_sys(|| system::install().map(|_| "Installed. Floppad is in your Start menu now.".to_string()));
                }
            });
            row(ui, "2. Default for text files", "Windows lets only you change the default app. This opens the right Settings page: pick Floppad for .txt.", |ui| {
                if ui.add_enabled(st.installed && !busy, Button::new("Open default apps")).clicked() {
                    system::open_default_apps();
                }
            });
            let red_text = if st.redirect_points_here {
                "On. Anything that starts notepad.exe opens Floppad."
            } else if st.notepad_redirected {
                "notepad.exe is already redirected to another program."
            } else {
                "Anything that starts notepad.exe (Run, scripts, other apps) opens Floppad instead. Needs admin once. Can be undone any time."
            };
            row(ui, "3. Replace notepad.exe", red_text, |ui| {
                if st.redirect_points_here {
                    if ui.add_enabled(!busy, Button::new("Undo")).clicked() {
                        self.dialogs.push(Dialog::Confirm {
                            title: "Give notepad.exe back to Windows?".into(),
                            text: "notepad.exe will open the Windows Notepad again.".into(),
                            ok: "Undo the replacement".into(),
                            action: ConfirmAction::Redirect(false),
                        });
                    }
                } else if ui.add_enabled(st.installed && !busy, Button::new("Replace")).clicked() {
                    self.dialogs.push(Dialog::Confirm {
                        title: "Replace notepad.exe?".into(),
                        text: "Windows will ask for admin permission once. Nothing of Windows is deleted: this sets the same redirect Notepad++ uses, and \"Undo\" here (or uninstalling Floppad) removes it again.".into(),
                        ok: "Replace".into(),
                        action: ConfirmAction::Redirect(true),
                    });
                }
            });
            let store = match st.store_notepad {
                None => "Checking...",
                Some(true) => "The Windows 11 Notepad app (with its AI writing tools) is installed. You can remove it for your user. It can be reinstalled any time.",
                Some(false) => "The Windows 11 Notepad app isn't installed for your user.",
            };
            row(ui, "4. Remove Windows Notepad app", store, |ui| {
                match st.store_notepad {
                    Some(true) => {
                        if ui.add_enabled(!busy, Button::new("Remove")).clicked() {
                            self.dialogs.push(Dialog::Confirm {
                                title: "Remove the Windows Notepad app?".into(),
                                text: "This uninstalls the Windows 11 Notepad app for your user. It saves almost no disk space; the point is getting its AI features and background updates out of the way. You can reinstall it from the Microsoft Store whenever you want.".into(),
                                ok: "Remove".into(),
                                action: ConfirmAction::RemoveStoreNotepad,
                            });
                        }
                    }
                    Some(false) => {
                        if ui.button("Reinstall it").clicked() {
                            system::reinstall_store_notepad();
                        }
                    }
                    None => {
                        ui.spinner();
                    }
                }
            });
            if busy {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Working...");
                });
            }
            ui.label(RichText::new("Uninstall any time from Windows Settings > Apps > Installed apps. That also undoes step 3.").weak().small());
        });
    }

    #[cfg(not(windows))]
    fn integration_section(&mut self, ui: &mut Ui) {
        let busy = self.sys_busy.is_some();
        section(ui, "Make it your notepad", |ui| {
            let st = self.sys.clone();
            if !packaged() { row(ui, "1. Install", if st.installed { "Installed in ~/.local/bin, with an app menu entry." } else { "Copies the app to ~/.local/bin and adds it to your app menu." }, |ui| {
                if ui.add_enabled(!busy, Button::new(if st.installed { "Reinstall" } else { "Install" })).clicked() {
                    self.run_sys(|| system::install().map(|_| "Installed. Floppad is in your app menu now.".to_string()));
                }
            }); }
            row(ui, "2. Default for text files", "Opens plain text files with Floppad (uses xdg-mime).", |ui| {
                if ui.add_enabled(!busy, Button::new("Make default")).clicked() {
                    self.run_sys(|| system::set_default_for_text().map(|_| "Floppad now opens text files.".to_string()));
                }
            });
            if st.installed && !packaged() {
                row(ui, "Uninstall", "Removes the app menu entry, icon and the copy in ~/.local/bin.", |ui| {
                    if ui.add_enabled(!busy, Button::new("Uninstall")).clicked() {
                        self.run_sys(|| system::uninstall().map(|_| "Uninstalled.".to_string()));
                    }
                });
            }
        });
    }

    fn dialogs_ui(&mut self, ctx: &egui::Context) {
        let Some(d) = self.dialogs.last_mut() else { return };
        let mut close = false;
        let mut action: Option<Box<dyn FnOnce(&mut App)>> = None;
        match d {
            Dialog::Unsaved { tab_id, quit_after } => {
                let (tab_id, quit_after) = (*tab_id, *quit_after);
                let name = self.tab_index(tab_id).map(|i| self.tabs[i].doc.title()).unwrap_or_default();
                modal(ctx, "unsaved", |ui| {
                    ui.label(RichText::new("Save changes?").strong().size(17.0));
                    ui.label(format!("\"{name}\" has changes that aren't saved."));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.add(Button::new(RichText::new("Save").color(Color32::WHITE)).fill(ACCENT)).clicked() {
                            close = true;
                            action = Some(Box::new(move |app: &mut App| {
                                if let Some(i) = app.tab_index(tab_id) {
                                    if app.save_tab(i, false) {
                                        app.close_tab_now(i);
                                        if quit_after {
                                            app.continue_quit();
                                        }
                                    }
                                }
                            }));
                        }
                        if ui.button("Don't save").clicked() {
                            close = true;
                            action = Some(Box::new(move |app: &mut App| {
                                if let Some(i) = app.tab_index(tab_id) {
                                    app.close_tab_now(i);
                                    if quit_after {
                                        app.continue_quit();
                                    }
                                }
                            }));
                        }
                        if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                            close = true;
                        }
                    });
                });
            }
            Dialog::GoTo { text, bad, focus } => {
                let total = self.tabs[self.active].doc.rope.len_lines();
                let mut go = None;
                modal(ctx, "goto", |ui| {
                    ui.label(RichText::new("Go to line").strong().size(17.0));
                    ui.label(RichText::new(format!("Line number (1 to {total})")).weak());
                    let r = ui.add(egui::TextEdit::singleline(text).desired_width(200.0));
                    if *focus {
                        r.request_focus();
                        *focus = false;
                    }
                    if *bad {
                        ui.label(RichText::new("That line doesn't exist.").color(Color32::from_rgb(0xE0, 0x55, 0x55)));
                    }
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    ui.horizontal(|ui| {
                        if ui.add(Button::new(RichText::new("Go").color(Color32::WHITE)).fill(ACCENT)).clicked() || enter {
                            match text.trim().parse::<usize>() {
                                Ok(n) if n >= 1 && n <= total => go = Some(n - 1),
                                _ => *bad = true,
                            }
                        }
                        if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                            close = true;
                        }
                    });
                });
                if let Some(l) = go {
                    close = true;
                    action = Some(Box::new(move |app: &mut App| {
                        let d = &mut app.cur().doc;
                        let p = d.line_start(l);
                        d.sel = Sel::caret(p);
                        d.reveal = true;
                        app.editor.want_focus = true;
                    }));
                }
            }
            Dialog::Message { title, text } => {
                let (t, x) = (title.clone(), text.clone());
                modal(ctx, "msg", |ui| {
                    ui.label(RichText::new(t).strong().size(17.0));
                    ui.label(x);
                    ui.add_space(8.0);
                    if ui.button("OK").clicked() || ui.input(|i| i.key_pressed(Key::Escape) || i.key_pressed(Key::Enter)) {
                        close = true;
                    }
                });
            }
            Dialog::AnsiLoss { tab_id, save_as } => {
                let (tab_id, save_as) = (*tab_id, *save_as);
                modal(ctx, "ansi", |ui| {
                    ui.label(RichText::new("Some characters would be lost").strong().size(17.0));
                    ui.label("This file is saved as ANSI, which can't store some characters in it (they'd turn into question marks). Save it as UTF-8 instead? UTF-8 works everywhere.");
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.add(Button::new(RichText::new("Save as UTF-8").color(Color32::WHITE)).fill(ACCENT)).clicked() {
                            close = true;
                            action = Some(Box::new(move |app: &mut App| {
                                if let Some(i) = app.tab_index(tab_id) {
                                    app.tabs[i].doc.encoding = Encoding::Utf8;
                                    app.save_tab_now(i, save_as);
                                }
                            }));
                        }
                        if ui.button("Save as ANSI anyway").clicked() {
                            close = true;
                            action = Some(Box::new(move |app: &mut App| {
                                if let Some(i) = app.tab_index(tab_id) {
                                    app.save_tab_now(i, save_as);
                                }
                            }));
                        }
                        if ui.button("Cancel").clicked() {
                            close = true;
                        }
                    });
                });
            }
            Dialog::Confirm { title, text, ok, action: act } => {
                let (t, x, o, act) = (title.clone(), text.clone(), ok.clone(), *act);
                modal(ctx, "confirm", |ui| {
                    ui.label(RichText::new(t).strong().size(17.0));
                    ui.label(x);
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.add(Button::new(RichText::new(o).color(Color32::WHITE)).fill(ACCENT)).clicked() {
                            close = true;
                            action = Some(Box::new(move |app: &mut App| app.confirm(act)));
                        }
                        if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                            close = true;
                        }
                    });
                });
            }
        }
        if close {
            self.dialogs.pop();
            if self.dialogs.is_empty() {
                self.editor.want_focus = true;
            }
        }
        if let Some(a) = action {
            a(self);
        }
    }

    #[allow(unused_variables)]
    fn confirm(&mut self, act: ConfirmAction) {
        #[cfg(windows)]
        match act {
            ConfirmAction::Redirect(on) => self.run_sys(move || {
                system::set_notepad_redirect(on).map(|_| if on { "Done: notepad.exe now opens Floppad.".into() } else { "Done: notepad.exe opens the Windows Notepad again.".into() })
            }),
            ConfirmAction::RemoveStoreNotepad => self.run_sys(|| system::remove_store_notepad().map(|_| "The Windows Notepad app was removed for your user.".into())),
        }
    }

    /// Quit flow when the session isn't kept: ask for each unsaved tab, then close.
    fn continue_quit(&mut self) {
        if let Some(t) = self.tabs.iter().find(|t| t.doc.is_dirty() && !t.doc.is_empty_untitled()) {
            let id = t.id;
            self.active = self.tab_index(id).unwrap();
            self.dialogs.push(Dialog::Unsaved { tab_id: id, quit_after: true });
        } else {
            self.allow_close = true;
            self.quit_ctx_close = true;
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, root: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = root.ctx().clone();
        self.apply_theme(&ctx);
        self.apply_fonts(&ctx);
        self.poll_background(&ctx);

        // files from other launches / drag and drop
        let incoming: Vec<PathBuf> = std::mem::take(&mut *self.inbox.lock().unwrap());
        for p in incoming {
            if p.as_os_str() == "::focus" {
                ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(ViewportCommand::Focus);
            } else {
                self.open_path(p);
            }
        }
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect());
        for p in dropped {
            self.open_path(p);
        }

        // file changed by another program?
        let focused_now = ctx.input(|i| i.viewport().focused.unwrap_or(true));
        if focused_now && !self.last_focus {
            for i in 0..self.tabs.len() {
                let t = &self.tabs[i];
                if let (Some(p), Some(old)) = (&t.doc.path, t.doc.disk_mtime) {
                    if let Ok(new) = std::fs::metadata(p).and_then(|m| m.modified()) {
                        if new != old {
                            if t.doc.is_dirty() {
                                self.tabs[i].changed_on_disk = true;
                            } else {
                                self.reload(i);
                            }
                        }
                    }
                }
            }
        }
        self.last_focus = focused_now;

        if self.dialogs.is_empty() {
            self.shortcuts(&ctx);
        }
        self.refresh_matches();
        if std::mem::take(&mut self.find.repaint_soon) {
            ctx.request_repaint_after(Duration::from_millis(520));
        }

        // ---- layout ----
        egui::Panel::top("tabs").frame(egui::Frame::new().fill(ctx.style_of(ctx.theme()).visuals.panel_fill).inner_margin(Margin { left: 0, right: 0, top: 2, bottom: 0 })).show(root, |ui| {
            self.tab_strip(ui);
        });
        egui::Panel::top("menu").frame(egui::Frame::new().fill(self.editor_style(&ctx).bg).inner_margin(Margin::symmetric(6, 2))).show(root, |ui| {
            self.menu_bar(ui);
        });
        let active_changed_on_disk = self.tabs[self.active].changed_on_disk;
        if active_changed_on_disk {
            egui::Panel::top("disk").frame(egui::Frame::new().fill(Color32::from_rgba_unmultiplied(0xF5, 0xA5, 0x24, 0x30)).inner_margin(Margin::symmetric(10, 6))).show(root, |ui| {
                ui.horizontal(|ui| {
                    ui.label("This file was changed by another program.");
                    if ui.button("Load the new version").clicked() {
                        let i = self.active;
                        self.reload(i);
                    }
                    if ui.button("Keep mine").clicked() {
                        let i = self.active;
                        self.tabs[i].changed_on_disk = false;
                        if let Some(p) = &self.tabs[i].doc.path {
                            self.tabs[i].doc.disk_mtime = std::fs::metadata(p).and_then(|m| m.modified()).ok();
                        }
                    }
                });
            });
        }
        self.ask_updates(&ctx);
        if let Some(info) = self.upd.available.clone() {
            let dark = ctx.style_of(ctx.theme()).visuals.dark_mode;
            let fill = if dark { Color32::from_rgb(0x2A, 0x2C, 0x31) } else { Color32::from_rgb(0xEC, 0xEE, 0xF1) };
            egui::Panel::top("update").frame(egui::Frame::new().fill(fill).inner_margin(Margin::symmetric(12, 6))).show(root, |ui| {
                ui.horizontal(|ui| {
                    // buttons first (right side), so they always stay visible; the text gets what's left
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if self.upd.installing.is_some() {
                            ui.spinner();
                            ui.label("Updating...");
                        } else {
                            if ui.button("Not now").clicked() {
                                self.settings.skipped_version = info.version.clone();
                                self.upd.available = None;
                            }
                            if ui.add(Button::new(RichText::new("Update and restart").color(Color32::WHITE)).fill(ACCENT)).clicked() {
                                let (tx, rx) = channel();
                                let inf = info.clone();
                                std::thread::spawn(move || {
                                    let _ = tx.send(update::install(&inf));
                                });
                                self.upd.installing = Some(rx);
                            }
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.label(RichText::new(format!("Update available: Floppad {}", info.version)).strong());
                            if !info.notes.is_empty() {
                                ui.add(egui::Label::new(RichText::new("What's new").weak().underline()).sense(egui::Sense::hover()).truncate())
                                    .on_hover_ui(|ui| {
                                        ui.set_max_width(420.0);
                                        ui.label(info.notes.clone());
                                    });
                            }
                        });
                    });
                });
                if let Some(m) = &self.upd.message {
                    ui.label(m.clone());
                }
            });
        }
        if self.find.open && self.page == Page::Editor {
            egui::Panel::top("find").frame(egui::Frame::new().fill(ctx.style_of(ctx.theme()).visuals.panel_fill).inner_margin(Margin::symmetric(10, 6))).show(root, |ui| {
                self.find_bar(ui);
            });
        }
        if self.settings.status_bar && self.page == Page::Editor {
            egui::Panel::bottom("status").frame(egui::Frame::new().fill(ctx.style_of(ctx.theme()).visuals.panel_fill).inner_margin(Margin::symmetric(12, 3))).show(root, |ui| {
                self.status_bar(ui);
            });
        }
        let est = self.editor_style(&ctx);
        egui::CentralPanel::default().frame(egui::Frame::new().fill(est.bg)).show(root, |ui| {
            if self.page == Page::Settings {
                self.settings_page(ui);
                return;
            }
            let i = self.active;
            if self.tabs[i].loading.is_some() {
                ui.centered_and_justified(|ui| {
                    ui.horizontal_centered(|ui| {
                        ui.spinner();
                        ui.label("Opening a big file...");
                    });
                });
                return;
            }
            if self.md_formatted() && !self.find.open {
                let key = (self.tabs[i].id, self.tabs[i].doc.revision);
                if self.md.as_ref().map(|m| m.key) != Some(key) {
                    let src = self.tabs[i].doc.rope.to_string();
                    self.md = Some(crate::markdown::parse(&src, key));
                }
                let v = ui.visuals();
                let colors = crate::markdown::Colors {
                    text: est.text,
                    weak: v.weak_text_color(),
                    accent: ACCENT,
                    code_bg: if v.dark_mode { Color32::from_gray(48) } else { Color32::from_gray(232) },
                    bold: false,
                };
                let base = est.font.size.max(12.0);
                if self.bold_font.is_none() {
                    // the new font only exists from the next frame on
                    self.bold_font = Some(false);
                    if fonts::add_bold(&ctx, &mut self.font_defs) {
                        ctx.request_repaint();
                    }
                } else if self.bold_font == Some(false) {
                    self.bold_font = Some(self.font_defs.families.contains_key(&egui::FontFamily::Name("bold".into())));
                }
                let colors = crate::markdown::Colors { bold: self.bold_font == Some(true), ..colors };
                if let Some(off) = crate::markdown::show(ui, self.md.as_ref().unwrap(), base, &colors) {
                    // double-click: edit the text right there
                    let d = &mut self.tabs[i].doc;
                    let ch = d.rope.byte_to_char(off.min(d.rope.len_bytes()));
                    d.sel = Sel::new(ch, ch);
                    d.reveal = true;
                    self.set_md_formatted(false);
                }
                return;
            }
            self.md = None;
            let matches = std::mem::take(&mut self.find.matches);
            let active = self.current_match_index_in(&matches);
            let modal_open = !self.dialogs.is_empty();
            if modal_open {
                // keep typing away from the editor while a dialog is up
                ui.disable();
            }
            self.spell_frame(ui.ctx());
            let out = self.editor.show(ui, &mut self.tabs[i].doc, &est, if self.find.open { &matches } else { &[] }, active);
            self.find.matches = matches;
            self.last_visible = out.visible;
            if let Some((idx, pos)) = out.right_click {
                let word = self.spell_bad.1.iter().find(|(s, e)| *s <= idx && idx <= *e).map(|&(s, e)| (s, e, self.tabs[i].doc.rope.slice(s..e).to_string()));
                if let (Some(w), Some(sp)) = (&word, &self.spell) {
                    sp.send(crate::spell::Req::Suggest(w.2.clone()));
                }
                self.ctx_menu = Some((idx, pos, word, None));
            }
            if out.zoom_steps != 0 {
                self.zoom(out.zoom_steps);
            }
            if out.changed {
                self.schedule_session();
            }
        });

        self.context_menu_ui(&ctx);
        self.dialogs_ui(&ctx);
        #[cfg(not(windows))]
        self.print_dialog_ui(&ctx);

        // toast
        if let Some((msg, t)) = &self.toast {
            let age = t.elapsed().as_secs_f32();
            if age > 3.5 {
                self.toast = None;
            } else {
                let msg = msg.clone();
                egui::Area::new(egui::Id::unique("toast")).anchor(egui::Align2::CENTER_BOTTOM, vec2(0.0, -40.0)).interactable(false).show(&ctx, |ui| {
                    egui::Frame::popup(ui.style()).inner_margin(Margin::symmetric(14, 8)).show(ui, |ui| {
                        ui.label(msg);
                    });
                });
                ctx.request_repaint_after(Duration::from_secs_f32(3.6 - age));
            }
        }

        // window title
        let t = &self.tabs[self.active];
        let title = format!("{}{} - Floppad", if t.doc.is_dirty() && !t.doc.is_empty_untitled() { "*" } else { "" }, t.doc.title());
        if title != self.title {
            ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
            self.title = title;
        }

        // settings + session autosave
        if self.settings != self.saved_settings {
            self.settings.save();
            self.saved_settings = self.settings.clone();
        }
        if let Some(due) = self.session_due {
            if Instant::now() >= due {
                self.session_due = None;
                self.save_session();
            } else {
                ctx.request_repaint_after(due - Instant::now());
            }
        }

        // closing the window
        if self.quit_ctx_close {
            self.quit_ctx_close = false;
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close {
            if self.settings.restore_session {
                self.save_session();
            } else if self.tabs.iter().any(|t| t.doc.is_dirty() && !t.doc.is_empty_untitled()) {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                if self.dialogs.is_empty() {
                    self.continue_quit();
                }
            } else {
                self.save_session();
            }
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_session();
        self.settings.save();
    }
}

impl App {
    fn current_match_index_in(&self, matches: &[(usize, usize)]) -> Option<(usize, usize)> {
        let s = self.tabs[self.active].doc.sel;
        matches.binary_search(&(s.start(), s.end())).ok().map(|i| matches[i])
    }
}

// ---------------- small helpers ----------------

fn item(ui: &mut Ui, label: &str, shortcut: &str) -> bool {
    ui.add(Button::new(label).shortcut_text(shortcut)).clicked()
}

fn section(ui: &mut Ui, title: &str, body: impl FnOnce(&mut Ui)) {
    ui.add_space(6.0);
    ui.label(RichText::new(title).strong().size(15.0));
    egui::Frame::group(ui.style()).corner_radius(10).inner_margin(Margin::same(14)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        body(ui);
    });
    ui.add_space(8.0);
}

fn row(ui: &mut Ui, title: &str, text: &str, right: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.set_max_width(ui.available_width() - 190.0);
            ui.label(RichText::new(title).strong());
            ui.label(RichText::new(text).weak());
        });
        ui.with_layout(Layout::right_to_left(Align::Center), right);
    });
    ui.add_space(6.0);
}

fn modal(ctx: &egui::Context, id: &str, body: impl FnOnce(&mut Ui)) {
    egui::Modal::new(egui::Id::unique(("modal", id))).show(ctx, |ui| {
        ui.set_max_width(420.0);
        body(ui);
    });
}

fn draw_x(p: &egui::Painter, c: egui::Pos2, r: f32, col: Color32) {
    let s = Stroke::new(1.4, col);
    p.line_segment([pos2(c.x - r, c.y - r), pos2(c.x + r, c.y + r)], s);
    p.line_segment([pos2(c.x - r, c.y + r), pos2(c.x + r, c.y - r)], s);
}

fn draw_plus(p: &egui::Painter, c: egui::Pos2, r: f32, col: Color32) {
    let s = Stroke::new(1.5, col);
    p.line_segment([pos2(c.x - r, c.y), pos2(c.x + r, c.y)], s);
    p.line_segment([pos2(c.x, c.y - r), pos2(c.x, c.y + r)], s);
}

/// A gear drawn with lines (no icon font: looks the same on every system).
fn draw_gear(p: &egui::Painter, c: egui::Pos2, col: Color32, bg: Color32) {
    let s = Stroke::new(2.2, col);
    for k in 0..8 {
        let a = k as f32 * std::f32::consts::TAU / 8.0;
        let (sn, cs) = a.sin_cos();
        p.line_segment([pos2(c.x + cs * 5.0, c.y + sn * 5.0), pos2(c.x + cs * 8.5, c.y + sn * 8.5)], s);
    }
    p.circle_filled(c, 6.0, col);
    p.circle_filled(c, 2.8, bg);
}

fn app_icon(ctx: &egui::Context) -> egui::TextureHandle {
    let id = egui::Id::unique("app-icon-tex");
    if let Some(t) = ctx.data(|d| d.get_temp::<egui::TextureHandle>(id)) {
        return t;
    }
    let rgba = include_bytes!("../assets/icon256.rgba");
    let img = egui::ColorImage::from_rgba_unmultiplied([256, 256], rgba);
    let t = ctx.load_texture("app-icon", img, egui::TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(id, t.clone()));
    t
}

fn fmt_num(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn title_case(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut start = true;
    for c in s.chars() {
        if c.is_alphanumeric() {
            if start {
                out.extend(c.to_uppercase());
            } else {
                out.extend(c.to_lowercase());
            }
            start = false;
        } else {
            out.push(c);
            start = true;
        }
    }
    out
}

fn char_to_byte(s: &str, ch: usize) -> usize {
    s.char_indices().nth(ch).map(|(b, _)| b).unwrap_or(s.len())
}

fn strip_unc(p: PathBuf) -> PathBuf {
    let s = p.display().to_string();
    match s.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC") => PathBuf::from(rest),
        _ => p,
    }
}

fn same_path(a: &Path, b: &Path) -> bool {
    if cfg!(windows) {
        a.display().to_string().to_lowercase() == b.display().to_string().to_lowercase()
    } else {
        a == b
    }
}

fn spawn_new_window() {
    if let Ok(exe) = crate::update::exe() {
        let _ = std::process::Command::new(exe).arg("--new-window").spawn();
    }
}

fn show_in_folder(p: &Path) {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("explorer.exe").arg(format!("/select,{}", p.display())).spawn();
    }
    #[cfg(not(windows))]
    {
        if let Some(d) = p.parent() {
            let _ = std::process::Command::new("xdg-open").arg(d).spawn();
        }
    }
}

/// See system::packaged (Linux only; Windows always updates itself).
fn packaged() -> bool {
    #[cfg(not(windows))]
    return system::packaged();
    #[cfg(windows)]
    false
}
