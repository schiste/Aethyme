//! Recording and reading waivers.

use super::*;

/// One line, bounded, with the truncation visible.
pub(super) fn flatten(text: &str) -> String {
    let single: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if single.chars().count() <= REFUSAL_TEXT_LIMIT {
        return single;
    }
    let kept: String = single.chars().take(REFUSAL_TEXT_LIMIT).collect();
    format!("{kept}…")
}

impl ReviewWaiver {
    /// Build a waiver, bounding both fields the way a refusal bounds its text.
    pub fn new(who: Option<&str>, reason: &str) -> Self {
        let who = who.map(str::trim).filter(|who| !who.is_empty());
        Self {
            who: who.map_or_else(|| WAIVER_UNKNOWN_WHO.to_string(), flatten),
            reason: flatten(reason),
        }
    }

    /// The ledger `detail` for this waiver.
    pub fn detail(&self) -> String {
        format!("{WAIVER_PREFIX}{}: {}", self.who, self.reason)
    }

    /// Recover a waiver from a `detail` written by [`Self::detail`].
    ///
    /// `None` for anything else. The column also carries refusals, rule names
    /// and debounce windows, and reading one of those as a waiver would invent
    /// a human decision that nobody made -- the precise failure this type is
    /// here to prevent, inverted.
    pub fn parse(detail: &str) -> Option<Self> {
        let rest = detail.strip_prefix(WAIVER_PREFIX)?;
        let (who, reason) = rest.split_once(": ")?;
        if who.trim().is_empty() || reason.trim().is_empty() {
            return None;
        }
        Some(Self {
            who: who.to_string(),
            reason: reason.to_string(),
        })
    }
}
