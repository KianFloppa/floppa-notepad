//! The text editor widget. Only the lines on screen are ever laid out or drawn,
//! so a 500 MB log file scrolls just as smoothly as a 5-line note.

use crate::doc::{Doc, EditKind, Sel};
use eframe::egui::{
    self, pos2, vec2, Color32, CursorIcon, Event, FontId, Id, Key, Modifiers, MouseWheelUnit, Pos2, Rect, Sense, Stroke,
    StrokeKind, Ui,
};
use std::collections::HashMap;
use std::time::Instant;

#[derive(Clone)]
pub struct Style {
    pub font: FontId,
    pub text: Color32,
    pub bg: Color32,
    pub gutter_bg: Color32,
    pub line_no: Color32,
    pub line_no_active: Color32,
    pub selection: Color32,
    pub current_line: Color32,
    pub caret: Color32,
    pub match_bg: Color32,
    pub match_active: Color32,
    pub whitespace: Color32,
    pub scrollbar: Color32,
    pub word_wrap: bool,
    pub line_numbers: bool,
    pub highlight_line: bool,
    pub show_whitespace: bool,
    pub tab_width: usize,
    pub tabs_as_spaces: bool,
    pub auto_indent: bool,
    pub caret_blink: bool,
}

#[derive(Default)]
pub struct Output {
    /// Ctrl + mouse wheel: +1 / -1 zoom steps
    pub zoom_steps: i32,
    pub focused: bool,
    pub changed: bool,
    /// char range of the lines on screen
    pub visible: (usize, usize),
    /// right-click: char index under the pointer and the screen position
    pub right_click: Option<(usize, Pos2)>,
}

/// One row on screen (a whole line, or a part of it when word wrap breaks it).
#[derive(Clone, Copy, Debug)]
struct VisRow {
    line: usize,
    /// char index of the line start in the document
    line_start: usize,
    /// chars of this row inside the line: [start, end)
    start: usize,
    end: usize,
    last_in_line: bool,
    y: f32,
}

/// Per-editor memory between frames (caches, click counting, IME text).
pub struct Editor {
    widths: HashMap<char, f32>,
    ascii: [f32; 128],
    width_font: Option<FontId>,
    /// rows of each line for the current revision / wrap width
    row_cache: HashMap<usize, Vec<(usize, usize)>>,
    row_cache_key: (u64, u64, u32, u32, usize),
    preedit: String,
    last_input: Instant,
    drag_anchor: Option<(usize, usize)>,
    drag_mode: DragMode,
    vbar_drag: Option<(f32, usize)>,
    hbar_drag: Option<(f32, f32)>,
    pub id: Id,
    pub want_focus: bool,
    max_line_px: f32,
    /// A char without a glyph in the loaded fonts was seen: the app loads fallback fonts once.
    pub missing_glyph: bool,
    /// misspelled words to underline (char ranges), set by the app before drawing
    pub spell: Vec<(usize, usize)>,
}

#[derive(Clone, Copy, PartialEq)]
enum DragMode {
    Char,
    Word,
    Line,
}

const LONG_LINE: usize = 3000;
const PAD_LEFT: f32 = 10.0;
const BAR: f32 = 12.0;

impl Editor {
    pub fn new() -> Self {
        Editor {
            widths: HashMap::new(),
            ascii: [0.0; 128],
            width_font: None,
            row_cache: HashMap::new(),
            row_cache_key: (0, u64::MAX, 0, 0, 0),
            preedit: String::new(),
            last_input: Instant::now(),
            drag_anchor: None,
            drag_mode: DragMode::Char,
            vbar_drag: None,
            hbar_drag: None,
            id: Id::unique("floppa-editor"),
            want_focus: true,
            max_line_px: 0.0,
            missing_glyph: false,
            spell: Vec::new(),
        }
    }

    /// Forget measured widths (after fonts changed).
    pub fn reset_fonts(&mut self) {
        self.width_font = None;
    }

    fn prepare_widths(&mut self, ctx: &egui::Context, font: &FontId) {
        if self.width_font.as_ref() != Some(font) {
            self.widths.clear();
            let f = font.clone();
            ctx.fonts_mut(|fonts| {
                for i in 0..128u8 {
                    self.ascii[i as usize] = fonts.glyph_width(&f, i as char);
                }
            });
            self.width_font = Some(font.clone());
            self.row_cache.clear();
        }
    }

    /// Glyph width of a char (tabs are handled separately).
    fn cw(&mut self, ctx: &egui::Context, c: char) -> f32 {
        if (c as u32) < 128 {
            let w = self.ascii[c as usize];
            return if (c as u32) < 32 { self.ascii[b' ' as usize] } else { w };
        }
        if let Some(w) = self.widths.get(&c) {
            return *w;
        }
        let f = self.width_font.clone().unwrap();
        let (w, has) = ctx.fonts_mut(|fonts| (fonts.glyph_width(&f, c), fonts.has_glyph(&f, c)));
        if !has && !c.is_whitespace() && !c.is_control() {
            self.missing_glyph = true;
        }
        self.widths.insert(c, w);
        w
    }

    fn tab_px(&self, st: &Style) -> f32 {
        self.ascii[b' ' as usize] * st.tab_width.max(1) as f32
    }

    /// Width of char `c` drawn at x position `x` (inside its row).
    fn adv(&mut self, ctx: &egui::Context, st: &Style, c: char, x: f32) -> f32 {
        if c == '\t' {
            let t = self.tab_px(st);
            ((x / t).floor() + 1.0) * t - x
        } else {
            self.cw(ctx, c)
        }
    }

    fn line_chars(doc: &Doc, line: usize) -> Vec<char> {
        let s = doc.line_start(line);
        let e = doc.line_end(line);
        doc.rope.slice(s..e).chars().collect()
    }

