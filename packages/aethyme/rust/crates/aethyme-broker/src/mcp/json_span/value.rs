use super::*;

impl Parser<'_> {
    pub(super) fn value(&mut self, depth: usize) -> Result<Node, String> {
        if depth > MAX_DEPTH {
            return self.error("nesting too deep");
        }
        let start = self.position;
        let kind = match self.peek() {
            Some(b'{') => self.object(depth)?,
            Some(b'[') => self.array(depth)?,
            Some(b'"') => Kind::String(self.string()?),
            Some(b't') => self.literal("true")?,
            Some(b'f') => self.literal("false")?,
            Some(b'n') => self.literal("null")?,
            Some(b'-' | b'0'..=b'9') => self.number()?,
            _ => return self.error("expected a value"),
        };
        Ok(Node {
            start,
            end: self.position,
            kind,
        })
    }

    pub(super) fn literal(&mut self, word: &str) -> Result<Kind, String> {
        if self.text[self.position..].starts_with(word) {
            self.position += word.len();
            Ok(Kind::Scalar)
        } else {
            self.error("invalid literal")
        }
    }

    pub(super) fn digits(&mut self) -> usize {
        let start = self.position;
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.position += 1;
        }
        self.position - start
    }

    pub(super) fn number(&mut self) -> Result<Kind, String> {
        if self.peek() == Some(b'-') {
            self.position += 1;
        }
        match self.peek() {
            Some(b'0') => self.position += 1,
            Some(b'1'..=b'9') => {
                self.digits();
            }
            _ => return self.error("invalid number"),
        }
        if self.peek() == Some(b'.') {
            self.position += 1;
            if self.digits() == 0 {
                return self.error("invalid number");
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.position += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.position += 1;
            }
            if self.digits() == 0 {
                return self.error("invalid number");
            }
        }
        Ok(Kind::Scalar)
    }
}
