use super::*;
#[path = "index/excerpt.rs"]
mod excerpt;

fn matches(f: &Fact, q: &str, terms: &[&str], op: &str, scan: &native_scan::Scan) -> usize {
    let item = &f.item;
    let direct = (!item.id.is_empty() && item.id.eq_ignore_ascii_case(q))
        || item.path.eq_ignore_ascii_case(q)
        || format!("{}#{}", item.path, item.anchor).eq_ignore_ascii_case(q);
    let alias = f.aliases.iter().any(|a| a.eq_ignore_ascii_case(q));
    if op == "read" && !direct && !alias {
        return 0;
    }
    if op == "search" && matches!(f.origin, "native" | "commit") {
        if direct {
            return 100;
        }
        if item.references.iter().any(|s| s.eq_ignore_ascii_case(q)) {
            return 50;
        }
        let score = lexical::score(item, q, terms, scan);
        // In the posting path, the facts already have section BM25 order.
        // Keep literal matches and identifiers above ordinary evidence.
        return if scan.indexed && (1..40).contains(&score) {
            1
        } else {
            score
        };
    }
    let text = format!("{} {} {} {}", item.title, item.path, item.id, item.text).to_lowercase();
    let hits = terms.iter().filter(|t| text.contains(**t)).count();
    let title = item.title.to_lowercase();
    let relevance = if title == q {
        24
    } else if title.contains(q) {
        16
    } else if terms.len() > 1 && text.contains(q) {
        12
    } else {
        terms
            .iter()
            .filter(|term| title.contains(**term))
            .count()
            .min(8)
    };
    let reference = item.references.iter().any(|s| s.eq_ignore_ascii_case(q));
    usize::from(direct) * 100
        + usize::from(alias) * 80
        + usize::from(reference) * 50
        + (hits + relevance).min(29)
}

pub(super) fn citation(f: &Fact) -> Value {
    let i = &f.item;
    json!({"id":i.id,"path":i.path,"title":i.title.chars().take(180).collect::<String>(),"anchor":i.anchor,"start_line":i.start,"end_line":i.end,"revision":f.revision,"language":f.language,"origin":f.origin,"status":f.state,"kind":i.kind})
}

pub(super) fn search(c: &Catalog, request: &str, op: &str, limit: usize) -> Value {
    let _span = span("knowledge_rank");
    let q = request.trim().to_lowercase();
    let terms: Vec<_> = q.split_whitespace().take(16).collect();
    let native_terms = lexical::terms(&q);
    let mut ranked = Vec::new();
    let mut seeds = BTreeSet::new();
    for (index, f) in c.facts.iter().enumerate() {
        let selected = if op == "search" && matches!(f.origin, "native" | "commit") {
            &native_terms
        } else {
            &terms
        };
        let score = matches(f, &q, selected, op, &c.scan);
        if score > 0 {
            ranked.push((index, score, "text"));
        }
        if score >= 80 || score > 0 && op == "reading-list" && seeds.len() < 16 {
            seeds.insert(f.item.path.as_str());
            if !f.item.id.is_empty() {
                seeds.insert(&f.item.id);
            }
        }
    }
    if matches!(op, "impact" | "why" | "neighborhood" | "reading-list") {
        let mut targets = BTreeSet::new();
        for f in &c.facts {
            if seeds.contains(f.item.id.as_str()) || seeds.contains(f.item.path.as_str()) {
                targets.extend(f.item.references.iter().map(String::as_str));
            }
        }
        for (index, f) in c.facts.iter().enumerate() {
            if targets.contains(f.item.id.as_str())
                || targets.contains(f.item.path.as_str())
                || f.item.references.iter().any(|s| seeds.contains(s.as_str()))
            {
                ranked.push((index, if op == "impact" { 110 } else { 60 }, "relation"));
            }
        }
    }
    ranked.sort_by_key(|&(index, n, _)| {
        let f = &c.facts[index];
        (
            f.item.historical,
            !f.authoritative,
            std::cmp::Reverse(n),
            index,
        )
    });
    if op == "search" {
        let mut paths = BTreeSet::new();
        // Keep the strongest section from each native file in the first
        // pass, leaving further sections as backfill in the same class.
        let mut backfill = BTreeSet::new();
        for &(i, _, _) in &ranked {
            let f = &c.facts[i];
            if f.origin == "native" && !paths.insert(&f.item.path) {
                backfill.insert(i);
            }
        }
        ranked.sort_by_key(|&(i, _, _)| {
            let f = &c.facts[i];
            (f.item.historical, !f.authoritative, backfill.contains(&i))
        });
    }
    let mut seen = BTreeSet::new();
    let mut used = 0;
    let mut results = Vec::new();
    let mut omitted = 0;
    let mut declared = 0;
    for (index, _, basis) in ranked {
        let f = &c.facts[index];
        let key = if f.item.id.is_empty() {
            format!("{}:{}", f.item.path, f.item.start)
        } else {
            f.item.id.clone()
        };
        if !seen.insert(key) {
            continue;
        }
        if results.len() >= limit {
            omitted += 1;
            continue;
        }
        let mut row = citation(f);
        if f.origin == "declared" {
            row["domain"] = json!(f.item.fields.get("domain"));
            row["audience"] = json!(f.item.fields.get("audience"));
            row["edition"] = json!(f.item.anchor);
            row["summary"] = json!(f.item.text.chars().take(180).collect::<String>());
            row["relations"] = json!(f.item.references.iter().take(12).collect::<Vec<_>>());
        }
        if let Some(kind) = f.item.fields.get("kind") {
            row["kind"] = json!(kind);
        }
        if let Some(alternative) = f.item.fields.get("rejected") {
            row["rejected_alternative"] = json!(alternative);
        }
        row["source_revision"] = json!(f.item.fields.get("source_revision"));
        if f.item.fields.contains_key("unlocated") {
            row["start_line"] = Value::Null;
            row["end_line"] = Value::Null;
        }
        if f.item.fields.contains_key("gap") {
            row["status"] = json!("disputed");
        }
        row["basis"] = json!(basis);
        row["excerpt"] = json!(
            (if c.scan.indexed && f.origin == "native" {
                excerpt::extract(&f.item.text, &q, &native_terms)
            } else {
                &f.item.text
            })
            .chars()
            .take(if op == "read" { 1200 } else { 240 })
            .collect::<String>()
        );
        let bytes = row.to_string().len();
        if used + bytes > 8192 {
            omitted += 1;
            continue;
        }
        used += bytes;
        declared += usize::from(f.authoritative);
        results.push(row);
    }
    let trust = super::super::TrustPolicy {
        safe_to_use_as_answer: false,
        safe_to_use_as_navigation: !results.is_empty(),
        evidence_level: "navigation".into(),
        authoritative_answer_count: 0,
        navigation_hint_count: results.len(),
        degraded: true,
        trust_policy: "knowledge_navigation_v1",
        reason:
            "Symbol freshness unverified. Check cited revisions and applicability before acting."
                .into(),
    };
    json!({"trust_policy":trust,"citations":results,"applicable_declarations":declared,"omitted":omitted,"citation_bytes":used,"context_token_upper_bound":used,"ci_narrowing":false})
}
