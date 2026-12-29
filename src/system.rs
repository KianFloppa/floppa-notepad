//! Making Floppa Notepad the system's notepad.
//!
//! Windows:
//! * "Install": copies the exe to %LOCALAPPDATA%\Programs\Floppa Notepad, adds a Start menu
//!   shortcut, registers the app for text files (current user only, no admin) and adds an
//!   entry to "Installed apps" so it can be uninstalled like any other app.
//! * "Replace Windows Notepad": sets the standard "Image File Execution Options" redirect
//!   (the same trick Notepad++ uses), so anything that starts notepad.exe opens Floppa
//!   Notepad instead. Needs admin once. Fully reversible; nothing of Windows is deleted.
//! * "Remove the Windows 11 Notepad app": uninstalls the Store Notepad for this user
//!   (it can be reinstalled any time).
//!
//! Linux: "Install" copies the binary to ~/.local/bin, adds a .desktop entry and icon,
//! and can make it the default app for plain text.

#[cfg(windows)]
pub use win::*;

#[cfg(not(windows))]
pub use linux::*;

/// Script files must keep running on double-click. Floppa Notepad only offers "Edit with Floppa Notepad" for them.
pub const SCRIPTS: &[&str] = &[".bat", ".cmd", ".ps1", ".reg", ".vbs", ".js"];

pub const EXTENSIONS: &[&str] = &[
    ".txt", ".log", ".ini", ".cfg", ".conf", ".md", ".csv", ".json", ".xml", ".yaml", ".yml", ".toml", ".nfo", ".srt", ".gitignore", ".env", ".properties", ".sql", ".diz", ".text",
];

#[derive(Clone, Debug, Default)]
pub struct Status {
    pub installed: bool,
    pub running_installed: bool,
    pub notepad_redirected: bool,
    pub redirect_points_here: bool,
    pub store_notepad: Option<bool>,
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::os::windows::process::CommandExt;
    use std::path::PathBuf;
    use std::process::Command;
    use winreg::enums::*;
    use winreg::RegKey;

    const NO_WINDOW: u32 = 0x0800_0000;
    const IFEO: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\notepad.exe";
    const PROGID: &str = "FloppaNotepad.Text";
    const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\FloppaNotepad";