    /// Splits a line into screen rows when word wrap is on.
    fn rows_of(&mut self, ctx: &egui::Context, st: &Style, doc: &Doc, line: usize, wrap_w: Option<f32>) -> Vec<(usize, usize)> {
        let Some(wrap_w) = wrap_w else {
            return vec![(0, doc.line_len(line))];
        };
        let key = (doc.uid, doc.revision, wrap_w.to_bits(), st.font.size.to_bits(), st.tab_width);
        if key != self.row_cache_key {
            self.row_cache.clear();
            self.row_cache_key = key;
        }
        if let Some(r) = self.row_cache.get(&line) {
            return r.clone();
        }
        let chars = Self::line_chars(doc, line);
        let mut rows = Vec::new();
        let mut start = 0;
        let mut x = 0.0;
        let mut last_space: Option<usize> = None;
        let mut i = 0;
        while i < chars.len() {
            let c = chars[i];
            let w = self.adv(ctx, st, c, x);
            if x + w > wrap_w && i > start {
                // break after the last space in this row if there is one (word wrap), else mid-word
                let brk = match last_space {
                    Some(sp) if sp + 1 > start && sp + 1 <= i => sp + 1,
                    _ => i,
                };
                rows.push((start, brk));
                start = brk;
                last_space = None;
                // re-measure from the new row start
                x = 0.0;
                i = start;
                continue;
            }
            if c == ' ' || c == '\t' {
                last_space = Some(i);
            }
            x += w;
            i += 1;
        }
        rows.push((start, chars.len()));
        if self.row_cache.len() > 20000 {
            self.row_cache.clear();
        }
        self.row_cache.insert(line, rows.clone());
        rows
    }

    /// x position of `col` inside a row starting at `row_start` (both in line chars).
    fn x_in_row(&mut self, ctx: &egui::Context, st: &Style, doc: &Doc, ls: usize, row_start: usize, col: usize) -> f32 {
        let mut x = 0.0;
        if col <= row_start {
            return 0.0;
        }
        for c in doc.rope.slice(ls + row_start..ls + col).chars() {
            x += self.adv(ctx, st, c, x);
        }
        x
    }

    /// Column (line chars) nearest to pixel `x` in the row [rs, re).
    fn col_at_x(&mut self, ctx: &egui::Context, st: &Style, doc: &Doc, ls: usize, rs: usize, re: usize, target: f32) -> usize {
        let mut x = 0.0;
        let mut col = rs;
        for c in doc.rope.slice(ls + rs..ls + re).chars() {
            let w = self.adv(ctx, st, c, x);
            if x + w / 2.0 > target {
                return col;
            }
            x += w;
            col += 1;
        }
        re
    }

    /// Which row of its line a caret at line column `col` sits in.
    fn row_index(rows: &[(usize, usize)], col: usize) -> usize {
        for (i, (s, e)) in rows.iter().enumerate() {
            if col >= *s && (col < *e || i + 1 == rows.len()) {
                return i;
            }
        }
        rows.len().saturating_sub(1)
    }

