//! The next best section of a document that is cited once.
//!
//! A search keeps one section per document in its first places, so that five
//! places name five documents. The passage asked for is often another section
//! of the right document: name the runner-up beside the one cited.
use super::*;

#[derive(Clone, serde::Serialize)]
pub(super) struct Section {
    pub start_line: u32,
    pub end_line: u32,
    pub title: String,
}

impl Section {
    pub fn new(item: &Item) -> Self {
        Self {
            start_line: item.start,
            end_line: item.end,
            title: item.title.chars().take(180).collect(),
        }
    }
}

/// The runner-up for the cited fact, from the index when it answered, else
/// from the sections the scan parsed. Never one that overlaps the citation.
pub(super) fn of(c: &Catalog, cited: usize, q: &str, words: &[&str]) -> Option<Section> {
    let item = &c.facts[cited].item;
    let apart = |start: u32, end: u32| end < item.start || start > item.end;
    if c.scan.indexed {
        let found = c.seconds.get(&item.path)?;
        return apart(found.start_line, found.end_line).then(|| found.clone());
    }
    c.facts
        .iter()
        .filter(|f| f.origin == "native" && f.item.path == item.path)
        .filter(|f| apart(f.item.start, f.item.end))
        .map(|f| (lexical::score(&f.item, q, words, &c.scan), &f.item))
        .filter(|(score, _)| *score > 0)
        .max_by_key(|(score, found)| (*score, std::cmp::Reverse(found.start)))
        .map(|(_, found)| Section::new(found))
}
