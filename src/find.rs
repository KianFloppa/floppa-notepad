//! Find / replace: plain text or regex, match case, whole word. Works on char indices.

use regex::{Regex, RegexBuilder};

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Query {
    pub text: String,
    pub match_case: bool,
    pub whole_word: bool,
    pub regex: bool,
}

pub struct Matcher {
    re: Regex,
}

impl Matcher {
    pub fn new(q: &Query) -> Result<Matcher, String> {
        if q.text.is_empty() {
            return Err(String::new());
        }
        let mut pat = if q.regex { q.text.clone() } else { regex::escape(&q.text) };
        if q.whole_word {
            pat = format!(r"\b(?:{pat})\b");
        }
        RegexBuilder::new(&pat)
            .case_insensitive(!q.match_case)
            .multi_line(true)
            .size_limit(50 << 20)
            .build()
            .map(|re| Matcher { re })
            .map_err(|e| {
                // keep only the useful last line of the regex error
                e.to_string().lines().last().unwrap_or("invalid pattern").trim().to_string()
            })
    }

    /// All matches as byte ranges in `hay` (empty matches skipped).
    pub fn all(&self, hay: &str, limit: usize) -> Vec<(usize, usize)> {
        self.re.find_iter(hay).filter(|m| m.start() != m.end()).take(limit).map(|m| (m.start(), m.end())).collect()
    }

    /// Expands `$1`-style groups for regex replace; plain text otherwise.
    pub fn replacement(&self, hay: &str, start: usize, end: usize, with: &str, regex_mode: bool) -> String {
        if !regex_mode {
            return with.to_string();
        }
        let rep = unescape(with);
        match self.re.captures_at(hay, start) {
            Some(c) if c.get(0).map(|m| (m.start(), m.end())) == Some((start, end)) => {
                let mut out = String::new();
                c.expand(&rep, &mut out);
                out
            }
            _ => rep,
        }
    }
}

/// "\n" and "\t" in the replace box mean a line break / tab in regex mode.
fn unescape(s: &str) -> String {
    let mut out = String::new();
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.peek() {
                Some('n') => {
                    it.next();
                    out.push('\n');
                }
                Some('t') => {
                    it.next();
                    out.push('\t');
                }
                Some('\\') => {
                    it.next();
                    out.push('\\');
                }
                _ => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Byte offset -> char offset converter for one string, walking forward only (fast for sorted input).
pub struct ByteToChar<'a> {
    s: &'a str,
    byte: usize,
    ch: usize,
}

impl<'a> ByteToChar<'a> {
    pub fn new(s: &'a str) -> Self {
        ByteToChar { s, byte: 0, ch: 0 }
    }
    pub fn conv(&mut self, b: usize) -> usize {
        if b < self.byte {
            self.byte = 0;
            self.ch = 0;
        }
        self.ch += self.s[self.byte..b].chars().count();
        self.byte = b;
        self.ch
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_and_word() {
        let q = Query { text: "cat".into(), ..Default::default() };
        let m = Matcher::new(&q).unwrap();
        assert_eq!(m.all("Cat concat cat", 10).len(), 3);
        let q = Query { text: "cat".into(), whole_word: true, match_case: true, ..Default::default() };
        let m = Matcher::new(&q).unwrap();
        assert_eq!(m.all("Cat concat cat", 10), vec![(11, 14)]);
    }

    #[test]
    fn regex_groups() {
        let q = Query { text: r"(\w+)@(\w+)".into(), regex: true, ..Default::default() };
        let m = Matcher::new(&q).unwrap();
        let hay = "mail kian@floppa now";
        let (s, e) = m.all(hay, 10)[0];
        assert_eq!(m.replacement(hay, s, e, "$2 at $1", true), "floppa at kian");
    }

    #[test]
    fn bad_regex_is_error() {
        let q = Query { text: "(".into(), regex: true, ..Default::default() };
        assert!(Matcher::new(&q).is_err());
    }
}
