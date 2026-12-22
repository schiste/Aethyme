//! Offline experiment. Defer stale or redundant evidence only within a trust class.
use super::*;

fn duplicates(a: &Fact, b: &Fact) -> bool {
    let (a, b) = (&a.item, &b.item);
    a.path == b.path
        && a.start > 0
        && b.start > 0
        && a.start <= b.end
        && b.start <= a.end
        && !a.text.trim().is_empty()
        && a.text.split_whitespace().eq(b.text.split_whitespace())
}

pub(super) fn backfill(c: &Catalog, ranked: &mut [(usize, usize, &str)]) {
    let mut seen = Vec::new();
    let mut deferred = BTreeSet::new();
    // Bound comparison work to a small prefix. Disjoint spans on the same
    // path can jointly support a claim. Never discard such a span by path.
    for &(i, score, _) in ranked.iter().take(32) {
        let f = &c.facts[i];
        if score < 80 && seen.iter().any(|&j| duplicates(f, &c.facts[j])) {
            deferred.insert(i);
        }
        seen.push(i);
    }
    ranked.sort_by_key(|&(i, score, _)| {
        let f = &c.facts[i];
        (
            f.item.historical,
            !f.authoritative,
            score < 80 && f.item.fields.contains_key("gap"),
            deferred.contains(&i),
        )
    });
}

#[test]
fn preserve_complementary_sections_and_exact_hits() {
    let mut c = Catalog::default();
    for start in [1, 1, 6] {
        let mut item = aethyme_producers::native::discover("guide.md", "# Section\nTokens")
            .into_iter()
            .next()
            .unwrap();
        item.start = start;
        item.end = start + 2;
        c.facts.push(Fact {
            item,
            state: "unknown",
            revision: "a".into(),
            language: "en".into(),
            origin: "declared",
            aliases: BTreeSet::new(),
            authoritative: false,
        });
    }
    let mut rows = [(0, 40, "text"), (1, 35, "text"), (2, 30, "text")];
    backfill(&c, &mut rows);
    assert_eq!(rows.map(|r| r.0), [0, 2, 1]);
    let mut exact = [(0, 100, "text"), (1, 80, "text"), (2, 30, "text")];
    backfill(&c, &mut exact);
    assert_eq!(exact.map(|r| r.0), [0, 1, 2]);
}
