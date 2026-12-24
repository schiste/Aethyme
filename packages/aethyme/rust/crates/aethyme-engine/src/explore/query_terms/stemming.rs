//! Token boundaries.

/// Split one identifier-ish word into lowercase parts on `_`, digits-to-
/// letters, and camelCase boundaries (`HTTPServer` -> `http`, `server`).
pub(in crate::explore) fn split_identifier(word: &str) -> Vec<String> {
    let mut parts = Vec::new();
    for chunk in word.split(['_', '-']).filter(|chunk| !chunk.is_empty()) {
        let chars = chunk.chars().collect::<Vec<_>>();
        let mut current = String::new();
        for (index, &ch) in chars.iter().enumerate() {
            let boundary = index > 0 && {
                let prev = chars[index - 1];
                let next_lower = chars.get(index + 1).is_some_and(|c| c.is_lowercase());
                (ch.is_uppercase() && (prev.is_lowercase() || prev.is_ascii_digit()))
                    || (ch.is_uppercase() && prev.is_uppercase() && next_lower)
            };
            if boundary && !current.is_empty() {
                parts.push(std::mem::take(&mut current).to_lowercase());
            }
            current.push(ch);
        }
        if !current.is_empty() {
            parts.push(current.to_lowercase());
        }
    }
    parts
}

/// A light, conservative English stemmer (Porter-style suffix stripping),
/// applied alike to request terms and to the identifier sub-tokens they are
/// matched against, so `retries`, `retried` and `retrying` all meet `retry`,
/// and `validation`, `validates` and `validated` meet `validate`.
///
/// Steps: plurals (`-ies`, `-sses`, `-es` after a sibilant, `-s`), then one
/// of `-ied`, `-ation`, `-ing`, `-ed`, `-able`, `-er` (undoubling a final
/// double consonant: `running` -> `run`), then a final `-e`. No stem is
/// shorter than three characters; a step that would go shorter is skipped.
pub(in crate::explore) fn stem(word: &str) -> String {
    const MIN: usize = 3;
    let mut word = word.to_string();
    // Plurals.
    if let Some(base) = word
        .strip_suffix("ies")
        .filter(|base| base.len() + 1 >= MIN)
    {
        word = format!("{base}y");
    } else if let Some(base) = word.strip_suffix("sses") {
        word = format!("{base}ss");
    } else if let Some(base) = word.strip_suffix("es").filter(|base| {
        base.len() >= MIN
            && ["s", "x", "z", "ch", "sh"]
                .iter()
                .any(|end| base.ends_with(end))
    }) {
        word = base.to_string();
    } else if let Some(base) = word
        .strip_suffix('s')
        .filter(|base| base.len() >= MIN && !["s", "u", "i"].iter().any(|end| base.ends_with(end)))
    {
        word = base.to_string();
    }
    // One derivational or inflectional suffix.
    if let Some(base) = word
        .strip_suffix("ied")
        .filter(|base| base.len() + 1 >= MIN)
    {
        word = format!("{base}y");
    } else if let Some(base) = word.strip_suffix("ation").filter(|base| base.len() >= MIN) {
        word = format!("{base}ate");
    } else if let Some(base) = ["ing", "ed", "able"]
        .iter()
        .find_map(|suffix| word.strip_suffix(suffix))
        .filter(|base| base.len() >= MIN && base.bytes().any(is_vowel))
    {
        word = undouble(base);
    } else if let Some(base) = word.strip_suffix("er").filter(|base| base.len() > MIN) {
        word = undouble(base);
    }
    if let Some(base) = word.strip_suffix('e').filter(|base| base.len() >= MIN) {
        word = base.to_string();
    }
    word
}

fn is_vowel(byte: u8) -> bool {
    matches!(byte, b'a' | b'e' | b'i' | b'o' | b'u' | b'y')
}

/// `runn` -> `run`, but `pass`, `fall` and `buzz` keep their double letter.
fn undouble(base: &str) -> String {
    let bytes = base.as_bytes();
    let n = bytes.len();
    if n >= 4
        && bytes[n - 1] == bytes[n - 2]
        && !is_vowel(bytes[n - 1])
        && !matches!(bytes[n - 1], b'l' | b's' | b'z')
    {
        return base[..n - 1].to_string();
    }
    base.to_string()
}