    pub fn show(&mut self, ui: &mut Ui, doc: &mut Doc, st: &Style, matches: &[(usize, usize)], active_match: Option<(usize, usize)>) -> Output {
        let ctx = ui.ctx().clone();
        let mut out = Output::default();
        self.prepare_widths(&ctx, &st.font);
        let row_h = ctx.fonts_mut(|f| f.row_height(&st.font)).ceil();
        let digit_w = self.ascii[b'0' as usize];
        let space_w = self.ascii[b' ' as usize];

        let full = ui.available_rect_before_wrap();
        let resp = ui.interact(full, self.id, Sense::click_and_drag());
        if self.want_focus {
            ui.memory_mut(|m| m.request_focus(self.id));
            self.want_focus = false;
        }
        if resp.clicked() || resp.drag_started() {
            ui.memory_mut(|m| m.request_focus(self.id));
        }
        let focused = ui.memory(|m| m.has_focus(self.id));
        out.focused = focused;
        if focused {
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(self.id, egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: false })
            });
        }

        let total_lines = doc.rope.len_lines();
        let gutter_w = if st.line_numbers { (digits(total_lines).max(3) as f32) * digit_w + 18.0 } else { 0.0 };
        let has_hbar = !st.word_wrap;
        let text_rect = Rect::from_min_max(
            pos2(full.left() + gutter_w + PAD_LEFT, full.top()),
            pos2(full.right() - BAR, full.bottom() - if has_hbar { BAR } else { 0.0 }),
        );
        let wrap_w = if st.word_wrap { Some((text_rect.width() - space_w).max(space_w * 4.0)) } else { None };
        let visible_rows = ((text_rect.height() / row_h).floor() as usize).max(1);

        if resp.hovered() {
            ctx.set_cursor_icon(CursorIcon::Text);
        }

        // ---------- keyboard ----------
        let mut text_changed = false;
        if focused {
            let events = ui.input(|i| i.events.clone());
            for ev in events {
                match ev {
                    Event::Text(t) => {
                        let t: String = t.chars().filter(|c| !c.is_control()).collect();
                        if !t.is_empty() {
                            doc.insert_text(&t);
                            text_changed = true;
                        }
                    }
                    Event::Ime(egui::ImeEvent::Preedit { text, .. }) => {
                        self.preedit = text;
                    }
                    Event::Ime(egui::ImeEvent::Commit(t)) => {
                        self.preedit.clear();
                        if !t.is_empty() {
                            doc.insert_text(&t);
                            text_changed = true;
                        }
                    }
                    Event::Copy => {
                        if !doc.sel.is_empty() {
                            ctx.copy_text(doc.selected_text());
                        } else {
                            // like VS Code: copy the whole line when nothing is selected
                            let l = doc.line_of(doc.sel.head);
                            let s = doc.line_start(l);
                            let e = (doc.line_end(l) + 1).min(doc.len());
                            let mut t = doc.rope.slice(s..e).to_string();
                            if !t.ends_with('\n') {
                                t.push('\n');
                            }
                            ctx.copy_text(t);
                        }
                    }
                    Event::Cut => {
                        if !doc.sel.is_empty() {
                            ctx.copy_text(doc.selected_text());
                            let s = doc.sel;
                            doc.replace(s.start(), s.end(), "", EditKind::Other, None);
                        } else {
                            let l = doc.line_of(doc.sel.head);
                            let s = doc.line_start(l);
                            let e = (doc.line_end(l) + 1).min(doc.len());
                            let mut t = doc.rope.slice(s..e).to_string();
                            if !t.ends_with('\n') {
                                t.push('\n');
                            }
                            ctx.copy_text(t);
                            doc.replace(s, e, "", EditKind::Other, None);
                        }
                        text_changed = true;
                    }
                    Event::Paste(t) => {
                        let t = t.replace("\r\n", "\n").replace('\r', "\n");
                        let s = doc.sel;
                        doc.replace(s.start(), s.end(), &t, EditKind::Other, None);
                        doc.break_undo_group();
                        text_changed = true;
                    }
                    Event::Key { key, pressed: true, modifiers, .. } => {
                        if self.key(&ctx, st, doc, key, modifiers, wrap_w, visible_rows) {
                            text_changed = true;
                        }
                    }
                    _ => {}
                }
            }
        }
        if text_changed {
            self.last_input = Instant::now();
            out.changed = true;
        }

        // ---------- mouse wheel ----------
        if resp.hovered() || resp.contains_pointer() {
            let wheel: Vec<(MouseWheelUnit, egui::Vec2, Modifiers)> = ui.input(|i| {
                i.events
                    .iter()
                    .filter_map(|e| match e {
                        Event::MouseWheel { unit, delta, modifiers, .. } => Some((*unit, *delta, *modifiers)),
                        _ => None,
                    })
                    .collect()
            });
            for (unit, delta, m) in wheel {
                let rows = match unit {
                    MouseWheelUnit::Line => delta.y * 3.0,
                    MouseWheelUnit::Point => delta.y / row_h,
                    MouseWheelUnit::Page => delta.y * visible_rows as f32,
                };
                if m.command {
                    if delta.y > 0.0 {
                        out.zoom_steps += 1;
                    } else if delta.y < 0.0 {
                        out.zoom_steps -= 1;
                    }
                    continue;
                }
                if m.shift && !st.word_wrap {
                    doc.scroll_x = (doc.scroll_x - rows * space_w * 4.0 / 3.0).max(0.0);
                } else {
                    let dx = match unit {
                        MouseWheelUnit::Line => delta.x * space_w * 3.0,
                        MouseWheelUnit::Point => delta.x,
                        MouseWheelUnit::Page => delta.x * text_rect.width(),
                    };
                    if !st.word_wrap && dx != 0.0 {
                        doc.scroll_x = (doc.scroll_x - dx).max(0.0);
                    }
                    let n = rows.round() as i64;
                    if n != 0 {
                        self.scroll_rows(&ctx, st, doc, -n, wrap_w);
                    }
                }
            }
        }

        // ---------- keep caret visible ----------
        if doc.reveal {
            doc.reveal = false;
            self.reveal_caret(&ctx, st, doc, wrap_w, visible_rows, text_rect.width());
        }
        // never scroll past the end (leave the last line at the bottom... plus half a screen like Notepad)
        let last = total_lines.saturating_sub(1);
        if doc.top_line > last {
            doc.top_line = last;
            doc.top_row = 0;
        }

        // ---------- build visible rows ----------
        let mut rows: Vec<VisRow> = Vec::with_capacity(visible_rows + 2);
        {
            let mut line = doc.top_line;
            let mut first_row = doc.top_row;
            let mut y = text_rect.top();
            while line < total_lines && y < text_rect.bottom() {
                let lrows = self.rows_of(&ctx, st, doc, line, wrap_w);
                let ls = doc.line_start(line);
                if first_row >= lrows.len() {
                    first_row = lrows.len() - 1;
                }
                for (ri, (s, e)) in lrows.iter().enumerate().skip(first_row) {
                    rows.push(VisRow { line, line_start: ls, start: *s, end: *e, last_in_line: ri + 1 == lrows.len(), y });
                    y += row_h;
                    if y >= text_rect.bottom() {
                        break;
                    }
                }
                first_row = 0;
                line += 1;
            }
        }

        if let (Some(f), Some(l)) = (rows.first(), rows.last()) {
            out.visible = (f.line_start, doc.line_end(l.line));
        }

        // ---------- scrollbars ----------
        let vbar = Rect::from_min_max(pos2(full.right() - BAR, full.top()), pos2(full.right(), full.bottom() - if has_hbar { BAR } else { 0.0 }));
        let vbar_resp = ui.interact(vbar, self.id.with("vbar"), Sense::click_and_drag());
        let max_top = total_lines.saturating_sub(1).max(0);
        let frac_vis = (visible_rows as f32 / (total_lines + visible_rows / 2).max(1) as f32).min(1.0);
        let thumb_h = (vbar.height() * frac_vis).max(24.0).min(vbar.height());
        let track = vbar.height() - thumb_h;
        let pos_frac = if max_top == 0 { 0.0 } else { doc.top_line as f32 / max_top as f32 };
        let thumb = Rect::from_min_size(pos2(vbar.left() + 2.0, vbar.top() + track * pos_frac), vec2(BAR - 4.0, thumb_h));
        if vbar_resp.drag_started() || vbar_resp.clicked() {
            if let Some(p) = vbar_resp.interact_pointer_pos() {
                if thumb.contains(p) {
                    self.vbar_drag = Some((p.y, doc.top_line));
                } else if track > 0.0 {
                    let f = ((p.y - vbar.top() - thumb_h / 2.0) / track).clamp(0.0, 1.0);
                    doc.top_line = (f * max_top as f32).round() as usize;
                    doc.top_row = 0;
                    self.vbar_drag = Some((p.y, doc.top_line));
                }
            }
        }
        if vbar_resp.dragged() {
            if let (Some((y0, l0)), Some(p)) = (self.vbar_drag, vbar_resp.interact_pointer_pos()) {
                if track > 0.0 {
                    let d = (p.y - y0) / track * max_top as f32;
                    doc.top_line = (l0 as f32 + d).round().clamp(0.0, max_top as f32) as usize;
                    doc.top_row = 0;
                }
            }
        } else {
            self.vbar_drag = None;
        }

        let mut hbar_info = None;
        if has_hbar {
            let hbar = Rect::from_min_max(pos2(text_rect.left() - PAD_LEFT, full.bottom() - BAR), pos2(full.right() - BAR, full.bottom()));
            // widest line seen on screen so far decides the scroll range (measuring a whole huge file would be slow)
            let content = (self.max_line_px + space_w * 8.0).max(doc.scroll_x + text_rect.width());
            let hresp = ui.interact(hbar, self.id.with("hbar"), Sense::click_and_drag());
            let frac = (text_rect.width() / content).min(1.0);
            let tw = (hbar.width() * frac).max(24.0);
            let htrack = hbar.width() - tw;
            let max_x = (content - text_rect.width()).max(0.0);
            if doc.scroll_x > max_x && self.max_line_px > 0.0 {
                doc.scroll_x = max_x;
            }
            let hf = if max_x <= 0.0 { 0.0 } else { doc.scroll_x / max_x };
            let hthumb = Rect::from_min_size(pos2(hbar.left() + htrack * hf, hbar.top() + 2.0), vec2(tw, BAR - 4.0));
            if hresp.drag_started() || hresp.clicked() {
                if let Some(p) = hresp.interact_pointer_pos() {
                    if !hthumb.contains(p) && htrack > 0.0 {
                        doc.scroll_x = ((p.x - hbar.left() - tw / 2.0) / htrack).clamp(0.0, 1.0) * max_x;
                    }
                    self.hbar_drag = Some((p.x, doc.scroll_x));
                }
            }
            if hresp.dragged() {
                if let (Some((x0, s0)), Some(p)) = (self.hbar_drag, hresp.interact_pointer_pos()) {
                    if htrack > 0.0 {
                        doc.scroll_x = (s0 + (p.x - x0) / htrack * max_x).clamp(0.0, max_x);
                    }
                }
            } else {
                self.hbar_drag = None;
            }
            if max_x > 0.0 {
                hbar_info = Some(hthumb);
            }
        }

        // ---------- right-click ----------
        if resp.secondary_clicked() {
            if let Some(p) = resp.interact_pointer_pos() {
                let hit = self.hit(&ctx, st, doc, &rows, text_rect, p, wrap_w);
                // like Notepad: right-clicking outside the selection moves the caret there
                if doc.sel.is_empty() || hit < doc.sel.start() || hit > doc.sel.end() {
                    doc.sel = Sel::new(hit, hit);
                }
                ui.memory_mut(|m| m.request_focus(self.id));
                out.right_click = Some((hit, p));
            }
        }

        // ---------- mouse selection ----------
        let pointer = resp.interact_pointer_pos();
        if let Some(p) = pointer {
            let pressed_now = resp.drag_started() || ui.input(|i| i.pointer.primary_pressed()) && resp.contains_pointer();
            if pressed_now || resp.clicked() || resp.dragged() {
                let hit = self.hit(&ctx, st, doc, &rows, text_rect, p, wrap_w);
                let (dbl, tpl) = (resp.double_clicked(), resp.triple_clicked());
                let shift = ui.input(|i| i.modifiers.shift);
                if tpl {
                    let l = doc.line_of(hit);
                    let s = doc.line_start(l);
                    let e = (doc.line_end(l) + 1).min(doc.len());
                    doc.sel = Sel::new(s, e);
                    self.drag_mode = DragMode::Line;
                    self.drag_anchor = Some((s, e));
                } else if dbl {
                    let (a, b) = doc.word_at(hit);
                    doc.sel = Sel::new(a, b);
                    self.drag_mode = DragMode::Word;
                    self.drag_anchor = Some((a, b));
                } else if pressed_now && !resp.dragged() || resp.drag_started() {
                    if shift {
                        doc.sel.head = hit;
                    } else {
                        doc.sel = Sel::caret(hit);
                    }
                    if !resp.drag_started() || self.drag_anchor.is_none() {
                        self.drag_mode = DragMode::Char;
                        self.drag_anchor = Some((doc.sel.anchor, doc.sel.anchor));
                    }
                    doc.want_x = None;
                    doc.break_undo_group();
                } else if resp.dragged() {
                    let (a0, a1) = self.drag_anchor.unwrap_or((doc.sel.anchor, doc.sel.anchor));
                    match self.drag_mode {
                        DragMode::Char => doc.sel.head = hit,
                        DragMode::Word => {
                            let (w0, w1) = doc.word_at(hit);
                            doc.sel = if hit < a0 { Sel::new(a1, w0) } else { Sel::new(a0, w1.max(a1)) };
                        }
                        DragMode::Line => {
                            let l = doc.line_of(hit);
                            let s = doc.line_start(l);
                            let e = (doc.line_end(l) + 1).min(doc.len());
                            doc.sel = if s < a0 { Sel::new(a1, s) } else { Sel::new(a0, e) };
                        }
                    }
                    // auto scroll while dragging outside the text
                    if p.y < text_rect.top() {
                        self.scroll_rows(&ctx, st, doc, -1, wrap_w);
                        ctx.request_repaint();
                    } else if p.y > text_rect.bottom() {
                        self.scroll_rows(&ctx, st, doc, 1, wrap_w);
                        ctx.request_repaint();
                    }
                    if !st.word_wrap {
                        if p.x > text_rect.right() {
                            doc.scroll_x += space_w * 2.0;
                            ctx.request_repaint();
                        } else if p.x < text_rect.left() && doc.scroll_x > 0.0 {
                            doc.scroll_x = (doc.scroll_x - space_w * 2.0).max(0.0);
                            ctx.request_repaint();
                        }
                    }
                }
                self.last_input = Instant::now();
            }
        }
        // middle click on Linux pastes the primary selection
        // (egui delivers it as MiddleClickPaste; plain paste is enough here)

        // ---------- paint ----------
        let painter = ui.painter_at(full);
        painter.rect_filled(full, 0.0, st.bg);
        if gutter_w > 0.0 {
            painter.rect_filled(Rect::from_min_max(full.min, pos2(full.left() + gutter_w, full.bottom())), 0.0, st.gutter_bg);
        }
        let text_painter = painter.with_clip_rect(Rect::from_min_max(pos2(text_rect.left() - PAD_LEFT, full.top()), pos2(text_rect.right(), text_rect.bottom())));
        let caret_line = doc.line_of(doc.sel.head);
        let sel = doc.sel;
        let x0 = text_rect.left() - doc.scroll_x;
        let mut caret_pos: Option<Pos2> = None;
        let mut widest = self.max_line_px;

        for r in &rows {
            let row_rect = Rect::from_min_size(pos2(text_rect.left() - PAD_LEFT, r.y), vec2(text_rect.width() + PAD_LEFT, row_h));
            if st.highlight_line && r.line == caret_line && sel.is_empty() {
                text_painter.rect_filled(row_rect, 0.0, st.current_line);
            }
            let abs_s = r.line_start + r.start;
            let abs_e = r.line_start + r.end;
            let row_len = r.end - r.start;

            // which chars of this row are drawn (long lines: only the part on screen)
            let (draw_s, draw_x) = if !st.word_wrap && row_len > LONG_LINE && doc.scroll_x > 0.0 {
                let mut x = 0.0;
                let mut c_i = r.start;
                for c in doc.rope.slice(abs_s..abs_e).chars() {
                    let w = self.adv(&ctx, st, c, x);
                    if x + w >= doc.scroll_x - space_w * 8.0 {
                        break;
                    }
                    x += w;
                    c_i += 1;
                }
                (c_i, x)
            } else {
                (r.start, 0.0)
            };

            // measure the drawn chars and collect segments (split at tabs)
            let mut x = draw_x;
            let mut xs: Vec<f32> = Vec::new(); // x of every drawn char + end
            let mut segs: Vec<(f32, String)> = Vec::new();
            let mut cur = String::new();
            let mut cur_x = x;
            let mut ws_marks: Vec<(f32, bool)> = Vec::new();
            let limit_x = doc.scroll_x + text_rect.width() + space_w * 8.0;
            let mut drawn_end = draw_s;
            for c in doc.rope.slice(r.line_start + draw_s..abs_e).chars() {
                if x > limit_x && !st.word_wrap {
                    break;
                }
                xs.push(x);
                let w = self.adv(&ctx, st, c, x);
                if c == '\t' {
                    if !cur.is_empty() {
                        segs.push((cur_x, std::mem::take(&mut cur)));
                    }
                    if st.show_whitespace {
                        ws_marks.push((x, true));
                    }
                    cur_x = x + w;
                } else {
                    if cur.is_empty() {
                        cur_x = x;
                    }
                    if st.show_whitespace && c == ' ' {
                        ws_marks.push((x, false));
                    }
                    cur.push(if (c as u32) < 32 { ' ' } else { c });
                }
                x += w;
                drawn_end += 1;
            }
            xs.push(x);
            if !cur.is_empty() {
                segs.push((cur_x, cur));
            }
            if drawn_end == r.end && x > widest {
                widest = x;
            }
            let col_x = |col: usize| -> Option<f32> {
                if col < draw_s || col > drawn_end {
                    None
                } else {
                    Some(xs[col - draw_s])
                }
            };

            // search matches
            for &(ms, me) in matches.iter() {
                if me <= abs_s || ms >= abs_e.max(abs_s + 1) {
                    continue;
                }
                let a = ms.max(abs_s) - r.line_start;
                let b = me.min(abs_e) - r.line_start;
                if let (Some(xa), Some(xb)) = (col_x(a.max(draw_s)), col_x(b.min(drawn_end))) {
                    let col = if Some((ms, me)) == active_match { st.match_active } else { st.match_bg };
                    text_painter.rect_filled(Rect::from_min_max(pos2(x0 + xa, r.y), pos2(x0 + xb.max(xa + 2.0), r.y + row_h)), 2.0, col);
                }
            }

            // selection
            if !sel.is_empty() {
                let (ss, se) = (sel.start(), sel.end());
                let row_end_incl = if r.last_in_line { abs_e + 1 } else { abs_e };
                if se > abs_s && ss < row_end_incl {
                    let a = ss.max(abs_s) - r.line_start;
                    let b_abs = se.min(abs_e);
                    let b = b_abs - r.line_start;
                    let xa = col_x(a.clamp(draw_s, drawn_end)).unwrap_or(0.0);
                    let mut xb = col_x(b.clamp(draw_s, drawn_end)).unwrap_or(x);
                    if r.last_in_line && se > abs_e {
                        xb += space_w * 0.6; // selected line break
                    }
                    text_painter.rect_filled(Rect::from_min_max(pos2(x0 + xa, r.y), pos2(x0 + xb, r.y + row_h)), 0.0, st.selection);
                }
            }

            // whitespace marks
            for (wx, is_tab) in ws_marks {
                if is_tab {
                    let y = r.y + row_h / 2.0;
                    text_painter.line_segment([pos2(x0 + wx + 2.0, y), pos2(x0 + wx + self.tab_px(st) * 0.6, y)], Stroke::new(1.0, st.whitespace));
                } else {
                    text_painter.circle_filled(pos2(x0 + wx + space_w / 2.0, r.y + row_h / 2.0), 1.2, st.whitespace);
                }
            }

            // text
            for (sx, s) in segs {
                let g = text_painter.layout_no_wrap(s, st.font.clone(), st.text);
                text_painter.galley(pos2(x0 + sx, r.y), g, st.text);
            }

            // spelling: red wavy line under misspelled words
            for &(ms, me) in self.spell.iter() {
                if me <= abs_s || ms >= abs_e {
                    continue;
                }
                let a = ms.max(abs_s) - r.line_start;
                let b = me.min(abs_e) - r.line_start;
                if let (Some(xa), Some(xb)) = (col_x(a.max(draw_s)), col_x(b.min(drawn_end))) {
                    let y = r.y + row_h - 2.5;
                    let mut pts = Vec::new();
                    let mut px = x0 + xa;
                    let mut up = false;
                    while px < x0 + xb {
                        pts.push(pos2(px, if up { y - 1.5 } else { y + 0.5 }));
                        px += 2.0;
                        up = !up;
                    }
                    pts.push(pos2(x0 + xb, y));
                    text_painter.add(egui::Shape::line(pts, Stroke::new(1.1, Color32::from_rgb(0xE0, 0x45, 0x45))));
                }
            }

            // caret
            let h = sel.head;
            let caret_here = h >= abs_s && (h < abs_e || (h == abs_e && (r.last_in_line || r.end == r.start)));
            if caret_here {
                let col = h - r.line_start;
                let cx = col_x(col).unwrap_or_else(|| {
                    // caret is outside the drawn part of a long line
                    self.x_in_row(&ctx, st, doc, r.line_start, r.start, col)
                });
                caret_pos = Some(pos2(x0 + cx, r.y));
            }

            // line number
            if gutter_w > 0.0 && r.start == 0 {
                let n = (r.line + 1).to_string();
                let col = if r.line == caret_line { st.line_no_active } else { st.line_no };
                let g = painter.layout_no_wrap(n, st.font.clone(), col);
                let gx = full.left() + gutter_w - 10.0 - g.size().x;
                painter.galley(pos2(gx, r.y), g, col);
            }
        }
        self.max_line_px = widest;

        // IME composition text, drawn at the caret
        if let Some(cp) = caret_pos {
            let mut cpos = cp;
            if !self.preedit.is_empty() {
                let g = text_painter.layout_no_wrap(self.preedit.clone(), st.font.clone(), st.text);
                let w = g.size().x;
                text_painter.rect_filled(Rect::from_min_size(cpos, vec2(w, row_h)), 0.0, st.bg);
                text_painter.galley(cpos, g, st.text);
                text_painter.line_segment([pos2(cpos.x, cpos.y + row_h - 1.0), pos2(cpos.x + w, cpos.y + row_h - 1.0)], Stroke::new(1.0, st.text));
                cpos.x += w;
            }
            if focused {
                let t = self.last_input.elapsed().as_secs_f32();
                let on = !st.caret_blink || t < 0.6 || ((t - 0.6) / 0.53) as u32 % 2 == 1;
                if on {
                    text_painter.rect_filled(Rect::from_min_size(pos2(cpos.x - 0.5, cpos.y), vec2(1.6, row_h)), 0.0, st.caret);
                }
                if st.caret_blink {
                    // one repaint per blink, nothing in between: the window stays idle
                    ctx.request_repaint_after(std::time::Duration::from_millis(530));
                }
                let to_global = ctx.layer_transform_to_global(ui.layer_id()).unwrap_or_default();
                ctx.output_mut(|o| {
                    o.ime = Some(egui::output::IMEOutput {
                        purpose: egui::IMEPurpose::Normal,
                        rect: to_global * text_rect,
                        cursor_rect: to_global * Rect::from_min_size(cpos, vec2(1.0, row_h)),
                        should_interrupt_composition: false,
                    })
                });
            }
        } else if focused {
            ctx.output_mut(|o| {
                o.ime = Some(egui::output::IMEOutput {
                    purpose: egui::IMEPurpose::Normal,
                    rect: text_rect,
                    cursor_rect: Rect::from_min_size(text_rect.min, vec2(1.0, row_h)),
                    should_interrupt_composition: false,
                })
            });
        }

        // scrollbars on top
        let hovered_bar = vbar_resp.hovered() || self.vbar_drag.is_some();
        if total_lines > visible_rows / 2 || doc.top_line > 0 {
            let c = if hovered_bar { st.line_no_active } else { st.scrollbar };
            painter.rect_filled(thumb, 4.0, c);
        }
        if let Some(t) = hbar_info {
            painter.rect_filled(t, 4.0, st.scrollbar);
        }
        let _ = StrokeKind::Inside;
        out
    }

    /// Document char index under a screen position.
    fn hit(&mut self, ctx: &egui::Context, st: &Style, doc: &Doc, rows: &[VisRow], text_rect: Rect, p: Pos2, wrap_w: Option<f32>) -> usize {
        if rows.is_empty() {
            return doc.len();
        }
        let row_h = if rows.len() > 1 { rows[1].y - rows[0].y } else { ctx.fonts_mut(|f| f.row_height(&st.font)).ceil() };
        let x = p.x - text_rect.left() + doc.scroll_x;
        if p.y < rows[0].y {
            // above the view: the row before the first visible one
            let r = rows[0];
            if r.start > 0 || r.line > 0 {
                let (line, rs, re) = if r.start > 0 {
                    let lr = self.rows_of(ctx, st, doc, r.line, wrap_w);
                    let i = Self::row_index(&lr, r.start).saturating_sub(1);
                    (r.line, lr[i].0, lr[i].1)
                } else {
                    let lr = self.rows_of(ctx, st, doc, r.line - 1, wrap_w);
                    let l = lr[lr.len() - 1];
                    (r.line - 1, l.0, l.1)
                };
                let ls = doc.line_start(line);
                return ls + self.col_at_x(ctx, st, doc, ls, rs, re, x);
            }
            return 0;
        }
        let idx = ((p.y - rows[0].y) / row_h).floor() as usize;
        let r = if idx < rows.len() { rows[idx] } else { *rows.last().unwrap() };
        if idx >= rows.len() && r.line + 1 >= doc.rope.len_lines() && r.last_in_line {
            return doc.len();
        }
        r.line_start + self.col_at_x(ctx, st, doc, r.line_start, r.start, r.end, x)
    }

    /// Scrolls by `n` screen rows (negative = up).
    pub fn scroll_rows(&mut self, ctx: &egui::Context, st: &Style, doc: &mut Doc, n: i64, wrap_w: Option<f32>) {
        let total = doc.rope.len_lines();
        if wrap_w.is_none() {
            let t = (doc.top_line as i64 + n).clamp(0, total.saturating_sub(1) as i64);
            doc.top_line = t as usize;
            doc.top_row = 0;
            return;
        }
        let mut n = n;
        while n > 0 {
            let rows = self.rows_of(ctx, st, doc, doc.top_line, wrap_w).len();
            if doc.top_row + 1 < rows {
                doc.top_row += 1;
            } else if doc.top_line + 1 < total {
                doc.top_line += 1;
                doc.top_row = 0;
            } else {
                break;
            }
            n -= 1;
        }
        while n < 0 {
            if doc.top_row > 0 {
                doc.top_row -= 1;
            } else if doc.top_line > 0 {
                doc.top_line -= 1;
                doc.top_row = self.rows_of(ctx, st, doc, doc.top_line, wrap_w).len() - 1;
            } else {
                break;
            }
            n += 1;
        }
    }

    fn reveal_caret(&mut self, ctx: &egui::Context, st: &Style, doc: &mut Doc, wrap_w: Option<f32>, visible_rows: usize, text_w: f32) {
        let h = doc.sel.head;
        let line = doc.line_of(h);
        let ls = doc.line_start(line);
        let col = h - ls;
        let lrows = self.rows_of(ctx, st, doc, line, wrap_w);
        let ri = Self::row_index(&lrows, col);
        // above the view?
        if line < doc.top_line || (line == doc.top_line && ri < doc.top_row) {
            doc.top_line = line;
            doc.top_row = ri;
            // a little context above when jumping far
        } else {
            // count rows from the top of the view to the caret row
            let mut count = 0usize;
            let mut l = doc.top_line;
            let mut r = doc.top_row;
            let mut below = false;
            loop {
                if l == line {
                    count += ri.saturating_sub(r);
                    break;
                }
                let n = self.rows_of(ctx, st, doc, l, wrap_w).len();
                count += n - r.min(n);
                r = 0;
                l += 1;
                if count > visible_rows + 2 {
                    below = true;
                    break;
                }
            }
            if below || count + 1 > visible_rows {
                // put the caret row at the bottom of the view
                doc.top_line = line;
                doc.top_row = ri;
                let back = visible_rows.saturating_sub(1) as i64;
                self.scroll_rows(ctx, st, doc, -back, wrap_w);
                if below && visible_rows > 6 {
                    // far jumps (find, go to line): center it instead
                    self.scroll_rows(ctx, st, doc, (visible_rows / 2) as i64 - 1, wrap_w);
                }
            }
        }
        if wrap_w.is_none() {
            let cx = self.x_in_row(ctx, st, doc, ls, 0, col);
            let margin = self.ascii[b' ' as usize] * 4.0;
            if cx < doc.scroll_x {
                doc.scroll_x = (cx - margin * 4.0).max(0.0);
            } else if cx > doc.scroll_x + text_w - margin {
                doc.scroll_x = cx - text_w + margin * 4.0;
            }
        } else {
            doc.scroll_x = 0.0;
        }
    }

    /// Moves the caret one screen row up/down, keeping its x position.
    fn vertical(&mut self, ctx: &egui::Context, st: &Style, doc: &mut Doc, down: bool, count: usize, wrap_w: Option<f32>) -> usize {
        let mut h = doc.sel.head;
        let mut line = doc.line_of(h);
        let mut ls = doc.line_start(line);
        let lrows = self.rows_of(ctx, st, doc, line, wrap_w);
        let mut ri = Self::row_index(&lrows, h - ls);
        let want = match doc.want_x {
            Some(x) => x,
            None => {
                let x = self.x_in_row(ctx, st, doc, ls, lrows[ri].0, h - ls);
                doc.want_x = Some(x);
                x
            }
        };
        let total = doc.rope.len_lines();
        for _ in 0..count {
            if down {
                let n = self.rows_of(ctx, st, doc, line, wrap_w).len();
                if ri + 1 < n {
                    ri += 1;
                } else if line + 1 < total {
                    line += 1;
                    ri = 0;
                } else {
                    return doc.len();
                }
            } else if ri > 0 {
                ri -= 1;
            } else if line > 0 {
                line -= 1;
                ri = self.rows_of(ctx, st, doc, line, wrap_w).len() - 1;
            } else {
                return 0;
            }
        }
        ls = doc.line_start(line);
        let lrows = self.rows_of(ctx, st, doc, line, wrap_w);
        let (rs, re) = lrows[ri];
        let mut col = self.col_at_x(ctx, st, doc, ls, rs, re, want);
        // on a wrapped row the end equals the next row's start: stay on this row
        if col == re && ri + 1 < lrows.len() && re > rs {
            col = re - 1;
        }
        h = ls + col;
        h
    }

    fn key(&mut self, ctx: &egui::Context, st: &Style, doc: &mut Doc, key: Key, m: Modifiers, wrap_w: Option<f32>, page: usize) -> bool {
        let shift = m.shift;
        let cmd = m.command;
        let keep_x = matches!(key, Key::ArrowUp | Key::ArrowDown | Key::PageUp | Key::PageDown);
        let mut moved: Option<usize> = None;
        let mut changed = false;
        match key {
            Key::ArrowLeft => {
                let h = doc.sel.head;
                moved = Some(if cmd {
                    doc.word_left(h)
                } else if !shift && !doc.sel.is_empty() {
                    doc.sel.start()
                } else {
                    h.saturating_sub(1)
                });
            }
            Key::ArrowRight => {
                let h = doc.sel.head;
                moved = Some(if cmd {
                    doc.word_right(h)
                } else if !shift && !doc.sel.is_empty() {
                    doc.sel.end()
                } else {
                    (h + 1).min(doc.len())
                });
            }
            Key::ArrowUp | Key::ArrowDown if m.alt && !cmd => {
                changed = move_lines(doc, key == Key::ArrowDown);
            }
            Key::ArrowUp | Key::ArrowDown if cmd => {
                // Ctrl+Up/Down scrolls the view, caret stays
                self.scroll_rows(ctx, st, doc, if key == Key::ArrowDown { 1 } else { -1 }, wrap_w);
            }
            Key::ArrowUp => moved = Some(self.vertical(ctx, st, doc, false, 1, wrap_w)),
            Key::ArrowDown => moved = Some(self.vertical(ctx, st, doc, true, 1, wrap_w)),
            Key::PageUp => {
                let n = page.saturating_sub(1).max(1);
                moved = Some(self.vertical(ctx, st, doc, false, n, wrap_w));
                self.scroll_rows(ctx, st, doc, -(n as i64), wrap_w);
            }
            Key::PageDown => {
                let n = page.saturating_sub(1).max(1);
                moved = Some(self.vertical(ctx, st, doc, true, n, wrap_w));
                self.scroll_rows(ctx, st, doc, n as i64, wrap_w);
            }
            Key::Home => {
                moved = Some(if cmd {
                    0
                } else {
                    let h = doc.sel.head;
                    let line = doc.line_of(h);
                    let ls = doc.line_start(line);
                    let lrows = self.rows_of(ctx, st, doc, line, wrap_w);
                    let ri = Self::row_index(&lrows, h - ls);
                    if ri > 0 {
                        ls + lrows[ri].0
                    } else {
                        // smart home: first press goes to the first non-space char
                        let indent = doc.indent_of_line(line).chars().count();
                        if h == ls + indent { ls } else { ls + indent }
                    }
                });
            }
            Key::End => {
                moved = Some(if cmd {
                    doc.len()
                } else {
                    let h = doc.sel.head;
                    let line = doc.line_of(h);
                    let ls = doc.line_start(line);
                    let lrows = self.rows_of(ctx, st, doc, line, wrap_w);
                    let ri = Self::row_index(&lrows, h - ls);
                    if ri + 1 < lrows.len() { ls + lrows[ri].1.saturating_sub(1).max(lrows[ri].0) } else { doc.line_end(line) }
                });
            }
            Key::Backspace => {
                let s = doc.sel;
                if !s.is_empty() {
                    doc.replace(s.start(), s.end(), "", EditKind::Delete, None);
                } else if s.head > 0 {
                    let from = if cmd {
                        doc.word_left(s.head)
                    } else {
                        // unindent a tab-width of spaces at once
                        let h = s.head;
                        let ls = doc.line_start(doc.line_of(h));
                        let before: String = doc.rope.slice(ls..h).to_string();
                        if st.tabs_as_spaces && !before.is_empty() && before.chars().all(|c| c == ' ') {
                            let n = before.len() % st.tab_width.max(1);
                            h - if n == 0 { st.tab_width.min(before.len()) } else { n }
                        } else {
                            h - 1
                        }
                    };
                    doc.replace(from, s.head, "", EditKind::Delete, None);
                }
                changed = true;
            }
            Key::Delete if !shift => {
                let s = doc.sel;
                if !s.is_empty() {
                    doc.replace(s.start(), s.end(), "", EditKind::Delete, None);
                } else if s.head < doc.len() {
                    let to = if cmd { doc.word_right(s.head) } else { s.head + 1 };
                    doc.replace(s.head, to, "", EditKind::Delete, Some(Sel::caret(s.head)));
                }
                changed = true;
            }
            Key::Enter => {
                let line = doc.line_of(doc.sel.start());
                let mut t = String::from("\n");
                if st.auto_indent {
                    let ind = doc.indent_of_line(line);
                    // don't copy indentation past the caret
                    let ls = doc.line_start(line);
                    let max = doc.sel.start() - ls;
                    t.extend(ind.chars().take(max));
                }
                let s = doc.sel;
                doc.replace(s.start(), s.end(), &t, EditKind::Other, None);
                changed = true;
            }
            Key::Tab => {
                let s = doc.sel;
                let multi = !s.is_empty() && doc.line_of(s.start()) != doc.line_of(s.end());
                if multi || shift {
                    changed = indent_lines(doc, st, !shift);
                } else {
                    let t = if st.tabs_as_spaces {
                        let ls = doc.line_start(doc.line_of(s.start()));
                        let col = s.start() - ls;
                        " ".repeat(st.tab_width - col % st.tab_width.max(1))
                    } else {
                        "\t".to_string()
                    };
                    doc.replace(s.start(), s.end(), &t, EditKind::Typing, None);
                    changed = true;
                }
            }
            Key::A if cmd => {
                doc.select_all();
            }
            Key::Z if cmd && !shift => {
                doc.undo();
                changed = true;
            }
            Key::Y if cmd => {
                doc.redo();
                changed = true;
            }
            Key::Z if cmd && shift => {
                doc.redo();
                changed = true;
            }
            Key::D if cmd => {
                // duplicate line / selection
                let s = doc.sel;
                if s.is_empty() {
                    let l = doc.line_of(s.head);
                    let ls = doc.line_start(l);
                    let le = doc.line_end(l);
                    let t = format!("\n{}", doc.rope.slice(ls..le));
                    let col = s.head - ls;
                    let new_head = le + 1 + col;
                    doc.replace(le, le, &t, EditKind::Other, Some(Sel::caret(new_head)));
                } else {
                    let t = doc.selected_text();
                    let n = t.chars().count();
                    doc.replace(s.end(), s.end(), &t, EditKind::Other, Some(Sel::new(s.end(), s.end() + n)));
                }
                changed = true;
            }
            Key::Escape => {
                if !doc.sel.is_empty() {
                    doc.sel = Sel::caret(doc.sel.head);
                }
            }
            _ => {}
        }
        if let Some(p) = moved {
            if shift {
                doc.sel.head = p;
            } else {
                doc.sel = Sel::caret(p);
            }
            if !keep_x {
                doc.want_x = None;
            }
            doc.reveal = true;
            doc.break_undo_group();
            self.last_input = Instant::now();
        }
        changed
    }
}

