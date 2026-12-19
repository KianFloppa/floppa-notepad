# Floppad (Floppa Notepad)

A fast, lightweight Notepad replacement for **Windows and Linux**, written in Rust.
Tabs, find and replace across all tabs, spell check, Markdown view, printing, huge files and every encoding Notepad supports.
**No AI, no account, no bloat.**

**Download:** https://floppanotepad.pages.dev/download/ (one file, no installer needed)

![Floppad icon](assets/icon256.png)

## Features

- **Fast, also with huge files.** Text lives in a rope (`ropey`), and only the lines on screen are laid out and drawn.
  A 150 MB / 1.5 million line log opens in the background, jumps to its last line and searches instantly.
  When nothing changes the app does nothing (no animations, no background work); the cursor blink is one repaint every 530 ms and can be switched off.
- **Tabs and sessions.** Ctrl+N / Ctrl+W / Ctrl+Tab / Ctrl+1..9, middle-click to close. Closing the window keeps every tab,
  unsaved text included, like the Windows 11 Notepad (can be switched off; then it asks about unsaved changes).
  The session is also saved 1.5 s after every change, so even a crash or power cut loses nothing.
- **One window.** Opening a file while the app runs adds a tab to the open window (handed over in a few milliseconds through a
  local, token-protected connection). Ctrl+Shift+N opens a second window.
- **Find and replace.** Ctrl+F / Ctrl+H / F3 / Shift+F3, match case, whole word, regular expressions with `$1` groups, every match
  highlighted with a count, Replace all as one undo step.
- **Editing.** Undo/redo grouped per word, smart Home, Ctrl+Backspace/Delete per word, auto-indent, Tab/Shift+Tab on selections,
  duplicate line (Ctrl+D), move lines (Alt+Up/Down), go to line (Ctrl+G), time/date (F5), sort lines, remove duplicate/empty lines,
  trim trailing spaces, UPPER/lower/Title case, copy or cut the whole line when nothing is selected.
- **Files.** UTF-8 (with/without BOM), UTF-16 LE/BE, ANSI (Windows-1252) and CRLF/LF/CR, detected on open and kept on save;
  change both in the status bar. Warns before ANSI would lose characters. Saves through a temp file + rename.
  Reloads files changed by other programs (asks if the tab has unsaved changes). Drag and drop, recent files.
- **Looks.** Light/dark/system theme, Consolas (like Notepad), Cascadia Mono, Lucida Console, Courier New or any common Linux
  monospace font, zoom (Ctrl+Plus/Minus/0, Ctrl+wheel), line numbers, word wrap (Alt+Z), visible whitespace, status bar with
  line, column, characters and words.
- **Markdown view.** `.md` files open formatted (pulldown-cmark): headings, bold/italic, lists, task boxes, quotes, code, tables,
  clickable links. Status bar switch *Formatted / Plain text* or Ctrl+Shift+M; double-click a block to edit it there.
- **Spell check** (off by default). Windows: the built-in Windows spell checker (`ISpellChecker`, the languages Windows has).
  Linux: installed Hunspell dictionaries via `spellbook`. Runs on a background thread, only for the lines on screen; skips
  file names, URLs, camelCase, acronyms. Right-click: suggestions, Add to dictionary, Ignore.
- **Printing** (Ctrl+P). Windows: the standard print dialog and GDI, Notepad-style header (file name) and footer (page number),
  word-wrapped lines, selection and page ranges. Linux: CUPS (`lp`).
- **Find in all tabs.** "All tabs" in the find bar makes Next/Previous continue into the other tabs. Save all: Ctrl+Alt+S.
- **Right-click menu** with the edit actions (and spelling suggestions).
- **Every script.** Fallback fonts for CJK, Thai, Indic, symbols etc. are loaded from the system **only when a file needs them**.
- **Self-update** from `floppanotepad.pages.dev/version.json` (once a day, can be switched off). The download is checked against
  its SHA-256 before it replaces anything. It uses the system's own `curl` (built into Windows 10/11), so the app carries no TLS stack.
- **Notepad-compatible command line:** `FloppaNotepad.exe [file...]`, `/A /W /P` switches are accepted, unquoted paths with spaces
  work, and `name` opens `name.txt` like Notepad does.


## Make it your notepad

All in the app under **Settings > Make it your notepad**.

### Windows

