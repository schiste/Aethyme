//! Parsing an environments file into a located result.

use super::Loaded;
use super::validate::Diagnostic;
use sha2::{Digest, Sha256};
use std::path::PathBuf;

pub fn parse_loaded<T: serde::de::DeserializeOwned>(
    path: PathBuf,
    label: &str,
    text: &str,
) -> Loaded<T> {
    let digest = format!("{:x}", Sha256::digest(text.as_bytes()));
    let value = toml::from_str::<T>(text).map_err(|error| {
        let (line, column) = error
            .span()
            .map(|span| line_column(text, span.start))
            .unzip();
        Box::new(Diagnostic {
            code: "parse_error",
            file: label.to_string(),
            line,
            column,
            profile: None,
            component: None,
            field: None,
            message: error.message().to_string(),
            fix: "fix the syntax or remove the unknown key".into(),
        })
    });
    Loaded {
        path,
        digest,
        value,
    }
}

/// 1-based line and column of a byte offset.
fn line_column(text: &str, offset: usize) -> (usize, usize) {
    let before = &text[..offset.min(text.len())];
    let line = before.matches('\n').count() + 1;
    let column = before
        .rfind('\n')
        .map_or(before.chars().count(), |newline| {
            before[newline + 1..].chars().count()
        })
        + 1;
    (line, column)
}