    pub fn install_dir() -> PathBuf {
        let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("C:\\"));
        base.join("Programs").join("Floppa Notepad")
    }

    pub fn installed_exe() -> PathBuf {
        install_dir().join("FloppaNotepad.exe")
    }

    fn current_exe() -> PathBuf {
        crate::update::exe().unwrap_or_default()
    }

    fn same(a: &std::path::Path, b: &std::path::Path) -> bool {
        let ca = std::fs::canonicalize(a).unwrap_or_else(|_| a.to_path_buf());
        let cb = std::fs::canonicalize(b).unwrap_or_else(|_| b.to_path_buf());
        ca.to_string_lossy().to_lowercase() == cb.to_string_lossy().to_lowercase()
    }

    /// The exe that file associations and the notepad redirect should start.
    pub fn target_exe() -> PathBuf {
        if installed_exe().is_file() { installed_exe() } else { current_exe() }
    }

    fn redirect_value() -> Option<String> {
        let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
        hklm.open_subkey(IFEO).ok()?.get_value::<String, _>("Debugger").ok()
    }

    /// Quick checks only (registry + files). The Store app check is slow: see `store_notepad_installed`.
    pub fn status() -> Status {
        let installed = installed_exe().is_file();
        let red = redirect_value();
        let points_here = red.as_deref().map(|v| v.to_lowercase().contains("floppanotepad.exe")).unwrap_or(false);
        Status {
            installed,
            running_installed: installed && same(&current_exe(), &installed_exe()),
            notepad_redirected: red.is_some(),
            redirect_points_here: points_here,
            store_notepad: None,
        }
    }

    fn powershell(script: &str) -> Result<String, String> {
        let out = Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script])
            .creation_flags(NO_WINDOW)
            .output()
            .map_err(|e| e.to_string())?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).trim().lines().next().unwrap_or("PowerShell failed").to_string())
        }
    }

    pub fn store_notepad_installed() -> bool {
        powershell("if (Get-AppxPackage -Name Microsoft.WindowsNotepad) { 'yes' } else { 'no' }")
            .map(|s| s.contains("yes"))
            .unwrap_or(false)
    }

    pub fn remove_store_notepad() -> Result<(), String> {
        powershell("Get-AppxPackage -Name Microsoft.WindowsNotepad | Remove-AppxPackage -ErrorAction Stop").map(|_| ())
    }

    pub fn reinstall_store_notepad() {
        // opens the official Windows Notepad page in the Microsoft Store app
        open_uri("ms-windows-store://pdp/?ProductId=9MSMLRH6LZF3");
    }

    pub fn open_uri(uri: &str) {
        let _ = Command::new("explorer.exe").arg(uri).creation_flags(NO_WINDOW).spawn();
    }

    pub fn open_default_apps() {
        open_uri("ms-settings:defaultapps?registeredAppUser=Floppa%20Notepad");
    }

    /// Copies the exe into the install folder and registers it (current user, no admin needed).
    pub fn install() -> Result<(), String> {
        let dir = install_dir();
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let cur = current_exe();
        if !same(&cur, &installed_exe()) {
            // an older installed copy may be running: move it out of the way first
            let old = dir.join("FloppaNotepad.old.exe");
            let _ = std::fs::remove_file(&old);
            if installed_exe().exists() {
                let _ = std::fs::rename(installed_exe(), &old);
            }
            std::fs::copy(&cur, installed_exe()).map_err(|e| format!("Copying failed: {e}"))?;
        }
        register(&installed_exe())?;
        // Start menu shortcut
        // the shortcut was called "Floppa Notepad" before the app was renamed
        let _ = std::fs::remove_file(start_menu_link().with_file_name("Floppa Notepad.lnk"));
        let lnk = start_menu_link();
        let script = format!(
            "$s=(New-Object -ComObject WScript.Shell).CreateShortcut('{}');$s.TargetPath='{}';$s.WorkingDirectory='{}';$s.Description='Fast, lightweight notepad';$s.Save()",
            ps_quote(&lnk.display().to_string()),
            ps_quote(&installed_exe().display().to_string()),
            ps_quote(&dir.display().to_string())
        );
        powershell(&script)?;
        notify_assoc_changed();
        Ok(())
    }

    fn ps_quote(s: &str) -> String {
        s.replace('\'', "''")
    }

    fn start_menu_link() -> PathBuf {
        let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_default();
        base.join(r"Microsoft\Windows\Start Menu\Programs\Floppad.lnk")
    }

    fn register(exe: &std::path::Path) -> Result<(), String> {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let exe_s = exe.display().to_string();
        let cmd = format!("\"{exe_s}\" \"%1\"");
        let e = |r: std::io::Result<()>| r.map_err(|e| format!("Registry: {e}"));

        let (prog, _) = hkcu.create_subkey(format!(r"Software\Classes\{PROGID}")).map_err(|e| e.to_string())?;
        e(prog.set_value("", &"Text Document"))?;
        let (icon, _) = prog.create_subkey("DefaultIcon").map_err(|e| e.to_string())?;
        e(icon.set_value("", &format!("\"{exe_s}\",0")))?;
        let (open, _) = prog.create_subkey(r"shell\open\command").map_err(|e| e.to_string())?;
        e(open.set_value("", &cmd))?;

        let (app, _) = hkcu.create_subkey(r"Software\Classes\Applications\FloppaNotepad.exe").map_err(|e| e.to_string())?;
        e(app.set_value("FriendlyAppName", &"Floppad"))?;
        let (aopen, _) = app.create_subkey(r"shell\open\command").map_err(|e| e.to_string())?;
        e(aopen.set_value("", &cmd))?;
        let (types, _) = app.create_subkey("SupportedTypes").map_err(|e| e.to_string())?;

        let (caps, _) = hkcu.create_subkey(r"Software\FloppaNotepad\Capabilities").map_err(|e| e.to_string())?;
        e(caps.set_value("ApplicationName", &"Floppad"))?;
        e(caps.set_value("ApplicationDescription", &"Fast, lightweight notepad. No AI, no account, no bloat."))?;
        let (fa, _) = caps.create_subkey("FileAssociations").map_err(|e| e.to_string())?;

        for ext in EXTENSIONS {
            e(types.set_value(*ext, &""))?;
            e(fa.set_value(*ext, &PROGID))?;
            let (owp, _) = hkcu.create_subkey(format!(r"Software\Classes\{ext}\OpenWithProgids")).map_err(|e| e.to_string())?;
            e(owp.set_value(PROGID, &""))?;
        }
        // "Edit with Floppa Notepad" in the right-click menu of every file
        let (ctxk, _) = hkcu.create_subkey(r"Software\Classes\*\shell\FloppaNotepad").map_err(|e| e.to_string())?;
        e(ctxk.set_value("", &"Edit with Floppad"))?;
        e(ctxk.set_value("Icon", &format!("\"{exe_s}\",0")))?;
        let (ctxc, _) = ctxk.create_subkey("command").map_err(|e| e.to_string())?;
        e(ctxc.set_value("", &cmd))?;

        let (reg, _) = hkcu.create_subkey(r"Software\RegisteredApplications").map_err(|e| e.to_string())?;
        e(reg.set_value("Floppa Notepad", &r"Software\FloppaNotepad\Capabilities"))?;

        let (un, _) = hkcu.create_subkey(UNINSTALL).map_err(|e| e.to_string())?;
        e(un.set_value("DisplayName", &"Floppad (Floppa Notepad)"))?;
        e(un.set_value("DisplayVersion", &crate::VERSION))?;
        e(un.set_value("Publisher", &"KianFloppa"))?;
        e(un.set_value("DisplayIcon", &format!("\"{exe_s}\",0")))?;
        e(un.set_value("InstallLocation", &install_dir().display().to_string()))?;
        e(un.set_value("UninstallString", &format!("\"{exe_s}\" --uninstall")))?;
        e(un.set_value("URLInfoAbout", &"https://floppanotepad.pages.dev"))?;
        e(un.set_value("NoModify", &1u32))?;
        e(un.set_value("NoRepair", &1u32))?;
        let size_kb = std::fs::metadata(exe).map(|m| (m.len() / 1024) as u32).unwrap_or(0);
        e(un.set_value("EstimatedSize", &size_kb))?;
        Ok(())
    }

    /// After the rename to Floppad: an installed copy refreshes its Start menu entry and names once.
    pub fn refresh_after_rename() {
        let old = start_menu_link().with_file_name("Floppa Notepad.lnk");
        if old.exists() && same(&current_exe(), &installed_exe()) {
            let _ = install();
        }
    }

    /// Undo what older versions did to script files (.bat and others): take Floppa Notepad out of their
    /// "open with" list and remove a default-app choice that points here, so they run again on double-click.
    pub fn fix_script_types() {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let mut changed = false;
        for ext in SCRIPTS {
            if let Ok(k) = hkcu.open_subkey_with_flags(format!(r"Software\Classes\{ext}\OpenWithProgids"), KEY_ALL_ACCESS) {
                if k.delete_value(PROGID).is_ok() {
                    changed = true;
                }
            }
            if let Ok(k) = hkcu.open_subkey_with_flags(r"Software\FloppaNotepad\Capabilities\FileAssociations", KEY_SET_VALUE) {
                let _ = k.delete_value(*ext);
            }
            if let Ok(k) = hkcu.open_subkey_with_flags(r"Software\Classes\Applications\FloppaNotepad.exe\SupportedTypes", KEY_SET_VALUE) {
                let _ = k.delete_value(*ext);
            }
            let fe = format!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\{ext}");
            let choice: String = hkcu.open_subkey(format!(r"{fe}\UserChoice")).and_then(|k| k.get_value("ProgId")).unwrap_or_default();
            if choice == PROGID || choice.to_ascii_lowercase().contains("floppanotepad") {
                // the choice is locked by Windows; reg.exe can remove it after the lock is cleared
                let _ = std::process::Command::new("reg.exe")
                    .args(["delete", &format!(r"HKCU\{fe}\UserChoice"), "/f"])
                    .creation_flags(0x0800_0000)
                    .status();
                changed = true;
            }
            if let Ok(k) = hkcu.open_subkey_with_flags(format!(r"{fe}\OpenWithProgids"), KEY_SET_VALUE) {
                let _ = k.delete_value(PROGID);
            }
        }
        if changed {
            notify_assoc_changed();
        }
    }

    fn unregister() {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let _ = hkcu.delete_subkey_all(format!(r"Software\Classes\{PROGID}"));
        let _ = hkcu.delete_subkey_all(r"Software\Classes\Applications\FloppaNotepad.exe");
        let _ = hkcu.delete_subkey_all(r"Software\Classes\*\shell\FloppaNotepad");
        let _ = hkcu.delete_subkey_all(r"Software\FloppaNotepad");
        if let Ok(k) = hkcu.open_subkey_with_flags(r"Software\RegisteredApplications", KEY_SET_VALUE) {
            let _ = k.delete_value("Floppa Notepad");
        }
        for ext in EXTENSIONS.iter().chain(SCRIPTS) {
            if let Ok(k) = hkcu.open_subkey_with_flags(format!(r"Software\Classes\{ext}\OpenWithProgids"), KEY_SET_VALUE) {
                let _ = k.delete_value(PROGID);
            }
        }
        let _ = hkcu.delete_subkey_all(UNINSTALL);
        notify_assoc_changed();
    }

    fn notify_assoc_changed() {
        unsafe {
            use windows_sys::Win32::UI::Shell::{SHChangeNotify, SHCNE_ASSOCCHANGED, SHCNF_IDLIST};
            SHChangeNotify(SHCNE_ASSOCCHANGED as i32, SHCNF_IDLIST, std::ptr::null(), std::ptr::null());
        }
    }

    /// Runs this exe again as admin with one argument (Windows shows its UAC prompt).
    fn run_elevated(arg: &str) -> Result<(), String> {
        use windows_sys::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
        use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE};
        use windows_sys::Win32::Foundation::CloseHandle;
        let w = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
        let verb = w("runas");
        let file = w(&current_exe().display().to_string());
        let params = w(arg);
        unsafe {
            let mut info: SHELLEXECUTEINFOW = std::mem::zeroed();
            info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
            info.fMask = SEE_MASK_NOCLOSEPROCESS;
            info.lpVerb = verb.as_ptr();
            info.lpFile = file.as_ptr();
            info.lpParameters = params.as_ptr();
            info.nShow = 0;
            if ShellExecuteExW(&mut info) == 0 {
                return Err("Admin permission was not given.".into());
            }
            if !info.hProcess.is_null() {
                WaitForSingleObject(info.hProcess, INFINITE);
                let mut code = 1u32;
                GetExitCodeProcess(info.hProcess, &mut code);
                CloseHandle(info.hProcess);
                if code != 0 {
                    return Err(format!("The change failed (code {code})."));
                }
            }
        }
        Ok(())
    }

    /// Called in the elevated copy: `--notepad-redirect on|off`.
    pub fn elevated_redirect(on: bool) -> i32 {
        let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
        if on {
            let exe = target_exe().display().to_string();
            match hklm.create_subkey(IFEO) {
                Ok((k, _)) => {
                    // -z tells Floppa Notepad to skip the next argument (the original notepad.exe path)
                    if k.set_value("Debugger", &format!("\"{exe}\" -z")).is_ok() { 0 } else { 2 }
                }
                Err(_) => 3,
            }
        } else {
            match hklm.open_subkey_with_flags(IFEO, KEY_SET_VALUE | KEY_QUERY_VALUE) {
                Ok(k) => {
                    let _ = k.delete_value("Debugger");
                    0
                }
                Err(_) => 0,
            }
        }
    }

    pub fn set_notepad_redirect(on: bool) -> Result<(), String> {
        run_elevated(if on { "--notepad-redirect on" } else { "--notepad-redirect off" })
    }

    /// `--uninstall` from "Installed apps": removes everything this app added.
    pub fn uninstall() -> Result<(), String> {
        if redirect_value().map(|v| v.to_lowercase().contains("floppanotepad.exe")).unwrap_or(false) {
            // without this, notepad.exe would point to a deleted program
            set_notepad_redirect(false)?;
        }
        unregister();
        let _ = std::fs::remove_file(start_menu_link());
        let _ = std::fs::remove_file(start_menu_link().with_file_name("Floppa Notepad.lnk"));
        // the running exe can't delete itself: a hidden cmd does it after we exit
        let dir = install_dir();
        if dir.exists() {
            let _ = Command::new("cmd.exe")
                .args(["/C", &format!("ping 127.0.0.1 -n 3 > nul & rmdir /S /Q \"{}\"", dir.display())])
                .creation_flags(NO_WINDOW)
                .spawn();
        }
        Ok(())
    }

}

