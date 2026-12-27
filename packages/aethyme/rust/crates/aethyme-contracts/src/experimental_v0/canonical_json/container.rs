//! Parsing objects and arrays.

use super::*;

impl Parser<'_> {
    pub(super) fn object(&mut self, depth: usize) -> Result<Value, CanonicalJsonError> {
        self.enter(depth)?;
        self.pos += 1;
        let mut members = Vec::new();
        self.skip_whitespace();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(Value::Object(Object::default()));
        }
        loop {
            if self.peek() != Some(b'"') {
                return Err(self.syntax("a string key"));
            }
            let key = self.string()?;
            self.skip_whitespace();
            self.expect(b':', "':'")?;
            self.skip_whitespace();
            let value = self.value(depth)?;
            members.push((key, value));
            if members.len() > MAX_CONTAINER_ENTRIES {
                return Err(CanonicalJsonError::TooManyEntries { offset: self.pos });
            }
            self.skip_whitespace();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                    self.skip_whitespace();
                }
                Some(b'}') => {
                    self.pos += 1;
                    return Object::new(members).map(Value::Object);
                }
                _ => return Err(self.syntax("',' or '}'")),
            }
        }
    }

    pub(super) fn array(&mut self, depth: usize) -> Result<Value, CanonicalJsonError> {
        self.enter(depth)?;
        self.pos += 1;
        let mut items = Vec::new();
        self.skip_whitespace();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(Value::Array(items));
        }
        loop {
            items.push(self.value(depth)?);
            if items.len() > MAX_CONTAINER_ENTRIES {
                return Err(CanonicalJsonError::TooManyEntries { offset: self.pos });
            }
            self.skip_whitespace();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                    self.skip_whitespace();
                }
                Some(b']') => {
                    self.pos += 1;
                    return Ok(Value::Array(items));
                }
                _ => return Err(self.syntax("',' or ']'")),
            }
        }
    }
}
