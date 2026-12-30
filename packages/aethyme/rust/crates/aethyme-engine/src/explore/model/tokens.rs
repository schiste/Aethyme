//! Splitting text into the model's tokens (WordPiece, lowercase).

use std::collections::HashMap;
use std::sync::OnceLock;

static VOCABULARY: &str = include_str!("vocabulary.txt");
/// Longer words are unknown to the model.
const MAX_WORD_BYTES: usize = 100;
/// The longest token of the vocabulary, in bytes.
pub(super) const MAX_TOKEN_BYTES: usize = 75;
/// Tokens that continue a word are written with this prefix.
const CONTINUES: &str = "##";

/// Tokens that start a word, and those that continue one.
type Tokens = [HashMap<&'static str, u32>; 2];

fn vocabulary() -> &'static Tokens {
    static TOKENS: OnceLock<Tokens> = OnceLock::new();
    TOKENS.get_or_init(|| {
        let mut tokens = Tokens::default();
        for (row, token) in (0..).zip(VOCABULARY.lines()) {
            match token.strip_prefix(CONTINUES) {
                Some(rest) if !rest.is_empty() => tokens[1].insert(rest, row),
                _ => tokens[0].insert(token, row),
            };
        }
        tokens
    })
}

/// Call `found` with each token of `text`. Whitespace separates words and a
/// punctuation mark is a word of its own.
pub(super) fn for_each_token(text: &str, mut found: impl FnMut(u32)) {
    let lower = text.to_lowercase();
    let tokens = vocabulary();
    for chunk in lower.split_whitespace() {
        let mut rest = chunk;
        while let Some(first) = rest.chars().next() {
            let end = if first.is_alphanumeric() {
                rest.find(|ch: char| !ch.is_alphanumeric())
                    .unwrap_or(rest.len())
            } else {
                first.len_utf8()
            };
            word_tokens(tokens, &rest[..end], &mut found);
            rest = &rest[end..];
        }
    }
}

/// The longest known token at each position. A word with an unknown part has
/// no token at all, as the model was trained.
fn word_tokens(tokens: &Tokens, word: &str, found: &mut impl FnMut(u32)) {
    if word.len() > MAX_WORD_BYTES {
        return;
    }
    let mut ids = [0; MAX_WORD_BYTES];
    let mut count = 0;
    let mut start = 0;
    while start < word.len() {
        let known = &tokens[usize::from(start > 0)];
        let longest = word.len().min(start + MAX_TOKEN_BYTES);
        let token = (start + 1..=longest).rev().find_map(|end| {
            let id = known.get(word.get(start..end)?)?;
            Some((*id, end))
        });
        let Some((id, end)) = token else { return };
        ids[count] = id;
        count += 1;
        start = end;
    }
    ids[..count].iter().for_each(|&id| found(id));
}
