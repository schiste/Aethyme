use super::*;

// Score whole words, not substrings of unrelated identifiers or filenames.
// Normalize plural forms the same way as the query tokenizer.
fn hits(text: &str, terms: &[&str]) -> u16 {
    let mut mask = 0;
    for word in text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
    {
        let stem = lexical::stem(word);
        if let Some(i) = terms.iter().position(|t| *t == stem || *t == word) {
            mask |= 1 << i;
        }
    }
    mask
}

pub(super) fn score(item: &Item, q: &str, terms: &[&str]) -> usize {
    let title = item.title.to_lowercase();
    let heading = hits(&title, terms);
    let body = hits(&item.text.to_lowercase(), terms);
    let name = hits(&item.id.to_lowercase(), terms);
    let total = (heading | body | name).count_ones() as usize;
    if total == 0 || (total == 1 && terms.len() >= 4 && heading | name == 0) {
        return 0;
    }
    let exact = if title == q {
        24
    } else if title.contains(q) {
        12
    } else {
        0
    };
    (total * 2 + heading.count_ones() as usize * 2 + name.count_ones() as usize + exact).min(48)
}

#[test]
fn words_do_not_match_accidental_substrings() {
    assert_eq!(
        hits("database, feature, checks", &["base", "eat", "check"]),
        4
    );
    assert_eq!(hits("Broker broker", &["broker"]), 1);
}
