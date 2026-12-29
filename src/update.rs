//! Self-update from https://floppanotepad.pages.dev/version.json (only after a yes to "Allow automatic updates?", or by hand).
//! The download is checked against the SHA-256 in version.json before it replaces anything.

use serde::Deserialize;
use sha2::{Digest, Sha256};

pub const BASE: &str = "https://floppanotepad.pages.dev";

#[derive(Clone, Debug, Deserialize)]
pub struct Info {
    pub version: String,
    pub notes: String,
    pub windows: Asset,
    pub linux: Asset,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Asset {
    pub file: String,
    pub sha256: String,
}

impl Info {
    pub fn asset(&self) -> &Asset {
        if cfg!(windows) { &self.windows } else { &self.linux }
    }
}

/// Where this program is, looked up once at the start: after an update Linux would call the running one "(deleted)"
pub fn exe() -> std::io::Result<std::path::PathBuf> {
    static EXE: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    if let Some(p) = EXE.get() {
        return Ok(p.clone());
    }
    let p = std::env::current_exe()?;
    Ok(EXE.get_or_init(|| p).clone())
}

pub fn newer(remote: &str, local: &str) -> bool {
    let p = |s: &str| -> Vec<u32> { s.trim_start_matches('v').split('.').map(|x| x.parse().unwrap_or(0)).collect() };
    let (a, b) = (p(remote), p(local));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (a.get(i).copied().unwrap_or(0), b.get(i).copied().unwrap_or(0));
        if x != y {
            return x > y;
        }
    }
    false
}

/// Downloads with the system's own curl (built into Windows 10/11 and every Linux),
/// so the app doesn't need to carry its own TLS stack: that keeps the exe smaller.
fn fetch(url: &str) -> Result<Vec<u8>, String> {
    let mut cmd = std::process::Command::new(if cfg!(windows) { "curl.exe" } else { "curl" });
    cmd.args(["-fsSL", "--max-time", "120", "--proto", "=https", "-A"])
        .arg(format!("FloppaNotepad/{}", crate::VERSION))
        .arg(url);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let out = cmd.output().map_err(|e| format!("curl isn't available: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(if err.trim().is_empty() { "No connection to the update server.".into() } else { err.trim().to_string() });
    }
    Ok(out.stdout)
}

pub fn check() -> Result<Info, String> {
    let body = fetch(&format!("{BASE}/version.json"))?;
    serde_json::from_slice(&body).map_err(|e| e.to_string())
}

/// Downloads the new version, checks it and swaps it in. Returns the path to start.
pub fn install(info: &Info) -> Result<std::path::PathBuf, String> {
    let a = info.asset();
    let bytes = fetch(&format!("{BASE}/{}", a.file))?;
    let got = hex(&Sha256::digest(&bytes));
    if !got.eq_ignore_ascii_case(&a.sha256) {
        return Err("The download didn't match its checksum, so nothing was changed. Try again later.".into());
    }
    let exe = crate::update::exe().map_err(|e| e.to_string())?;
    let dir = exe.parent().ok_or("no folder")?;
    let new = dir.join(".floppa-notepad-update.new");
    std::fs::write(&new, &bytes).map_err(|e| format!("Couldn't write the update: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755));
    }
    // a running exe can be renamed (Windows) / replaced (Linux), so: old -> .old, new -> exe
    let old = exe.with_extension("old");
    let _ = std::fs::remove_file(&old);
    #[cfg(windows)]
    std::fs::rename(&exe, &old).map_err(|e| format!("Couldn't replace the app: {e}"))?;
    if let Err(e) = std::fs::rename(&new, &exe) {
        #[cfg(windows)]
        let _ = std::fs::rename(&old, &exe);
        return Err(format!("Couldn't replace the app: {e}"));
    }
    Ok(exe)
}

/// Leftover from the last update.
pub fn cleanup() {
    if let Ok(exe) = crate::update::exe() {
        let _ = std::fs::remove_file(exe.with_extension("old"));
    }
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn versions() {
        assert!(super::newer("1.0.1", "1.0.0"));
        assert!(super::newer("1.10.0", "1.9.9"));
        assert!(!super::newer("1.0.0", "1.0.0"));
        assert!(!super::newer("0.9", "1.0.0"));
    }
}
