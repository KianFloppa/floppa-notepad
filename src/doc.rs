//! One open document: the text (a rope, so huge files stay fast), its file info,
//! the selection and the undo history.

use crate::encoding::{self, Encoding, LineEnding};
use ropey::Rope;
use std::path::PathBuf;
use std::time::{Instant, SystemTime};

/// A selection in char indices. `head` is where the caret is, `anchor` where it started.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Sel {
    pub anchor: usize,
    pub head: usize,
}

impl Sel {
    pub fn caret(p: usize) -> Self {
        Sel { anchor: p, head: p }
    }
    pub fn new(anchor: usize, head: usize) -> Self {
        Sel { anchor, head }
    }
    pub fn start(&self) -> usize {
        self.anchor.min(self.head)
    }
    pub fn end(&self) -> usize {
        self.anchor.max(self.head)
    }
    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditKind {
    Typing,
    Delete,
    Other,
}

#[derive(Clone, Debug)]
struct Edit {
    pos: usize,
    removed: String,
    inserted: String,
    sel_before: Sel,
    sel_after: Sel,
    kind: EditKind,
    time: Instant,
    id: u64,
}

static NEXT_UID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

pub struct Doc {
    /// Unique per document object (caches are keyed by it together with `revision`).
    pub uid: u64,
    pub rope: Rope,
    pub path: Option<PathBuf>,
    pub encoding: Encoding,
    pub eol: LineEnding,
    pub sel: Sel,
    /// Remembered x position for up/down moves, so the caret keeps its column.
    pub want_x: Option<f32>,
    undo: Vec<Edit>,
    redo: Vec<Edit>,
    /// Bumped on every change (used for caches and "is it modified").
    pub revision: u64,
    /// Id of the newest undo step when the file was last saved (None = nothing to undo then).
    saved_marker: Option<u64>,
    next_id: u64,
    /// True if the text never was saved anywhere and is empty: closing it needs no prompt.
    pub untitled_no: u32,
    pub disk_mtime: Option<SystemTime>,
    /// Scroll position (first visible logical line, and row inside it when wrapping), pixels for horizontal.
    pub top_line: usize,
    pub top_row: usize,
    pub scroll_x: f32,
    /// Set when the caret moved, so the view scrolls it into sight on the next frame.
    pub reveal: bool,
    /// A file that was loaded with characters that can't be saved back in its encoding gets a warning.
    pub had_decode_errors: bool,
}

const MAX_UNDO: usize = 5000;

impl Doc {
    pub fn new_untitled(no: u32) -> Self {
        Doc {
            uid: NEXT_UID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            rope: Rope::new(),
            path: None,
            encoding: Encoding::Utf8,
            eol: LineEnding::native(),
            sel: Sel::default(),
            want_x: None,
            undo: Vec::new(),
            redo: Vec::new(),
            revision: 0,
            saved_marker: None,
            next_id: 1,
            untitled_no: no,
            disk_mtime: None,
            top_line: 0,
            top_row: 0,
            scroll_x: 0.0,
            reveal: false,
            had_decode_errors: false,
        }
    }

    pub fn open(path: PathBuf) -> std::io::Result<Self> {
        let bytes = std::fs::read(&path)?;
        let decoded = encoding::decode(&bytes);
        let mut d = Doc::new_untitled(0);
        d.rope = Rope::from_str(&decoded.text);
        d.encoding = decoded.encoding;
        d.eol = decoded.eol;
        d.had_decode_errors = decoded.had_errors;
        d.disk_mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        d.path = Some(path);
        Ok(d)
    }

    pub fn title(&self) -> String {
        match &self.path {
            Some(p) => p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string()),
            None => {
                // name an unsaved tab after its first line, like a note app; fall back to "Untitled"
                let first: String = self.rope.line(0).chars().take(40).collect();
                let first = first.trim();
                if first.is_empty() {
                    if self.untitled_no <= 1 { "Untitled".into() } else { format!("Untitled {}", self.untitled_no) }
                } else {
                    first.chars().take(28).collect()
                }
            }
        }
    }

    fn top_id(&self) -> Option<u64> {
        self.undo.last().map(|e| e.id)
    }

    pub fn is_dirty(&self) -> bool {
        self.top_id() != self.saved_marker
    }

    fn new_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    pub fn is_empty_untitled(&self) -> bool {
        self.path.is_none() && self.rope.len_chars() == 0
    }

    pub fn mark_saved(&mut self) {
        self.saved_marker = self.top_id();
        self.break_undo_group();
    }

    pub fn mark_dirty(&mut self) {
        // used for restored unsaved tabs: the text differs from the file on disk
        self.saved_marker = Some(u64::MAX);
    }

