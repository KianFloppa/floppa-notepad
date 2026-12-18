// Embeds the icon and Windows version info, so Task Manager / Explorer show
// "Floppa Notepad" by KianFloppa with its own icon and version.
fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let v = env!("CARGO_PKG_VERSION");
    let mut parts: Vec<u32> = v.split('.').map(|p| p.parse().unwrap_or(0)).collect();
    parts.resize(4, 0);
    let commas = parts.iter().map(|p| p.to_string()).collect::<Vec<_>>().join(",");
    let rc = format!(
        r#"#include <winver.h>
1 ICON "assets/icon.ico"
1 VERSIONINFO
FILEVERSION {commas}
PRODUCTVERSION {commas}
FILEFLAGSMASK 0x3fL
FILEFLAGS 0x0L
FILEOS VOS_NT_WINDOWS32
FILETYPE VFT_APP
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "CompanyName", "KianFloppa"
      VALUE "FileDescription", "Floppa Notepad"
      VALUE "FileVersion", "{v}"
      VALUE "InternalName", "FloppaNotepad"
      VALUE "OriginalFilename", "FloppaNotepad.exe"
      VALUE "ProductName", "Floppa Notepad"
      VALUE "ProductVersion", "{v}"
      VALUE "LegalCopyright", "KianFloppa"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#
    );
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("app.rc");
    std::fs::write(&out, rc).unwrap();
    // include path for assets/icon.ico
    std::env::set_var("RC_FLAGS", "");
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=Cargo.toml");
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    let rc_text = std::fs::read_to_string(&out).unwrap().replace("assets/icon.ico", &format!("{}/assets/icon.ico", manifest_dir.replace('\\', "/")));
    std::fs::write(&out, rc_text).unwrap();
    embed_resource::compile(&out, embed_resource::NONE).manifest_optional().unwrap();
}
