#![windows_subsystem = "windows"]
#![cfg_attr(not(windows), allow(dead_code))]
//! Floppad (Floppa Notepad) - a fast, lightweight Notepad replacement for Windows and Linux.
//! No AI, no account, no bloat. https://floppanotepad.pages.dev

mod app;
mod doc;
mod editor;
mod encoding;
mod find;
mod fonts;
mod ipc;
mod markdown;
mod print;
mod settings;
mod spell;
mod system;
mod update;

use std::path::PathBuf;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const ICON_PNG: &[u8] = include_bytes!("../assets/icon256.png");
pub const PATREON: &str = "https://www.patreon.com/c/kianfloppa";
pub const GITHUB: &str = "https://github.com/KianFloppa/floppa-notepad";
pub const SITE: &str = "https://floppanotepad.pages.dev";

pub struct Args {
    pub files: Vec<PathBuf>,
    pub new_window: bool,
    pub after_update: bool,
}

/// Command line, Notepad-compatible: `FloppaNotepad.exe [file...]`.
/// When Windows redirects notepad.exe here (see system.rs) the call looks like
/// `FloppaNotepad.exe -z C:\Windows\System32\notepad.exe file.txt`: "-z" means "skip the next argument".
fn parse_args() -> Args {
    let mut files = Vec::new();
    let mut new_window = false;
    let mut after_update = false;
    let mut it = std::env::args_os().skip(1).peekable();
    while let Some(a) = it.next() {
        let s = a.to_string_lossy().to_string();
        match s.as_str() {
            "-z" => {
                it.next();
            }
            "--new-window" => new_window = true,
            "--updated" => after_update = true,
            // classic notepad switches (/A = ANSI, /W = Unicode, /P = print) take a file after them
            "/A" | "/a" | "/W" | "/w" | "/P" | "/p" | "/.SETUP" => {}
            _ => {
                // notepad also accepts unquoted paths with spaces as one argument
                let lower = s.to_lowercase();
                if lower.ends_with("notepad.exe") && files.is_empty() && !std::path::Path::new(&s).is_file() {
                    continue;
                }
                files.push(PathBuf::from(a));
            }
        }
    }
    // older versions claimed .bat and other scripts; give them back to Windows (runs once per start, takes milliseconds)
    #[cfg(windows)]
    std::thread::spawn(|| {
        system::fix_script_types();
        system::refresh_after_rename();
    });
    // "notepad foo bar.txt" without quotes: join the parts back if that names a real file
    if files.len() > 1 && !files.iter().all(|f| f.exists()) {
        let joined = PathBuf::from(files.iter().map(|f| f.to_string_lossy().into_owned()).collect::<Vec<_>>().join(" "));
        if joined.exists() || joined.parent().map(|p| p.as_os_str().is_empty() || p.exists()).unwrap_or(false) && !files[0].exists() {
            files = vec![joined];
        }
    }
    // Windows notepad opens "name" as "name.txt" when "name" doesn't exist
    for f in files.iter_mut() {
        if !f.exists() && f.extension().is_none() {
            let t = f.with_extension("txt");
            if t.exists() {
                *f = t;
            }
        }
    }
    Args { files, new_window, after_update }
}

fn main() -> eframe::Result<()> {
    // admin-only helper modes (started by the app itself through the UAC prompt)
    let raw: Vec<String> = std::env::args().collect();
    #[cfg(windows)]
    if raw.len() >= 3 && raw[1] == "--notepad-redirect" {
        std::process::exit(system::elevated_redirect(raw[2] == "on"));
    }
    if raw.len() >= 2 && raw[1] == "--uninstall" {
        let r = system::uninstall();
        std::process::exit(if r.is_ok() { 0 } else { 1 });
    }

    let args = parse_args();
    if !args.new_window && ipc::send_to_running(&args.files) {
        return Ok(());
    }
    update::cleanup();

    #[cfg(windows)]
    unsafe {
        windows_sys::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(windows_sys::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    let icon = {
        let rgba = include_bytes!("../assets/icon256.rgba");
        eframe::egui::IconData { rgba: rgba.to_vec(), width: 256, height: 256 }
    };
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("Floppad")
            .with_app_id("floppa-notepad")
            .with_inner_size([960.0, 640.0])
            .with_min_inner_size([360.0, 240.0])
            .with_drag_and_drop(true)
            .with_icon(icon),
        // no MSAA, no depth buffer: a text editor needs none of it
        multisampling: 0,
        depth_buffer: 0,
        stencil_buffer: 0,
        persist_window: true,
        ..Default::default()
    };
    let owner = !args.new_window;
    let res = floppa_window::open("Floppa Notepad", options, Box::new(move |cc| Ok(Box::new(app::App::new(cc, args)))));
    if owner {
        ipc::clear();
    }
    res
}
