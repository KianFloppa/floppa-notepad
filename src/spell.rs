//! Spell check, off by default. No dictionaries are shipped:
//! Windows uses its own built-in spell checker (the one Edge and Word use, with the languages Windows has),
//! Linux uses the Hunspell dictionaries already installed on the system.
//! Checking runs on a background thread and only covers the lines on screen.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{channel, Receiver, Sender};

/// Words worth checking: letters with inner apostrophes. Skips things that aren't prose words:
/// numbers, ACRONYMS, camelCase, file.names, paths, web addresses, e-mail addresses.
pub fn words(text: &str, base: usize) -> Vec<(usize, usize, String)> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if !chars[i].is_alphanumeric() {
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_' || ((chars[i] == '\'' || chars[i] == '\u{2019}') && i + 1 < chars.len() && chars[i + 1].is_alphabetic() && i > start)) {
            i += 1;
        }
        let end = i;
        let w: String = chars[start..end].iter().collect();
        let prev = if start > 0 { chars[start - 1] } else { ' ' };
        let next = chars.get(end).copied().unwrap_or(' ');
        let after = chars.get(end + 1).copied().unwrap_or(' ');
        let n = w.chars().count();
        let skip = n < 2
            || w.chars().any(|c| c.is_numeric() || c == '_')
            || (n > 1 && w.chars().all(|c| !c.is_lowercase()))
            || w.chars().skip(1).any(|c| c.is_uppercase())
            || matches!(prev, '/' | '\\' | '@' | '.' | ':' | '#' | '$' | '%' | '&' | '=' | '<' | '`' | '~')
            || ((next == '.' || next == '@' || next == ':' || next == '/' || next == '\\') && after.is_alphanumeric())
            || (next == ':' && after == '/')
            || next == '(';
        if !skip {
            out.push((base + start, base + end, w));
        }
    }
    out
}

pub enum Req {
    Check { key: (u64, u64), base: usize, text: String },
    Suggest(String),
    Add(String),
    Ignore(String),
}

pub enum Resp {
    Ready { lang: String, langs: Vec<String> },
    Checked { key: (u64, u64), bad: Vec<(usize, usize)> },
    Suggestions(String, Vec<String>),
    Failed(String),
}

trait Backend {
    fn check(&mut self, w: &str) -> bool;
    fn suggest(&mut self, w: &str) -> Vec<String>;
    fn add(&mut self, w: &str);
}

pub struct Spell {
    tx: Sender<Req>,
    rx: Receiver<Resp>,
    pub lang: String,
    pub langs: Vec<String>,
    pub failed: Option<String>,
}

impl Spell {
    /// Starts the checker for `lang` ("" = the system language).
    pub fn start(lang: String, ctx: eframe::egui::Context) -> Spell {
        let (tx, rx_req) = channel::<Req>();
        let (tx_resp, rx) = channel::<Resp>();
        std::thread::Builder::new()
            .name("spell".into())
            .spawn(move || {
                let (mut be, lang, langs) = match backend(&lang) {
                    Ok(b) => b,
                    Err(e) => {
                        let _ = tx_resp.send(Resp::Failed(e));
                        ctx.request_repaint();
                        return;
                    }
                };
                let _ = tx_resp.send(Resp::Ready { lang, langs });
                ctx.request_repaint();
                let mut cache: HashMap<String, bool> = HashMap::new();
                let mut ignored: HashSet<String> = HashSet::new();
                while let Ok(first) = rx_req.recv() {
                    // only the newest check matters; handle everything else in order
                    let mut batch = vec![first];
                    while let Ok(r) = rx_req.try_recv() {
                        batch.push(r);
                    }
                    let last_check = batch.iter().rposition(|r| matches!(r, Req::Check { .. }));
                    for (i, r) in batch.into_iter().enumerate() {
                        match r {
                            Req::Check { key, base, text } => {
                                if Some(i) != last_check {
                                    continue;
                                }
                                let mut bad = Vec::new();
                                for (s, e, w) in words(&text, base) {
                                    if ignored.contains(&w) {
                                        continue;
                                    }
                                    let ok = match cache.get(&w) {
                                        Some(ok) => *ok,
                                        None => {
                                            let ok = be.check(&w);
                                            cache.insert(w, ok);
                                            ok
                                        }
                                    };
                                    if !ok {
                                        bad.push((s, e));
                                    }
                                }
                                let _ = tx_resp.send(Resp::Checked { key, bad });
                            }
                            Req::Suggest(w) => {
                                let s = be.suggest(&w);
                                let _ = tx_resp.send(Resp::Suggestions(w, s));
                            }
                            Req::Add(w) => {
                                be.add(&w);
                                cache.insert(w, true);
                            }
                            Req::Ignore(w) => {
                                ignored.insert(w);
                            }
                        }
                    }
                    ctx.request_repaint();
                }
            })
            .expect("spell thread");
        Spell { tx, rx, lang: String::new(), langs: Vec::new(), failed: None }
    }

