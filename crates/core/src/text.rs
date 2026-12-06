//! Deciding whether a file can be opened in the text editor.

/// Largest file the editor opens.
pub const MAX_EDIT_BYTES: u64 = 5_000_000;

const BOM: &[u8] = b"\xEF\xBB\xBF";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextContent {
    pub text: String,
    /// The file started with a UTF-8 byte order mark (written back on save).
    pub bom: bool,
}

/// Why a file is not opened as text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotText {
    Binary,
    NotUtf8,
}

impl NotText {
    pub fn message(self) -> &'static str {
        match self {
            NotText::Binary => "This looks like a binary file, not text",
            NotText::NotUtf8 => "This file is not UTF-8 text",
        }
    }
}

/// UTF-8 text (optionally with a BOM) without NUL bytes.
pub fn decode(bytes: &[u8]) -> Result<TextContent, NotText> {
    let (bom, body) = match bytes.strip_prefix(BOM) {
        Some(rest) => (true, rest),
        None => (false, bytes),
    };
    if body.contains(&0) {
        return Err(NotText::Binary);
    }
    let text = std::str::from_utf8(body).map_err(|_| NotText::NotUtf8)?;
    Ok(TextContent {
        text: text.to_owned(),
        bom,
    })
}

/// Bytes to write back.
pub fn encode(text: &str, bom: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() + 3);
    if bom {
        out.extend_from_slice(BOM);
    }
    out.extend_from_slice(text.as_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_and_bom_round_trip() {
        let t = decode(b"a\r\nb\n").unwrap();
        assert_eq!(t.text, "a\r\nb\n");
        assert!(!t.bom);
        assert_eq!(encode(&t.text, t.bom), b"a\r\nb\n");
        let t = decode("\u{feff}é".as_bytes()).unwrap();
        assert!(t.bom);
        assert_eq!(t.text, "é");
        assert_eq!(encode(&t.text, true), "\u{feff}é".as_bytes());
    }

    #[test]
    fn refuses_binary_and_latin1() {
        assert_eq!(decode(b"ELF\0\x01"), Err(NotText::Binary));
        assert_eq!(decode(b"caf\xe9"), Err(NotText::NotUtf8));
        assert_eq!(decode(b"").unwrap().text, "");
    }
}
