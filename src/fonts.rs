//! Fonts: the system's own fonts are used when they exist (Segoe UI + Consolas on Windows,
//! like Windows Notepad), with the fonts built into the exe as fallback. Extra fonts for
//! Chinese / Japanese / Korean etc. are only loaded once a file actually needs them,
//! so a normal session doesn't spend 20+ MB of memory on fonts it never shows.

use eframe::egui::{self, FontData, FontDefinitions, FontFamily};
use std::path::PathBuf;
use std::sync::Arc;

pub struct MonoFont {
    pub name: &'static str,
    pub files: &'static [&'static str],
}

#[cfg(windows)]
pub const MONO_FONTS: &[MonoFont] = &[
    MonoFont { name: "Consolas", files: &["consola.ttf"] },
    MonoFont { name: "Cascadia Mono", files: &["CascadiaMono.ttf"] },
    MonoFont { name: "Lucida Console", files: &["lucon.ttf"] },
    MonoFont { name: "Courier New", files: &["cour.ttf"] },
    MonoFont { name: "Hack (built in)", files: &[] },
];

#[cfg(not(windows))]
pub const MONO_FONTS: &[MonoFont] = &[
    MonoFont { name: "DejaVu Sans Mono", files: &["dejavu/DejaVuSansMono.ttf", "TTF/DejaVuSansMono.ttf", "dejavu-sans-mono-fonts/DejaVuSansMono.ttf", "truetype/dejavu/DejaVuSansMono.ttf"] },
    MonoFont { name: "Liberation Mono", files: &["liberation/LiberationMono-Regular.ttf", "truetype/liberation/LiberationMono-Regular.ttf", "liberation-mono/LiberationMono-Regular.ttf"] },
    MonoFont { name: "Noto Sans Mono", files: &["noto/NotoSansMono-Regular.ttf", "truetype/noto/NotoSansMono-Regular.ttf", "google-noto/NotoSansMono-Regular.ttf"] },
    MonoFont { name: "Ubuntu Mono", files: &["truetype/ubuntu/UbuntuMono-R.ttf", "ubuntu/UbuntuMono-R.ttf"] },
    MonoFont { name: "Hack (built in)", files: &[] },
];

pub fn default_mono() -> &'static str {
    for f in MONO_FONTS {
        if f.files.is_empty() || find_font_file(f.files).is_some() {
            return f.name;
        }
    }
    "Hack (built in)"
}

