//! Parsing and rendering an identity.

use super::*;

impl Identity {
    pub fn new(name: impl Into<String>, email: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            email: email.into(),
        }
    }

    pub fn broker() -> Self {
        Self::new(BROKER_NAME, BROKER_EMAIL)
    }

    /// Parse `Name <email>`. Returns `None` for anything that would not
    /// round-trip as a Git identity — a bare name, a bare address, or an
    /// empty half — rather than emitting a malformed trailer.
    pub fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim();
        let open = raw.find('<')?;
        let close = raw.rfind('>')?;
        if close < open {
            return None;
        }
        let name = raw[..open].trim();
        let email = raw[open + 1..close].trim();
        if name.is_empty() || email.is_empty() {
            return None;
        }
        Some(Self::new(name, email))
    }

    /// `Name <email>`, the form Git renders and parses.
    pub fn render(&self) -> String {
        format!("{} <{}>", self.name, self.email)
    }
}