    pub fn send(&self, r: Req) {
        let _ = self.tx.send(r);
    }

    /// Results that arrived since the last call (status messages are handled here).
    pub fn poll(&mut self) -> Vec<Resp> {
        let mut out = Vec::new();
        while let Ok(r) = self.rx.try_recv() {
            match r {
                Resp::Ready { lang, langs } => {
                    self.lang = lang;
                    self.langs = langs;
                }
                Resp::Failed(e) => self.failed = Some(e),
                other => out.push(other),
            }
        }
        out
    }
}

/// Words the user added (Linux; Windows keeps its own list).
#[cfg(not(windows))]
fn user_words_file() -> std::path::PathBuf {
    crate::settings::config_dir().join("words.txt")
}

#[cfg(not(windows))]
fn backend(lang: &str) -> Result<(Box<dyn Backend>, String, Vec<String>), String> {
    let dirs = ["/usr/share/hunspell", "/usr/share/myspell", "/usr/share/myspell/dicts", "/usr/local/share/hunspell"];
    let mut langs: Vec<String> = Vec::new();
    for d in dirs {
        if let Ok(rd) = std::fs::read_dir(d) {
            for e in rd.flatten() {
                let p = e.path();
                if p.extension().map(|x| x == "dic").unwrap_or(false) && p.with_extension("aff").is_file() {
                    if let Some(n) = p.file_stem() {
                        let n = n.to_string_lossy().to_string();
                        if !langs.contains(&n) && !n.starts_with("hyph") {
                            langs.push(n);
                        }
                    }
                }
            }
        }
    }
    langs.sort();
    if langs.is_empty() {
        return Err("No dictionaries found. Install one with your package manager, for example hunspell-en-us or hunspell-de-de.".into());
    }
    let sys = std::env::var("LANG").unwrap_or_default().split('.').next().unwrap_or("").to_string();
    let pick = [lang.replace('-', "_"), sys.clone(), sys.split('_').next().unwrap_or("").to_string(), "en_US".into()]
        .into_iter()
        .find(|l| !l.is_empty() && langs.contains(l))
        .or_else(|| langs.iter().find(|l| l.starts_with(sys.split('_').next().unwrap_or("-"))).cloned())
        .unwrap_or_else(|| langs[0].clone());
    let path = dirs.iter().map(|d| std::path::Path::new(d).join(format!("{pick}.dic"))).find(|p| p.is_file()).ok_or("Dictionary missing")?;
    let aff = std::fs::read_to_string(path.with_extension("aff")).map_err(|e| e.to_string())?;
    let dic = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
    let mut d = spellbook::Dictionary::new(&aff, &dic).map_err(|e| format!("The {pick} dictionary couldn't be read: {e}"))?;
    if let Ok(t) = std::fs::read_to_string(user_words_file()) {
        for w in t.lines().map(str::trim).filter(|w| !w.is_empty()) {
            let _ = d.add(w);
        }
    }
    struct Hun(spellbook::Dictionary);
    impl Backend for Hun {
        fn check(&mut self, w: &str) -> bool {
            self.0.check(w)
        }
        fn suggest(&mut self, w: &str) -> Vec<String> {
            let mut v = Vec::new();
            self.0.suggest(w, &mut v);
            v.truncate(6);
            v
        }
        fn add(&mut self, w: &str) {
            let _ = self.0.add(w);
            use std::io::Write;
            let f = user_words_file();
            if let Some(p) = f.parent() {
                let _ = std::fs::create_dir_all(p);
            }
            if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(f) {
                let _ = writeln!(file, "{w}");
            }
        }
    }
    Ok((Box::new(Hun(d)), pick, langs))
}

