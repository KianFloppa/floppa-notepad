//! Printing. Windows: the normal Windows print dialog (every printer, "Microsoft Print to PDF" included),
//! pages drawn with GDI. Linux: the text goes to CUPS (`lp`), which lays out plain text itself.
//! Page layout like Notepad: file name at the top, "Page N" at the bottom, long lines wrap.

/// Splits text into printed lines: tabs become spaces, long lines wrap at a space when possible.
/// `fits(s)` says whether a string fits on one printed line.
pub fn wrap_lines(text: &str, tab: usize, fits: &mut dyn FnMut(&str) -> bool) -> Vec<String> {
    let mut out = Vec::new();
    for raw in text.split('\n') {
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        // expand tabs
        let mut line = String::with_capacity(raw.len());
        let mut col = 0;
        for ch in raw.chars() {
            if ch == '\t' {
                let n = tab - col % tab;
                line.extend(std::iter::repeat_n(' ', n));
                col += n;
            } else {
                line.push(ch);
                col += 1;
            }
        }
        if line.is_empty() || fits(&line) {
            out.push(line);
            continue;
        }
        let chars: Vec<char> = line.chars().collect();
        let mut start = 0;
        while start < chars.len() {
            // longest prefix that fits (binary search on the char count)
            let (mut lo, mut hi) = (1, chars.len() - start);
            while lo < hi {
                let mid = (lo + hi + 1) / 2;
                let s: String = chars[start..start + mid].iter().collect();
                if fits(&s) {
                    lo = mid;
                } else {
                    hi = mid - 1;
                }
            }
            let mut take = lo;
            if start + take < chars.len() {
                // break after the last space in that piece, if there is one not too far back
                if let Some(sp) = chars[start..start + take].iter().rposition(|c| *c == ' ') {
                    if sp > take / 3 {
                        take = sp + 1;
                    }
                }
            }
            out.push(chars[start..start + take].iter().collect::<String>().trim_end().to_string());
            start += take;
        }
    }
    // a final line break doesn't make an extra empty line
    if out.len() > 1 && out.last().map(|l| l.is_empty()).unwrap_or(false) && text.ends_with('\n') {
        out.pop();
    }
    out
}

