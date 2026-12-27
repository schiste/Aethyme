//! Parsing strings and their escapes.

use super::*;

impl Parser<'_> {
    pub(super) fn string(&mut self) -> Result<String, CanonicalJsonError> {
        let start = self.pos;
        self.pos += 1;
        let mut out = String::new();
        loop {
            if out.len() > MAX_STRING_BYTES {
                return Err(CanonicalJsonError::StringTooLong { offset: start });
            }
            let Some(byte) = self.peek() else {
                return Err(self.syntax("'\"'"));
            };
            match byte {
                b'"' => {
                    if out.len() > MAX_STRING_BYTES {
                        return Err(CanonicalJsonError::StringTooLong { offset: start });
                    }
                    self.pos += 1;
                    return Ok(out);
                }
                b'\\' => {
                    let escape_at = self.pos;
                    self.pos += 1;
                    let ch = match self.peek() {
                        Some(b'"') => '"',
                        Some(b'\\') => '\\',
                        Some(b'/') => '/',
                        Some(b'b') => '\u{8}',
                        Some(b'f') => '\u{c}',
                        Some(b'n') => '\n',
                        Some(b'r') => '\r',
                        Some(b't') => '\t',
                        Some(b'u') => {
                            self.pos += 1;
                            let ch = self.unicode_escape(escape_at)?;
                            self.push_char(&mut out, ch, escape_at)?;
                            continue;
                        }
                        _ => return Err(self.syntax("an escape character")),
                    };
                    self.pos += 1;
                    out.push(ch);
                }
                0x00..=0x1F => return Err(self.syntax("an escaped control character")),
                _ => {
                    // The document is valid UTF-8, so the next char is whole.
                    let ch = self.text[self.pos..].chars().next().expect("non-empty");
                    let at = self.pos;
                    self.pos += ch.len_utf8();
                    self.push_char(&mut out, ch, at)?;
                }
            }
        }
    }

    fn push_char(&self, out: &mut String, ch: char, at: usize) -> Result<(), CanonicalJsonError> {
        let code = ch as u32;
        if (0xFDD0..=0xFDEF).contains(&code) || code & 0xFFFE == 0xFFFE {
            return Err(CanonicalJsonError::Noncharacter { offset: at });
        }
        out.push(ch);
        Ok(())
    }

    /// Decode the hex after `\u`, combining a surrogate pair when present.
    fn unicode_escape(&mut self, escape_at: usize) -> Result<char, CanonicalJsonError> {
        let lone = CanonicalJsonError::LoneSurrogate { offset: escape_at };
        let first = self.hex4()?;
        let code = match first {
            0xD800..=0xDBFF => {
                if !self.bytes[self.pos..].starts_with(b"\\u") {
                    return Err(lone);
                }
                self.pos += 2;
                let second = self.hex4()?;
                if !(0xDC00..=0xDFFF).contains(&second) {
                    return Err(lone);
                }
                0x10000 + ((first - 0xD800) << 10) + (second - 0xDC00)
            }
            0xDC00..=0xDFFF => return Err(lone),
            scalar => scalar,
        };
        Ok(char::from_u32(code).expect("surrogates handled above"))
    }

    fn hex4(&mut self) -> Result<u32, CanonicalJsonError> {
        let digits = self
            .bytes
            .get(self.pos..self.pos + 4)
            .filter(|d| d.iter().all(u8::is_ascii_hexdigit))
            .ok_or_else(|| self.syntax("four hex digits"))?;
        self.pos += 4;
        let digits = std::str::from_utf8(digits).expect("ASCII hex");
        Ok(u32::from_str_radix(digits, 16).expect("validated hex"))
    }
}
