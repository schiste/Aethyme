use super::*;

impl Parser<'_> {
    pub(super) fn error<T>(&self, what: &str) -> Result<T, String> {
        Err(format!("{what} at byte {}", self.position))
    }

    pub(super) fn peek(&self) -> Option<u8> {
        self.bytes.get(self.position).copied()
    }

    pub(super) fn skip_whitespace(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.position += 1;
        }
    }

    pub(super) fn expect(&mut self, byte: u8) -> Result<(), String> {
        if self.peek() == Some(byte) {
            self.position += 1;
            Ok(())
        } else {
            self.error(&format!("expected '{}'", byte as char))
        }
    }
}