| Step | What it does | Admin? | Undo |
|---|---|---|---|
| 1. Install | Copies the exe to `%LOCALAPPDATA%\Programs\Floppa Notepad`, Start menu shortcut, "Open with", "Edit with Floppa Notepad" in the right-click menu, entry in Installed apps | No | Uninstall in Windows Settings |
| 2. Default for text files | Opens Windows Settings > Default apps on the app's page (Windows doesn't let apps set this themselves) | No | Pick another app there |
| 3. Replace notepad.exe | Sets `HKLM\...\Image File Execution Options\notepad.exe` `Debugger = "...\FloppaNotepad.exe" -z` (the method Notepad++ uses). Every `notepad.exe` start opens Floppa Notepad. Nothing of Windows is deleted | Once (UAC) | "Undo" button, or uninstall (does it too) |
| 4. Remove the Windows 11 Notepad app | `Get-AppxPackage Microsoft.WindowsNotepad \| Remove-AppxPackage` for the current user | No | "Reinstall it" button (opens the Store page) |

Registry keys written (all under `HKCU` except step 3):
`Software\Classes\FloppaNotepad.Text`, `Software\Classes\Applications\FloppaNotepad.exe`,
`Software\Classes\<ext>\OpenWithProgids`, `Software\Classes\*\shell\FloppaNotepad`,
`Software\FloppaNotepad\Capabilities`, `Software\RegisteredApplications`,
`Software\Microsoft\Windows\CurrentVersion\Uninstall\FloppaNotepad`.
`FloppaNotepad.exe --uninstall` (what "Installed apps" runs) removes all of them, undoes step 3 and deletes the install folder.

Why the classic `C:\Windows\System32\notepad.exe` isn't deleted: it's protected by Windows (TrustedInstaller), Windows Update and
`sfc` would put it back, and the redirect in step 3 already makes it unreachable.

### Linux

**Install** copies the binary to `~/.local/bin/floppa-notepad` and writes `~/.local/share/applications/floppa-notepad.desktop`
plus an icon. **Make default** runs `xdg-mime default floppa-notepad.desktop text/plain`.

## Where things are saved

| | Windows | Linux |
|---|---|---|
| Settings | `%APPDATA%\FloppaNotepad\settings.json` | `~/.config/floppa-notepad/settings.json` |
| Session (open tabs, unsaved text) | `%APPDATA%\FloppaNotepad\session\` | `~/.config/floppa-notepad/session/` |
| Window size/position | eframe's own storage | eframe's own storage |

## Privacy

No telemetry, no crash reports, no account. The only network access is the update check described above.

## Building

```bash
cargo run                      # debug build for your system
cargo test                     # unit tests (undo, encodings, search, versions)
./release.sh "what changed"    # Windows + Linux release builds into site/, plus the website
```

`release.sh` needs `rustup target add x86_64-pc-windows-gnu`, `mingw-w64`, and `cargo-zigbuild` with `zig`
(the Linux build targets glibc 2.31, so it runs on Ubuntu 20.04 / Debian 11 and newer).
GitHub Actions (`.github/workflows/ci.yml`) tests and builds on Windows and Linux for every push; a `v*` tag also makes a GitHub release.

### Code map

| File | What's in it |
|---|---|
| `src/main.rs` | Command line (Notepad-compatible, `-z` for the notepad.exe redirect), single instance hand-off, window setup |
| `src/app.rs` | Window: tabs, menus, find bar, status bar, settings page, dialogs, session, updates |
| `src/editor.rs` | The text widget: virtualized layout and drawing, word wrap, keyboard, mouse, IME, scrollbars |
| `src/doc.rs` | A document: rope, selection, undo/redo with grouping, save state |
| `src/encoding.rs` | Encoding and line-ending detection and conversion |
| `src/find.rs` | Search and replace (regex based) |
| `src/markdown.rs` | Formatted Markdown view |
| `src/spell.rs` | Spell check worker (Windows spell checker / Hunspell dictionaries) |
| `src/print.rs` | Printing (Windows print dialog + GDI, CUPS on Linux) and line wrapping for pages |
| `src/fonts.rs` | System fonts, lazy fallback fonts |
| `src/settings.rs` | Settings and session files |
| `src/system.rs` | Install, file associations, notepad.exe redirect, Store app removal (Windows); .desktop and xdg-mime (Linux) |
| `src/ipc.rs` | Hand-off of files to the running window |
| `src/update.rs` | Self-update |
| `tools/build_site.py` | Builds the website in `site/` (Cloudflare Pages deploys `site/` on every push to `main`) |

## Website

https://floppanotepad.pages.dev is the `site/` folder of this repo, deployed by Cloudflare Pages (project `floppanotepad`, no build
command, output folder `site`). Edit `tools/build_site.py` / `tools/site/`, never the built files.
`site/version.json` and the two binaries in `site/` are what the in-app updater reads: don't move them.

## Support

Floppa Notepad is free. If it helps you, you can support me on [Patreon](https://www.patreon.com/c/kianfloppa).

## License

MIT, see [LICENSE](LICENSE). Not affiliated with Microsoft. Windows and Notepad are trademarks of Microsoft Corporation.
