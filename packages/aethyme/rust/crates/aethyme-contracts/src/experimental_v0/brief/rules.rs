//! The content rules a brief must meet.

use super::*;

impl Brief {
    /// Every rule this brief breaks, in field order; empty when valid.
    pub fn validate(&self) -> Vec<BriefError> {
        let mut errors = Vec::new();
        check_prose("intent", &self.intent, &mut errors);
        check_entries("decisions", self.decisions.len(), &mut errors);
        for (index, decision) in self.decisions.iter().enumerate() {
            let path = format!("decisions[{index}].scope_ref");
            if !is_scope_ref(&decision.scope_ref) {
                errors.push(BriefError::at(&path, BriefErrorKind::InvalidScopeRef));
            }
            check_prose(
                &format!("decisions[{index}].choice"),
                &decision.choice,
                &mut errors,
            );
            check_prose(
                &format!("decisions[{index}].reason"),
                &decision.reason,
                &mut errors,
            );
        }
        for (name, list) in self.lists() {
            check_entries(name, list.len(), &mut errors);
            for (index, text) in list.iter().enumerate() {
                check_prose(&format!("{name}[{index}]"), text, &mut errors);
            }
        }
        let bytes: usize = self.prose().map(str::len).sum();
        if bytes > MAX_PROSE_BYTES {
            errors.push(BriefError::at("", BriefErrorKind::OverByteBudget { bytes }));
        }
        let tokens = self.token_count();
        if tokens > MAX_BRIEF_TOKENS {
            errors.push(BriefError::at(
                "",
                BriefErrorKind::OverTokenBudget { tokens },
            ));
        }
        errors
    }
}

fn check_entries(path: &str, count: usize, errors: &mut Vec<BriefError>) {
    if count > MAX_LIST_ENTRIES {
        errors.push(BriefError::at(
            path,
            BriefErrorKind::TooManyEntries { count },
        ));
    }
}

fn check_prose(path: &str, text: &str, errors: &mut Vec<BriefError>) {
    if text
        .chars()
        .all(|ch| matches!(ch, ' ' | '\t' | '\n' | '\r'))
    {
        errors.push(BriefError::at(path, BriefErrorKind::Empty));
    } else if let Some(ch) = text.chars().find(|&ch| is_forbidden(ch)) {
        errors.push(BriefError::at(
            path,
            BriefErrorKind::ForbiddenCharacter { ch },
        ));
    }
}

/// Control characters other than line feed, and bidi controls, which can make
/// text display differently from its bytes.
fn is_forbidden(ch: char) -> bool {
    matches!(ch,
        '\0'..='\u{9}' | '\u{B}'..='\u{1F}' | '\u{7F}'..='\u{9F}'
        | '\u{61C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}
