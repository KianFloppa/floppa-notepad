//! Reading and writing text files in the encodings Windows Notepad supports:
//! UTF-8, UTF-8 with BOM, UTF-16 LE/BE (with BOM) and ANSI (Windows-1252),
//! plus CRLF / LF / CR line endings. Inside the editor every line break is "\n".

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Encoding {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    Ansi,
}

impl Encoding {
    pub const ALL: [Encoding; 5] = [Encoding::Utf8, Encoding::Utf8Bom, Encoding::Utf16Le, Encoding::Utf16Be, Encoding::Ansi];
    pub fn label(self) -> &'static str {
        match self {
            Encoding::Utf8 => "UTF-8",
            Encoding::Utf8Bom => "UTF-8 with BOM",
            Encoding::Utf16Le => "UTF-16 LE",
            Encoding::Utf16Be => "UTF-16 BE",
            Encoding::Ansi => "ANSI",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LineEnding {
    Crlf,
    Lf,
    Cr,
}

impl LineEnding {
    pub const ALL: [LineEnding; 3] = [LineEnding::Crlf, LineEnding::Lf, LineEnding::Cr];
    pub fn native() -> Self {
        if cfg!(windows) { LineEnding::Crlf } else { LineEnding::Lf }
    }
    pub fn label(self) -> &'static str {
        match self {
            LineEnding::Crlf => "Windows (CRLF)",
            LineEnding::Lf => "Unix (LF)",
            LineEnding::Cr => "Macintosh (CR)",
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            LineEnding::Crlf => "\r\n",
            LineEnding::Lf => "\n",
            LineEnding::Cr => "\r",
        }
    }
}

pub struct Decoded {
    pub text: String,
    pub encoding: Encoding,
    pub eol: LineEnding,
    pub had_errors: bool,
}

pub fn decode(bytes: &[u8]) -> Decoded {
    let (raw, encoding, had_errors) = if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        let (t, e) = utf8_lossy(rest);
        (t, Encoding::Utf8Bom, e)
    } else if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        let (t, e) = encoding_rs::UTF_16LE.decode_without_bom_handling(rest);
        (t.into_owned(), Encoding::Utf16Le, e)
    } else if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        let (t, e) = encoding_rs::UTF_16BE.decode_without_bom_handling(rest);
        (t.into_owned(), Encoding::Utf16Be, e)
    } else if let Some(enc) = sniff_utf16_without_bom(bytes) {
        let codec = if enc == Encoding::Utf16Le { encoding_rs::UTF_16LE } else { encoding_rs::UTF_16BE };
        let (t, e) = codec.decode_without_bom_handling(bytes);
        (t.into_owned(), enc, e)
    } else {
        match std::str::from_utf8(bytes) {
            Ok(s) => (s.to_string(), Encoding::Utf8, false),
            Err(_) => {
                // not valid UTF-8: old Windows "ANSI" files (Windows-1252 can decode every byte)
                let (t, e) = encoding_rs::WINDOWS_1252.decode_without_bom_handling(bytes);
                (t.into_owned(), Encoding::Ansi, e)
            }
        }
    };
    let (text, eol) = normalize_line_endings(&raw);
    Decoded { text, encoding, eol, had_errors }
}

fn utf8_lossy(b: &[u8]) -> (String, bool) {
    match std::str::from_utf8(b) {
        Ok(s) => (s.to_string(), false),
        Err(_) => (String::from_utf8_lossy(b).into_owned(), true),
    }
}

/// UTF-16 text without a BOM: lots of zero bytes in every other position.
fn sniff_utf16_without_bom(b: &[u8]) -> Option<Encoding> {
    if b.len() < 4 || b.len() % 2 != 0 {
        return None;
    }
    let n = b.len().min(4096) / 2;
    let (mut even0, mut odd0) = (0, 0);
    for i in 0..n {
        if b[2 * i] == 0 {
            even0 += 1;
        }
        if b[2 * i + 1] == 0 {
            odd0 += 1;
        }
    }
    if odd0 * 10 > n * 6 && even0 * 10 < n {
        Some(Encoding::Utf16Le)
    } else if even0 * 10 > n * 6 && odd0 * 10 < n {
        Some(Encoding::Utf16Be)
    } else {
        None
    }
}

/// Turns every CRLF / CR / LF into "\n" and reports which one the file mostly used.
pub fn normalize_line_endings(s: &str) -> (String, LineEnding) {
    let (mut crlf, mut lf, mut cr) = (0usize, 0usize, 0usize);
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                    crlf += 1;
                } else {
                    cr += 1;
                }
                out.push('\n');
            }
            '\n' => {
                lf += 1;
                out.push('\n');
            }
            _ => out.push(c),
        }
    }
    let eol = if crlf == 0 && lf == 0 && cr == 0 {
        LineEnding::native()
    } else if crlf >= lf && crlf >= cr {
        LineEnding::Crlf
    } else if lf >= cr {
        LineEnding::Lf
    } else {
        LineEnding::Cr
    };
    (out, eol)
}

pub fn encode(text: &str, enc: Encoding, eol: LineEnding) -> Vec<u8> {
    let text = if eol == LineEnding::Lf { std::borrow::Cow::Borrowed(text) } else { std::borrow::Cow::Owned(text.replace('\n', eol.as_str())) };
    match enc {
        Encoding::Utf8 => text.as_bytes().to_vec(),
        Encoding::Utf8Bom => {
            let mut v = vec![0xEF, 0xBB, 0xBF];
            v.extend_from_slice(text.as_bytes());
            v
        }
        Encoding::Utf16Le => {
            let mut v = vec![0xFF, 0xFE];
            for u in text.encode_utf16() {
                v.extend_from_slice(&u.to_le_bytes());
            }
            v
        }
        Encoding::Utf16Be => {
            let mut v = vec![0xFE, 0xFF];
            for u in text.encode_utf16() {
                v.extend_from_slice(&u.to_be_bytes());
            }
            v
        }
        Encoding::Ansi => {
            let (b, _, _) = encoding_rs::WINDOWS_1252.encode(&text);
            b.into_owned()
        }
    }
}

/// True if saving `text` as ANSI would lose characters (they'd turn into "?").
pub fn ansi_would_lose(text: &str) -> bool {
    let (_, _, unmappable) = encoding_rs::WINDOWS_1252.encode(text);
    unmappable
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_all() {
        let text = "Hallo Welt äöü €\nline two\n";
        for enc in Encoding::ALL {
            for eol in LineEnding::ALL {
                let bytes = encode(text, enc, eol);
                let d = decode(&bytes);
                assert_eq!(d.text, text, "{enc:?} {eol:?}");
                assert_eq!(d.encoding, enc, "{enc:?} {eol:?}");
                assert_eq!(d.eol, eol, "{enc:?} {eol:?}");
            }
        }
    }

    #[test]
    fn mixed_endings() {
        let (t, e) = normalize_line_endings("a\r\nb\r\nc\nd");
        assert_eq!(t, "a\nb\nc\nd");
        assert_eq!(e, LineEnding::Crlf);
    }

    #[test]
    fn ansi_detect() {
        let d = decode(&[0x47, 0x72, 0xFC, 0xDF, 0x65]); // "Grüße" in Windows-1252
        assert_eq!(d.encoding, Encoding::Ansi);
        assert_eq!(d.text, "Grüße");
    }
}