#[cfg(windows)]
pub fn print(title: &str, text: &str, selection: Option<&str>, font: &str, tab: usize) -> Result<(), String> {
    use windows_sys::Win32::Foundation::{GlobalFree, SIZE};
    use windows_sys::Win32::Graphics::Gdi::*;
    use windows_sys::Win32::Storage::Xps::{AbortDoc, EndDoc, EndPage, StartDocW, StartPage, DOCINFOW};
    use windows_sys::Win32::UI::Controls::Dialogs::*;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;

    fn w(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }
    unsafe {
        let mut pd: PRINTDLGW = std::mem::zeroed();
        pd.lStructSize = std::mem::size_of::<PRINTDLGW>() as u32;
        pd.hwndOwner = GetActiveWindow();
        pd.Flags = PD_RETURNDC | PD_USEDEVMODECOPIESANDCOLLATE | if selection.is_some() { 0 } else { PD_NOSELECTION };
        pd.nFromPage = 1;
        pd.nToPage = 1;
        pd.nMinPage = 1;
        pd.nMaxPage = 0xFFFF;
        pd.nCopies = 1;
        if PrintDlgW(&mut pd) == 0 {
            let err = CommDlgExtendedError();
            return if err == 0 { Ok(()) } else { Err(format!("The print dialog failed (code {err:#x}). Is a printer set up?")) };
        }
        let free = |pd: &PRINTDLGW| {
            if !pd.hDevMode.is_null() {
                GlobalFree(pd.hDevMode);
            }
            if !pd.hDevNames.is_null() {
                GlobalFree(pd.hDevNames);
            }
        };
        let hdc = pd.hDC;
        if hdc.is_null() {
            free(&pd);
            return Err("The printer couldn't be opened.".into());
        }
        let body = if pd.Flags & PD_SELECTION != 0 { selection.unwrap_or(text) } else { text };
        let (from, to) = if pd.Flags & PD_PAGENUMS != 0 { (pd.nFromPage as usize, pd.nToPage as usize) } else { (1, usize::MAX) };

        let dpi_x = GetDeviceCaps(hdc, LOGPIXELSX as i32);
        let dpi_y = GetDeviceCaps(hdc, LOGPIXELSY as i32);
        let page_w = GetDeviceCaps(hdc, PHYSICALWIDTH as i32);
        let page_h = GetDeviceCaps(hdc, PHYSICALHEIGHT as i32);
        let off_x = GetDeviceCaps(hdc, PHYSICALOFFSETX as i32);
        let off_y = GetDeviceCaps(hdc, PHYSICALOFFSETY as i32);
        // Notepad's margins: 0.75" left and right, 1" top and bottom (measured from the paper edge)
        let left = dpi_x * 3 / 4 - off_x;
        let right = page_w - dpi_x * 3 / 4 - off_x;
        let top = dpi_y - off_y;
        let bottom = page_h - dpi_y - off_y;

        let face = w(font);
        let hfont = CreateFontW(-(11 * dpi_y / 72), 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 1 | (3 << 4), face.as_ptr());
        let old = SelectObject(hdc, hfont as _);
        let mut tm: TEXTMETRICW = std::mem::zeroed();
        GetTextMetricsW(hdc, &mut tm);
        let line_h = (tm.tmHeight + tm.tmExternalLeading).max(1);
        let width = (right - left).max(dpi_x);
        let mut fits = |s: &str| -> bool {
            let u: Vec<u16> = s.encode_utf16().collect();
            let mut sz = SIZE { cx: 0, cy: 0 };
            GetTextExtentPoint32W(hdc, u.as_ptr(), u.len() as i32, &mut sz);
            sz.cx <= width
        };
        let lines = wrap_lines(body, tab, &mut fits);
        // header and footer take one line each, plus a blank line of space
        let per_page = (((bottom - top) / line_h) - 4).max(1) as usize;
        let pages = lines.len().div_ceil(per_page).max(1);

        let name = w(title);
        let di = DOCINFOW { cbSize: std::mem::size_of::<DOCINFOW>() as i32, lpszDocName: name.as_ptr(), lpszOutput: std::ptr::null(), lpszDatatype: std::ptr::null(), fwType: 0 };
        let mut result = Ok(());
        if StartDocW(hdc, &di) <= 0 {
            result = Err("Printing couldn't start.".into());
        } else {
            let center = |s: &str, y: i32| {
                let u: Vec<u16> = s.encode_utf16().collect();
                let mut sz = SIZE { cx: 0, cy: 0 };
                GetTextExtentPoint32W(hdc, u.as_ptr(), u.len() as i32, &mut sz);
                TextOutW(hdc, left + (width - sz.cx).max(0) / 2, y, u.as_ptr(), u.len() as i32);
            };
            for p in 0..pages {
                if p + 1 < from || p + 1 > to {
                    continue;
                }
                if StartPage(hdc) <= 0 {
                    AbortDoc(hdc);
                    result = Err("The printer stopped the job.".into());
                    break;
                }
                center(title, top);
                let mut y = top + line_h * 2;
                for l in lines.iter().skip(p * per_page).take(per_page) {
                    let u: Vec<u16> = l.encode_utf16().collect();
                    TextOutW(hdc, left, y, u.as_ptr(), u.len() as i32);
                    y += line_h;
                }
                center(&format!("Page {}", p + 1), bottom - line_h);
                EndPage(hdc);
            }
            if result.is_ok() {
                EndDoc(hdc);
            }
        }
        SelectObject(hdc, old);
        DeleteObject(hfont as _);
        DeleteDC(hdc);
        free(&pd);
        result
    }
}

/// Linux: printers known to CUPS (`lpstat -e`), default first.
#[cfg(not(windows))]
pub fn printers() -> Vec<String> {
    let run = |args: &[&str]| std::process::Command::new("lpstat").args(args).output().ok().map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default();
    let mut list: Vec<String> = run(&["-e"]).lines().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    let def = run(&["-d"]);
    if let Some(d) = def.split(':').nth(1).map(|s| s.trim().to_string()) {
        if let Some(i) = list.iter().position(|p| *p == d) {
            let p = list.remove(i);
            list.insert(0, p);
        }
    }
    list
}

#[cfg(not(windows))]
pub fn print_to(printer: &str, title: &str, text: &str, copies: u32) -> Result<(), String> {
    use std::io::Write;
    let mut child = std::process::Command::new("lp")
        .args(["-d", printer, "-t", title, "-n", &copies.max(1).to_string(), "-o", "prettyprint=false", "-o", "page-top=72", "-o", "page-bottom=72", "-o", "page-left=54", "-o", "page-right=54", "-"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|_| "Printing needs CUPS (the lp command), which isn't installed.".to_string())?;
    child.stdin.take().unwrap().write_all(text.as_bytes()).map_err(|e| e.to_string())?;
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wraps_at_spaces_and_expands_tabs() {
        let mut fits = |s: &str| s.chars().count() <= 10;
        let l = wrap_lines("short\n\tx\nthe quick brown fox jumps\n0123456789ABCDEF\n", 4, &mut fits);
        assert_eq!(l, vec!["short", "    x", "the quick", "brown fox", "jumps", "0123456789", "ABCDEF"]);
    }
    #[test]
    fn empty_and_crlf() {
        let mut fits = |s: &str| s.chars().count() <= 80;
        assert_eq!(wrap_lines("a\r\n\r\nb", 4, &mut fits), vec!["a", "", "b"]);
        assert_eq!(wrap_lines("", 4, &mut fits), vec![""]);
    }
}