#[cfg(not(windows))]
mod linux {
    use super::*;
    use std::path::PathBuf;
    use std::process::Command;

    fn home() -> PathBuf {
        std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/tmp"))
    }
    fn data_home() -> PathBuf {
        std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| home().join(".local/share"))
    }
    /// Installed by the system's package manager (FloppaOS ships it this way): it brings the menu entry
    /// and the updates, so the app must not install or update a second copy of itself.
    pub fn packaged() -> bool {
        crate::update::exe().map(|e| e.starts_with("/usr")).unwrap_or(false)
    }
    pub fn installed_exe() -> PathBuf {
        if packaged() {
            return PathBuf::from("/usr/bin/floppa-notepad");
        }
        home().join(".local/bin/floppa-notepad")
    }
    fn desktop_file() -> PathBuf {
        data_home().join("applications/floppa-notepad.desktop")
    }
    fn icon_file() -> PathBuf {
        data_home().join("icons/hicolor/256x256/apps/floppa-notepad.png")
    }

    pub fn status() -> Status {
        let cur = crate::update::exe().ok().and_then(|p| std::fs::canonicalize(p).ok());
        let inst = std::fs::canonicalize(installed_exe()).ok();
        Status {
            installed: packaged() || (installed_exe().is_file() && desktop_file().is_file()),
            running_installed: cur.is_some() && cur == inst,
            ..Default::default()
        }
    }

    pub fn install() -> Result<(), String> {
        let cur = crate::update::exe().map_err(|e| e.to_string())?;
        std::fs::create_dir_all(installed_exe().parent().unwrap()).map_err(|e| e.to_string())?;
        let same = std::fs::canonicalize(&cur).ok() == std::fs::canonicalize(installed_exe()).ok();
        if !same {
            let tmp = installed_exe().with_extension("new");
            std::fs::copy(&cur, &tmp).map_err(|e| e.to_string())?;
            std::fs::rename(&tmp, installed_exe()).map_err(|e| e.to_string())?;
        }
        std::fs::create_dir_all(icon_file().parent().unwrap()).map_err(|e| e.to_string())?;
        std::fs::write(icon_file(), crate::ICON_PNG).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(desktop_file().parent().unwrap()).map_err(|e| e.to_string())?;
        let desktop = format!(
            "[Desktop Entry]\nType=Application\nName=Floppad\nGenericName=Text Editor (Floppa Notepad)\nComment=Fast, lightweight notepad. No AI, no account, no bloat.\nExec=\"{}\" %F\nIcon=floppa-notepad\nTerminal=false\nCategories=Utility;TextEditor;\nMimeType=text/plain;text/x-log;text/markdown;application/json;text/csv;application/xml;text/x-ini;\nStartupWMClass=floppa-notepad\nKeywords=text;editor;notepad;floppa;floppad;\n",
            installed_exe().display()
        );
        std::fs::write(desktop_file(), desktop).map_err(|e| e.to_string())?;
        let _ = Command::new("update-desktop-database").arg(desktop_file().parent().unwrap()).status();
        Ok(())
    }

    pub fn set_default_for_text() -> Result<(), String> {
        if !packaged() && !desktop_file().is_file() {
            install()?;
        }
        let ok = Command::new("xdg-mime").args(["default", "floppa-notepad.desktop", "text/plain"]).status().map(|s| s.success()).unwrap_or(false);
        if ok { Ok(()) } else { Err("xdg-mime is not available on this system.".into()) }
    }

    pub fn uninstall() -> Result<(), String> {
        let _ = std::fs::remove_file(desktop_file());
        let _ = std::fs::remove_file(icon_file());
        let _ = std::fs::remove_file(installed_exe());
        Ok(())
    }

    pub fn open_uri(uri: &str) {
        let _ = Command::new("xdg-open").arg(uri).spawn();
    }
}

/// Opens a web page in the default browser.
pub fn open_url(url: &str) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("rundll32.exe").args(["url.dll,FileProtocolHandler", url]).creation_flags(0x0800_0000).spawn();
    }
    #[cfg(not(windows))]
    {
        let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    }
}

/// Is there an emoji window? Windows has one, FloppaOS too
pub fn has_emoji() -> bool {
    cfg!(windows) || (cfg!(target_os = "linux") && std::path::Path::new("/usr/lib/floppaos/emoji").exists())
}

/// Opens it. What is chosen there arrives here like something pasted
pub fn emoji() {
    #[cfg(target_os = "linux")]
    floppa_window::start(std::process::Command::new("/usr/lib/floppaos/emoji"));
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VK_LWIN, VK_OEM_PERIOD};
        let key = |k, up| INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: k, wScan: 0, dwFlags: if up { KEYEVENTF_KEYUP } else { 0 }, time: 0, dwExtraInfo: 0 } } };
        let all = [key(VK_LWIN, false), key(VK_OEM_PERIOD, false), key(VK_OEM_PERIOD, true), key(VK_LWIN, true)];
        SendInput(all.len() as u32, all.as_ptr(), std::mem::size_of::<INPUT>() as i32);
    }
}
