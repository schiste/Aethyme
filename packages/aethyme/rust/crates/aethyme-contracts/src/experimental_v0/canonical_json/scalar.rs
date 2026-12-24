//! Value dispatch, literals, integers and the depth limit.

use super::*;

impl Parser<'_> {
    fn literal(&mut self, word: &[u8]) -> bool {
        if self.bytes[self.pos..].starts_with(word) {
            self.pos += word.len();
            true
        } else {
            false
        }
    }

    /// `depth` is the nesting depth of the container this value sits in.
    pub(super) fn value(&mut self, depth: usize) -> Result<Value, CanonicalJsonError> {
        match self.peek() {
            Some(b'{') => self.object(depth + 1),
            Some(b'[') => self.array(depth + 1),
            Some(b'"') => self.string().map(Value::String),
            Some(b'-' | b'0'..=b'9') => self.integer(),
            Some(b't') if self.literal(b"true") => Ok(Value::Bool(true)),
            Some(b'f') if self.literal(b"false") => Ok(Value::Bool(false)),
            Some(b'n') if self.bytes[self.pos..].starts_with(b"null") => {
                Err(CanonicalJsonError::NullValue { offset: self.pos })
            }
            _ => Err(self.syntax("a value")),
        }
    }

    pub(super) fn enter(&self, depth: usize) -> Result<(), CanonicalJsonError> {
        if depth > MAX_DEPTH {
            Err(CanonicalJsonError::TooDeep { offset: self.pos })
        } else {
            Ok(())
        }
    }

    fn integer(&mut self) -> Result<Value, CanonicalJsonError> {
        let start = self.pos;
        let negative = self.peek() == Some(b'-');
        if negative {
            self.pos += 1;
        }
        let digits_start = self.pos;
        match self.peek() {
            Some(b'0') => self.pos += 1,
            Some(b'1'..=b'9') => {
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            _ => return Err(self.syntax("a digit")),
        }
        if matches!(self.peek(), Some(b'.' | b'e' | b'E')) {
            return Err(CanonicalJsonError::NonIntegerNumber { offset: start });
        }
        // Too many digits for an i64 fails to parse, which is also out of range.
        let magnitude: i64 = match self.text[digits_start..self.pos].parse() {
            Ok(n) if n <= MAX_SAFE_INTEGER => n,
            _ => return Err(CanonicalJsonError::IntegerOutOfRange { offset: start }),
        };
        if negative && magnitude == 0 {
            return Err(CanonicalJsonError::NegativeZero { offset: start });
        }
        Ok(Value::Integer(if negative {
            -magnitude
        } else {
            magnitude
        }))
    }
}