fn digits(n: usize) -> usize {
    n.max(1).to_string().len()
}

/// Tab / Shift+Tab on several selected lines.
fn indent_lines(doc: &mut Doc, st: &Style, indent: bool) -> bool {
    let s = doc.sel;
    let l0 = doc.line_of(s.start());
    let mut l1 = doc.line_of(s.end());
    if l1 > l0 && s.end() == doc.line_start(l1) {
        l1 -= 1; // selection ends at the start of a line: that line isn't included
    }
    let start = doc.line_start(l0);
    let end = doc.line_end(l1);
    let old: String = doc.rope.slice(start..end).to_string();
    let unit = if st.tabs_as_spaces { " ".repeat(st.tab_width) } else { "\t".into() };
    let mut new = String::with_capacity(old.len() + 8);
    for (i, line) in old.split('\n').enumerate() {
        if i > 0 {
            new.push('\n');
        }
        if indent {
            if !line.is_empty() {
                new.push_str(&unit);
            }
            new.push_str(line);
        } else if let Some(rest) = line.strip_prefix('\t') {
            new.push_str(rest);
        } else {
            let n = line.chars().take(st.tab_width).take_while(|c| *c == ' ').count();
            new.push_str(&line[n..]);
        }
    }
    if new == old {
        return false;
    }
    let new_len = new.chars().count();
    doc.replace(start, end, &new, EditKind::Other, Some(Sel::new(start, start + new_len)));
    doc.break_undo_group();
    true
}

