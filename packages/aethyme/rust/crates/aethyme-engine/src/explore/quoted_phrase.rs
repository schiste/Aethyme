//! Text a request quotes verbatim: an error message, a button label, a log
//! line or a value such as `'fr-FR'`. Split into words, such a phrase loses
//! the one thing that makes it findable, the words standing together, and a
//! part too short to be a term (`fr`) disappears entirely. Matched whole, it
//! points at the file that holds that exact text.

/// Shorter quotes (`'fr'`) match inside too many unrelated words.
const MIN_PHRASE_CHARS: usize = 4;
/// Longer "quotes" are almost always a stray quote mark pairing with a
/// distant one, not a copied string.
const MAX_PHRASE_CHARS: usize = 60;
const MAX_PHRASES: usize = 4;

/// Quoted phrases of `request`, ASCII-lowercased with whitespace runs
/// collapsed. A quote opens at the start or after a non-alphanumeric
/// character, and closes at the next quote of the same kind that follows a
/// non-space and precedes the end or a non-alphanumeric character. So the
/// apostrophes in `don't` and `company's` neither open nor close one, and a
/// quoted message may end in punctuation (`'Could not open file.'`). An
/// opener without a closer is skipped. A single quoted word is already a
/// request term and is not kept.
pub(super) fn phrases(request: &str) -> Vec<String> {
    let chars = request.char_indices().collect::<Vec<_>>();
    let alnum_at = |index: usize| chars.get(index).is_some_and(|(_, ch)| ch.is_alphanumeric());
    let mut out = Vec::new();
    let mut index = 0;
    while index < chars.len() && out.len() < MAX_PHRASES {
        let (start, ch) = chars[index];
        let opens = index == 0 || !alnum_at(index - 1);
        let Some(closers) = closers_of(ch).filter(|_| opens) else {
            index += 1;
            continue;
        };
        let Some(close) = (index + 2..chars.len()).find(|&at| {
            closers.contains(&chars[at].1) && !alnum_at(at + 1) && !chars[at - 1].1.is_whitespace()
        }) else {
            index += 1;
            continue;
        };
        let inner = &request[start + ch.len_utf8()..chars[close].0];
        let phrase = inner
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_ascii_lowercase();
        let length = phrase.chars().count();
        let several_parts = phrase.chars().any(|ch| !ch.is_alphanumeric());
        if (MIN_PHRASE_CHARS..=MAX_PHRASE_CHARS).contains(&length)
            && several_parts
            && !out.contains(&phrase)
        {
            out.push(phrase);
        }
        index = close + 1;
    }
    out
}

/// The quote marks that may close a quote opened by `ch`, if `ch` opens one.
fn closers_of(ch: char) -> Option<&'static [char]> {
    match ch {
        '\'' | '\u{2018}' => Some(&['\'', '\u{2019}']),
        '"' | '\u{201c}' => Some(&['"', '\u{201d}']),
        '`' => Some(&['`']),
        _ => None,
    }
}

/// Occurrences of `phrase` in `lowered` (ASCII-lowercased text) that are
/// not part of a longer word on either side.
pub(super) fn occurrences(lowered: &str, phrase: &str) -> u32 {
    let bytes = lowered.as_bytes();
    let word_byte = |at: Option<usize>| {
        at.and_then(|at| bytes.get(at))
            .is_some_and(u8::is_ascii_alphanumeric)
    };
    lowered
        .match_indices(phrase)
        .filter(|(at, _)| !word_byte(at.checked_sub(1)) && !word_byte(Some(at + phrase.len())))
        .count() as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoted_text_is_kept_whole_and_matched_at_word_boundaries() {
        assert_eq!(
            phrases("A 'don't show this again' option and the company's 'Sign  in' button"),
            ["don't show this again", "sign in"]
        );
        // Too short, a single word, or unclosed: not phrases.
        assert_eq!(
            phrases("becomes 'fr' for one run and \u{2018}fr-FR\u{2019} for another"),
            ["fr-fr"]
        );
        assert!(phrases("the 'sepia' filter").is_empty());
        assert!(phrases("an 'unclosed quote here").is_empty());
        assert!(phrases("no quotes at all").is_empty());
        // A message may end in punctuation, quote kinds pair, and an
        // unclosed opener does not hide the quotes after it.
        assert_eq!(
            phrases("Where is 'Could not open file.' or 'retry later' shown?"),
            ["could not open file.", "retry later"]
        );
        assert_eq!(phrases("the 'a \"b c\" d' case"), ["a \"b c\" d"]);
        assert_eq!(phrases("an 'unclosed and \"two words\""), ["two words"]);
        // A request that is only a quote still has something to search.
        let only_quote = super::super::query_terms::QueryTerms::parse("Where is 'fr-FR' handled?");
        assert!(!only_quote.is_empty());

        let text = "label: \"did you mean\"; // did you meant\n x = 'fr-fr'; 'xfr-fr'";
        assert_eq!(occurrences(text, "did you mean"), 1);
        assert_eq!(occurrences(text, "fr-fr"), 1);
    }
}
