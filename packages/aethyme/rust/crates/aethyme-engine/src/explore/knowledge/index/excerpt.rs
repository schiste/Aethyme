/// A contiguous excerpt from the strongest matching paragraph, kept inside
/// the cited section. Never splice sentences or synthesize missing terms.
pub(super) fn extract<'a>(text: &'a str, q: &str, words: &[&str]) -> &'a str {
    if text.len() <= 240 {
        return text;
    }
    let mut best = 0;
    let mut start = 0;
    let mut offset = 0;
    for paragraph in text.split("\n\n") {
        let lower = paragraph.to_lowercase();
        let mut first = None;
        let mut score = 0;
        for term in words {
            if let Some(i) = lower.find(term) {
                first = Some(first.map_or(i, |n: usize| n.min(i)));
                score += term.len().min(12);
            }
        }
        if let Some(i) = lower.find(q) {
            score += 128;
            first = Some(i)
        }
        if score > best {
            best = score;
            let pos = if paragraph.is_ascii() {
                first.unwrap_or(0)
            } else {
                0
            };
            start = offset + if pos > 160 { pos.saturating_sub(60) } else { 0 };
        }
        offset += paragraph.len() + 2;
    }
    &text[start..]
}

#[test]
fn keep_literal_evidence_within_the_original_section() {
    let text = format!(
        "# heading\n\n{}\n\nRestart with the saved cursor.\n\nConclusion.",
        "summary ".repeat(100)
    );
    let excerpt = extract(&text, "restart cursor", &["restart", "cursor"]);
    assert!(excerpt.starts_with("Restart with"));
    assert!(text.contains(excerpt));
    assert_eq!(extract("é", "e", &["e"]), "é");
}