    pub fn save_to(&mut self, path: PathBuf) -> std::io::Result<()> {
        let text = self.rope.to_string();
        let bytes = encoding::encode(&text, self.encoding, self.eol);
        // write to a temp file next to it first, then swap, so a crash can't leave a half-written file
        let tmp = path.with_extension(format!(
            "{}.floppa-tmp",
            path.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default()
        ));
        let direct = |p: &PathBuf| std::fs::write(p, &bytes);
        match std::fs::write(&tmp, &bytes).and_then(|_| std::fs::rename(&tmp, &path)) {
            Ok(()) => {}
            Err(_) => {
                let _ = std::fs::remove_file(&tmp);
                // e.g. no rights to create files in that folder, but the file itself is writable
                direct(&path)?;
            }
        }
        self.disk_mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        self.path = Some(path);
        self.mark_saved();
        Ok(())
    }

    pub fn len(&self) -> usize {
        self.rope.len_chars()
    }

    // ---------- editing ----------

    /// Replaces `start..end` with `text`. Every change goes through here (so undo always works).
    pub fn replace(&mut self, start: usize, end: usize, text: &str, kind: EditKind, sel_after: Option<Sel>) {
        let len = self.rope.len_chars();
        let start = start.min(len);
        let end = end.clamp(start, len);
        if start == end && text.is_empty() {
            return;
        }
        let removed: String = self.rope.slice(start..end).to_string();
        let sel_before = self.sel;
        self.rope.remove(start..end);
        self.rope.insert(start, text);
        let ins_len = text.chars().count();
        let after = sel_after.unwrap_or(Sel::caret(start + ins_len));
        self.sel = after;
        self.want_x = None;
        self.reveal = true;
        self.revision = self.revision.wrapping_add(1);
        let now = Instant::now();
        // merge with the previous edit so undo works per word / per burst, like normal editors
        if let Some(last) = self.undo.last_mut() {
            let quick = now.duration_since(last.time).as_millis() < 1500;
            if quick && kind == EditKind::Typing && last.kind == EditKind::Typing && removed.is_empty()
                && last.pos + last.inserted.chars().count() == start
                && !text.contains('\n') && !(text.starts_with(' ') && !last.inserted.ends_with(' '))
            {
                last.inserted.push_str(text);
                last.sel_after = after;
                last.time = now;
                self.next_id += 1;
                last.id = self.next_id;
                self.redo.clear();
                return;
            }
            if quick && kind == EditKind::Delete && last.kind == EditKind::Delete && text.is_empty() && last.inserted.is_empty() {
                if end == last.pos {
                    // backspace run
                    last.removed.insert_str(0, &removed);
                    last.pos = start;
                    last.sel_after = after;
                    last.time = now;
                    self.next_id += 1;
                    last.id = self.next_id;
                    self.redo.clear();
                    return;
                } else if start == last.pos {
                    // delete-key run
                    last.removed.push_str(&removed);
                    last.sel_after = after;
                    last.time = now;
                    self.next_id += 1;
                    last.id = self.next_id;
                    self.redo.clear();
                    return;
                }
            }
        }
        let id = self.new_id();
        self.undo.push(Edit { pos: start, removed, inserted: text.to_string(), sel_before, sel_after: after, kind, time: now, id });
        if self.undo.len() > MAX_UNDO {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    /// Ends the current undo group, so the next change starts a new step.
    pub fn break_undo_group(&mut self) {
        if let Some(last) = self.undo.last_mut() {
            last.kind = EditKind::Other;
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self) {
        if let Some(e) = self.undo.pop() {
            let ins = e.inserted.chars().count();
            self.rope.remove(e.pos..e.pos + ins);
            self.rope.insert(e.pos, &e.removed);
            self.sel = e.sel_before;
            self.bump();
            self.redo.push(e);
        }
    }

    pub fn redo(&mut self) {
        if let Some(e) = self.redo.pop() {
            let rem = e.removed.chars().count();
            self.rope.remove(e.pos..e.pos + rem);
            self.rope.insert(e.pos, &e.inserted);
            self.sel = e.sel_after;
            self.bump();
            let mut e = e;
            e.kind = EditKind::Other;
            self.undo.push(e);
        }
    }

    fn bump(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.want_x = None;
        self.reveal = true;
    }

    pub fn insert_text(&mut self, text: &str) {
        let s = self.sel;
        self.replace(s.start(), s.end(), text, if s.is_empty() { EditKind::Typing } else { EditKind::Other }, None);
    }

    pub fn selected_text(&self) -> String {
        let s = self.sel;
        self.rope.slice(s.start()..s.end()).to_string()
    }

    pub fn select_all(&mut self) {
        self.sel = Sel::new(0, self.len());
    }

    // ---------- positions ----------

    pub fn line_of(&self, ch: usize) -> usize {
        self.rope.char_to_line(ch.min(self.len()))
    }

    pub fn line_start(&self, line: usize) -> usize {
        self.rope.line_to_char(line.min(self.rope.len_lines().saturating_sub(1)))
    }

    /// Char index just before the line's "\n" (or the end of the text on the last line).
    pub fn line_end(&self, line: usize) -> usize {
        let lines = self.rope.len_lines();
        if line + 1 >= lines {
            self.len()
        } else {
            self.rope.line_to_char(line + 1) - 1
        }
    }

    pub fn line_len(&self, line: usize) -> usize {
        self.line_end(line) - self.line_start(line)
    }

    /// Start of the word left of `p` (for Ctrl+Left / Ctrl+Backspace).
    pub fn word_left(&self, p: usize) -> usize {
        let mut i = p;
        // skip spaces, then a run of the same class
        while i > 0 && self.rope.char(i - 1) != '\n' && self.rope.char(i - 1).is_whitespace() {
            i -= 1;
        }
        if i > 0 && self.rope.char(i - 1) == '\n' && i == p {
            return i - 1;
        }
        if i == 0 {
            return 0;
        }
        let cls = class(self.rope.char(i - 1));
        while i > 0 && class(self.rope.char(i - 1)) == cls && self.rope.char(i - 1) != '\n' {
            i -= 1;
        }
        i
    }

    /// End of the word right of `p` (for Ctrl+Right / Ctrl+Delete).
    pub fn word_right(&self, p: usize) -> usize {
        let n = self.len();
        let mut i = p;
        if i < n && self.rope.char(i) == '\n' {
            return i + 1;
        }
        if i < n {
            let cls = class(self.rope.char(i));
            while i < n && class(self.rope.char(i)) == cls && self.rope.char(i) != '\n' {
                i += 1;
            }
        }
        while i < n && self.rope.char(i) != '\n' && self.rope.char(i).is_whitespace() {
            i += 1;
        }
        i
    }

    /// The word around `p` (double click).
    pub fn word_at(&self, p: usize) -> (usize, usize) {
        let n = self.len();
        if n == 0 {
            return (0, 0);
        }
        let p = p.min(n);
        let probe = if p < n && self.rope.char(p) != '\n' { p } else if p > 0 { p - 1 } else { return (0, 0) };
        let c = self.rope.char(probe);
        if c == '\n' {
            return (p, p);
        }
        let cls = class(c);
        let mut a = probe;
        while a > 0 && class(self.rope.char(a - 1)) == cls && self.rope.char(a - 1) != '\n' {
            a -= 1;
        }
        let mut b = probe + 1;
        while b < n && class(self.rope.char(b)) == cls && self.rope.char(b) != '\n' {
            b += 1;
        }
        (a, b)
    }

    /// Leading whitespace of the line containing `p` (auto-indent on Enter).
    pub fn indent_of_line(&self, line: usize) -> String {
        self.rope.line(line).chars().take_while(|c| *c == ' ' || *c == '\t').collect()
    }

    pub fn counts(&self) -> (usize, usize) {
        // (characters without line breaks, words) – only called for small files or on demand
        let mut words = 0;
        let mut in_word = false;
        for c in self.rope.chars() {
            if c.is_whitespace() {
                in_word = false;
            } else if !in_word {
                in_word = true;
                words += 1;
            }
        }
        (self.len() - (self.rope.len_lines() - 1), words)
    }
}

#[derive(PartialEq, Eq)]
enum Class {
    Word,
    Space,
    Punct,
}

fn class(c: char) -> Class {
    if c.is_alphanumeric() || c == '_' {
        Class::Word
    } else if c.is_whitespace() {
        Class::Space
    } else {
        Class::Punct
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undo_groups_typing() {
        let mut d = Doc::new_untitled(1);
        for c in ["h", "e", "l", "l", "o"] {
            d.insert_text(c);
        }
        d.insert_text(" ");
        for c in ["y", "o", "u"] {
            d.insert_text(c);
        }
        assert_eq!(d.rope.to_string(), "hello you");
        d.undo();
        assert_eq!(d.rope.to_string(), "hello");
        d.undo();
        assert_eq!(d.rope.to_string(), "");
        d.redo();
        d.redo();
        assert_eq!(d.rope.to_string(), "hello you");
    }

    #[test]
    fn dirty_tracking() {
        let mut d = Doc::new_untitled(1);
        assert!(!d.is_dirty());
        d.insert_text("x");
        assert!(d.is_dirty());
        d.mark_saved();
        assert!(!d.is_dirty());
        d.insert_text("y");
        assert!(d.is_dirty());
        d.undo();
        assert!(!d.is_dirty(), "undo back to the saved text is clean again");
    }

    #[test]
    fn words() {
        let mut d = Doc::new_untitled(1);
        d.insert_text("foo_bar  baz.qux\nnext");
        assert_eq!(d.word_at(1), (0, 7));
        assert_eq!(d.word_right(0), 9);
        assert_eq!(d.word_left(9), 0);
        assert_eq!(d.word_left(17), 16);
    }
}