/// Alt+Up / Alt+Down: move the current line(s).
fn move_lines(doc: &mut Doc, down: bool) -> bool {
    let s = doc.sel;
    let l0 = doc.line_of(s.start());
    let mut l1 = doc.line_of(s.end());
    if l1 > l0 && s.end() == doc.line_start(l1) {
        l1 -= 1;
    }
    let total = doc.rope.len_lines();
    if (!down && l0 == 0) || (down && l1 + 1 >= total) {
        return false;
    }
    let (a, b) = if down { (l0, l1 + 1) } else { (l0 - 1, l1) };
    let start = doc.line_start(a);
    let end = doc.line_end(b);
    let block: Vec<String> = doc.rope.slice(start..end).to_string().split('\n').map(|x| x.to_string()).collect();
    let mut lines = block.clone();
    if down {
        let moved = lines.remove(lines.len() - 1);
        lines.insert(0, moved);
    } else {
        let moved = lines.remove(0);
        lines.push(moved);
    }
    let new = lines.join("\n");
    let shift: i64 = if down { block[block.len() - 1].chars().count() as i64 + 1 } else { -(block[0].chars().count() as i64 + 1) };
    let ns = Sel::new((s.anchor as i64 + shift) as usize, (s.head as i64 + shift) as usize);
    doc.replace(start, end, &new, EditKind::Other, Some(ns));
    doc.break_undo_group();
    true
}