fn font_dirs() -> Vec<PathBuf> {
    let mut v = Vec::new();
    #[cfg(windows)]
    {
        let win = std::env::var_os("WINDIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("C:\\Windows"));
        v.push(win.join("Fonts"));
        if let Some(l) = std::env::var_os("LOCALAPPDATA") {
            v.push(PathBuf::from(l).join("Microsoft\\Windows\\Fonts"));
        }
    }
    #[cfg(not(windows))]
    {
        v.push(PathBuf::from("/usr/share/fonts"));
        v.push(PathBuf::from("/usr/local/share/fonts"));
        if let Some(h) = std::env::var_os("HOME") {
            v.push(PathBuf::from(&h).join(".local/share/fonts"));
            v.push(PathBuf::from(&h).join(".fonts"));
        }
    }
    v
}

pub fn find_font_file(names: &[&str]) -> Option<PathBuf> {
    for d in font_dirs() {
        for n in names {
            let p = d.join(n);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

fn load(names: &[&str]) -> Option<Arc<FontData>> {
    let p = find_font_file(names)?;
    let bytes = std::fs::read(p).ok()?;
    Some(Arc::new(FontData::from_owned(bytes)))
}

/// Builds the font setup: UI font + the chosen editor font.
pub fn definitions(mono_name: &str) -> FontDefinitions {
    let mut defs = FontDefinitions::default();
    // UI text: Segoe UI on Windows looks native; Linux keeps egui's clean built-in font
    #[cfg(windows)]
    if let Some(d) = load(&["segoeui.ttf"]) {
        defs.font_data.insert("ui".into(), d);
        defs.families.get_mut(&FontFamily::Proportional).unwrap().insert(0, "ui".into());
    }
    #[cfg(not(windows))]
    if let Some(d) = load(&["noto/NotoSans-Regular.ttf", "truetype/noto/NotoSans-Regular.ttf", "google-noto/NotoSans-Regular.ttf"]) {
        defs.font_data.insert("ui".into(), d);
        defs.families.get_mut(&FontFamily::Proportional).unwrap().insert(0, "ui".into());
    }
    if let Some(f) = MONO_FONTS.iter().find(|f| f.name == mono_name) {
        if let Some(d) = load(f.files) {
            defs.font_data.insert("mono".into(), d);
            defs.families.get_mut(&FontFamily::Monospace).unwrap().insert(0, "mono".into());
        }
    }
    defs
}

/// Bold UI font for the formatted Markdown view, loaded only when that view is first shown.
/// Adds the family `bold` (bold face first, then the normal UI fonts as fallback).
pub fn add_bold(ctx: &egui::Context, defs: &mut FontDefinitions) -> bool {
    let name = FontFamily::Name("bold".into());
    if defs.families.contains_key(&name) {
        return true;
    }
    #[cfg(windows)]
    let files: &[&str] = &["segoeuib.ttf", "arialbd.ttf"];
    #[cfg(not(windows))]
    let files: &[&str] = &["noto/NotoSans-Bold.ttf", "truetype/noto/NotoSans-Bold.ttf", "google-noto/NotoSans-Bold.ttf", "truetype/dejavu/DejaVuSans-Bold.ttf", "dejavu/DejaVuSans-Bold.ttf", "TTF/DejaVuSans-Bold.ttf"];
    let Some(d) = load(files) else { return false };
    defs.font_data.insert("ui-bold".into(), d);
    let mut fam = vec!["ui-bold".to_string()];
    fam.extend(defs.families.get(&FontFamily::Proportional).cloned().unwrap_or_default());
    defs.families.insert(name, fam);
    ctx.set_fonts(defs.clone());
    true
}

/// Fallback fonts for scripts the main fonts don't cover. Called once, when needed.
pub fn add_fallbacks(ctx: &egui::Context, defs: &mut FontDefinitions) -> bool {
    #[cfg(windows)]
    let candidates: &[(&str, &[&str])] = &[
        ("fb-sym", &["seguisym.ttf"]),
        ("fb-hist", &["seguihis.ttf"]),
        ("fb-ja", &["YuGothR.ttc", "meiryo.ttc", "msgothic.ttc"]),
        ("fb-zh", &["msyh.ttc", "simsun.ttc"]),
        ("fb-ko", &["malgun.ttf"]),
        ("fb-th", &["leelawui.ttf", "tahoma.ttf"]),
        ("fb-in", &["Nirmala.ttc", "Nirmala.ttf"]),
        ("fb-he", &["arial.ttf"]),
    ];
    #[cfg(not(windows))]
    let candidates: &[(&str, &[&str])] = &[
        ("fb-cjk", &["opentype/noto/NotoSansCJK-Regular.ttc", "noto-cjk/NotoSansCJK-Regular.ttc", "google-noto-cjk/NotoSansCJK-Regular.ttc", "truetype/wqy/wqy-microhei.ttc", "wenquanyi/wqy-microhei/wqy-microhei.ttc"]),
        ("fb-sans", &["truetype/dejavu/DejaVuSans.ttf", "dejavu/DejaVuSans.ttf", "TTF/DejaVuSans.ttf"]),
        ("fb-sym", &["truetype/noto/NotoSansSymbols2-Regular.ttf", "noto/NotoSansSymbols2-Regular.ttf"]),
    ];
    let mut added = false;
    for (key, files) in candidates {
        if defs.font_data.contains_key(*key) {
            continue;
        }
        if let Some(d) = load(files) {
            defs.font_data.insert((*key).into(), d);
            for fam in [FontFamily::Monospace, FontFamily::Proportional] {
                defs.families.get_mut(&fam).unwrap().push((*key).into());
            }
            added = true;
        }
    }
    if added {
        ctx.set_fonts(defs.clone());
    }
    added
}