#[cfg(windows)]
fn backend(lang: &str) -> Result<(Box<dyn Backend>, String, Vec<String>), String> {
    use windows::core::{HSTRING, PWSTR};
    use windows::Win32::Globalization::*;
    use windows::Win32::System::Com::*;

    unsafe fn read_enum(e: &IEnumString, max: usize) -> Vec<String> {
        let mut out = Vec::new();
        loop {
            let mut item = [PWSTR::null()];
            let mut got = 0u32;
            let hr = unsafe { e.Next(&mut item, Some(&mut got)) };
            if hr.is_err() || got == 0 || item[0].is_null() {
                break;
            }
            out.push(unsafe { item[0].to_string() }.unwrap_or_default());
            unsafe { CoTaskMemFree(Some(item[0].0 as _)) };
            if out.len() >= max {
                break;
            }
        }
        out
    }
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let f: ISpellCheckerFactory = CoCreateInstance(&SpellCheckerFactory, None, CLSCTX_INPROC_SERVER).map_err(|e| format!("Windows' spell checker isn't available: {e}"))?;
        let langs = f.SupportedLanguages().map(|e| read_enum(&e, 200)).unwrap_or_default();
        let mut buf = [0u16; 85];
        let n = GetUserDefaultLocaleName(&mut buf);
        let sys = if n > 1 { String::from_utf16_lossy(&buf[..n as usize - 1]) } else { String::new() };
        let supported = |l: &str| !l.is_empty() && f.IsSupported(&HSTRING::from(l)).map(|b| b.as_bool()).unwrap_or(false);
        let prefix = sys.split('-').next().unwrap_or("").to_string();
        let pick = [lang.replace('_', "-"), sys.clone(), "en-US".to_string()]
            .into_iter()
            .find(|l| supported(l))
            .or_else(|| langs.iter().find(|l| !prefix.is_empty() && l.starts_with(&prefix)).cloned())
            .or_else(|| langs.first().cloned())
            .ok_or("Windows has no spell check language installed (Settings, Time & language, Language).")?;
        let c = f.CreateSpellChecker(&HSTRING::from(pick.as_str())).map_err(|e| e.to_string())?;
        struct Win(ISpellChecker);
        impl Backend for Win {
            fn check(&mut self, w: &str) -> bool {
                unsafe {
                    match self.0.Check(&HSTRING::from(w)) {
                        Ok(errs) => {
                            let mut e: Option<ISpellingError> = None;
                            let hr = errs.Next(&mut e);
                            !(hr.0 == 0 && e.is_some())
                        }
                        Err(_) => true,
                    }
                }
            }
            fn suggest(&mut self, w: &str) -> Vec<String> {
                unsafe { self.0.Suggest(&HSTRING::from(w)).map(|e| read_enum(&e, 6)).unwrap_or_default() }
            }
            fn add(&mut self, w: &str) {
                unsafe {
                    let _ = self.0.Add(&HSTRING::from(w));
                }
            }
        }
        Ok((Box::new(Win(c)), pick, langs))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn picks_prose_words_only() {
        let w: Vec<String> = words("Hello wrld, it's NASA's x2 camelCase file.txt https://a.com me@x.de fn(x) don't", 10).into_iter().map(|t| t.2).collect();
        assert_eq!(w, vec!["Hello", "wrld", "it's", "don't"]);
        let r = words("ab cd", 5);
        assert_eq!((r[1].0, r[1].1), (8, 10));
    }
}
