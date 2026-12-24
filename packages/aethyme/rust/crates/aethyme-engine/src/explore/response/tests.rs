//! Merging evidence into answers, judging it, and the graph-free envelope.

use std::path::PathBuf;

use serde_json::{Value, json};

use super::*;

fn item(kind: &str, path: &str, confidence: f64, evidence: Value) -> AnswerItem {
    AnswerItem {
        kind: kind.into(),
        target: path.into(),
        path: Some(path.into()),
        status: "candidate".into(),
        confidence,
        reason: "r".into(),
        role: "candidate".into(),
        evidence,
    }
}

fn paths(items: &[AnswerItem]) -> Vec<&str> {
    items
        .iter()
        .map(|item| item.path.as_deref().unwrap_or("-"))
        .collect()
}

fn cap(max_answer_items: usize) -> ExploreParams {
    ExploreParams {
        max_answer_items,
        ..ExploreParams::default()
    }
}

#[test]
fn anchors_become_candidates_or_navigation_by_kind() {
    let (candidates, hints) = anchor_answer_items(&[
        json!({"kind": "file", "id": "a.rs"}),
        json!({"kind": "file", "id": "f:b", "file": "b.rs", "reason": "named"}),
        json!({"kind": "symbol", "id": "s", "file": "c.rs"}),
        json!({"kind": "folder", "id": "src"}),
        json!({"kind": "area", "id": "docs"}),
        json!({"kind": "config", "id": "k", "file": "k.toml"}),
        json!({"id": "kindless"}),
    ]);
    assert_eq!(paths(&candidates), ["a.rs", "b.rs", "c.rs"]);
    assert_eq!(candidates[0].reason, "anchor match");
    assert_eq!(candidates[1].reason, "named");
    assert_eq!(
        candidates.iter().map(|c| c.confidence).collect::<Vec<_>>(),
        [0.85, 0.85, 0.80]
    );
    assert_eq!(candidates[2].evidence["anchor_kind"], "symbol");

    let seen: Vec<(&str, &str, f64)> = hints
        .iter()
        .map(|h| (h.kind.as_str(), h.target.as_str(), h.confidence))
        .collect();
    assert_eq!(
        seen,
        [
            ("anchor_area", "src", 0.6),
            ("anchor_area", "docs", 0.6),
            ("anchor_config", "k", 0.55),
        ]
    );
    assert!(hints.iter().all(|h| h.status == "navigation_only"));
}

#[test]
fn symbol_hits_keep_reserved_slots_and_enrich_shared_files() {
    let multi = json!({"matched_queries": ["a", "b"], "combined_score": 9});
    let symbols = [
        item("symbol_search_file", "text1.rs", 0.88, multi.clone()),
        item("symbol_search_file", "sym.rs", 0.88, multi.clone()),
        item("symbol_search_file", "late.rs", 0.76, json!({})),
    ];
    let text = [
        item("source_text_file", "text1.rs", 0.7, json!({})),
        item("source_text_file", "text1.rs", 0.7, json!({})),
        item("source_text_file", "text2.rs", 0.7, json!({})),
        item("source_text_file", "text3.rs", 0.7, json!({})),
    ];
    let answers = merge_answer_items(&cap(3), &symbols, &text, &[], &[], &[]);
    // Two slots are held for the multi-query symbol files; the one that text
    // also found is merged rather than repeated.
    assert_eq!(paths(&answers), ["text1.rs", "sym.rs", "late.rs"]);
    assert_eq!(
        answers[0].evidence["also_symbol_search"],
        json!({"matched_queries": ["a", "b"], "combined_score": 9})
    );
}

#[test]
fn callers_corroborate_existing_answers_and_later_sources_fill_in_order() {
    let calls = [
        item(
            "call_site_file",
            "text.rs",
            0.86,
            json!({"symbols": ["x"], "hit_count": 3}),
        ),
        item("call_site_file", "text.rs", 0.86, json!({"symbols": ["y"]})),
        item("call_site_file", "caller.rs", 0.86, json!({})),
    ];
    let text = [item("source_text_file", "text.rs", 0.88, json!({}))];
    let anchors = [
        item("anchor", "text.rs", 0.85, json!({})),
        item("anchor", "anchor.rs", 0.85, json!({})),
        item("anchor", "over.rs", 0.85, json!({})),
    ];
    let scope = ["text.rs".to_string(), "scope.rs".to_string()];

    let all = merge_answer_items(&cap(9), &[], &text, &calls, &anchors, &scope);
    assert_eq!(
        paths(&all),
        ["text.rs", "caller.rs", "anchor.rs", "over.rs", "scope.rs"]
    );
    assert_eq!(all[0].evidence["also_callsite_for"], json!(["y"]));
    assert_eq!(all[0].evidence["callsite_hit_count"], Value::Null);
    assert_eq!(all[0].confidence, 0.9, "corroboration is capped");
    assert_eq!(all[4].kind, "in_scope_file");

    let capped = merge_answer_items(&cap(2), &[], &text, &calls, &anchors, &scope);
    assert_eq!(paths(&capped), ["text.rs", "caller.rs"]);
    let one = merge_answer_items(&cap(1), &[], &text, &calls, &anchors, &scope);
    assert_eq!(paths(&one), ["text.rs"]);
}

#[test]
fn hints_skip_what_is_already_shown() {
    let mut hints = anchor_answer_items(&[json!({"kind": "area", "id": "src"})]).1;
    let answers = [item("source_text_file", "answered.rs", 0.7, json!({}))];
    let filenames = [
        item("filesystem_file", "answered.rs", 0.5, json!({})),
        item("filesystem_file", "new.rs", 0.5, json!({})),
        item("filesystem_file", "new.rs", 0.5, json!({})),
    ];
    let areas = ["src".to_string(), "tests".to_string()];
    append_navigation_hints(&mut hints, &answers, &areas, &filenames);
    let shown: Vec<&str> = hints.iter().map(|h| h.target.as_str()).collect();
    assert_eq!(shown, ["src", "tests", "new.rs"]);
}

#[test]
fn the_trust_verdict_follows_which_sources_agree() {
    let queries = || {
        item(
            "symbol_search_file",
            "a.rs",
            0.88,
            json!({"matched_queries": [1, 2]}),
        )
    };
    let weak_symbol = || item("symbol_search_file", "a.rs", 0.76, json!({}));
    let strong_text = || {
        item(
            "source_text_file",
            "a.rs",
            0.9,
            json!({"matched_terms": [1, 2]}),
        )
    };
    let text = || item("source_text_file", "b.rs", 0.5, json!({}));
    let strong_call = || item("call_site_file", "c.rs", 0.86, json!({"symbols": [1, 2]}));
    let call = || item("call_site_file", "c.rs", 0.86, json!({}));
    let one = || vec![text()];

    // (symbol, text, call, evidence level, policy)
    type Row = (
        Vec<AnswerItem>,
        Vec<AnswerItem>,
        Vec<AnswerItem>,
        &'static str,
        &'static str,
    );
    let rows: Vec<Row> = vec![
        (
            vec![queries()],
            vec![strong_text()],
            vec![strong_call()],
            "graph+symbol+text+callsite",
            "answer_candidate",
        ),
        (
            vec![queries()],
            vec![strong_text()],
            vec![],
            "graph+symbol+text",
            "answer_candidate",
        ),
        (
            vec![],
            vec![],
            vec![strong_call()],
            "graph+symbol+callsite",
            "needs_verification",
        ),
        (
            vec![queries()],
            vec![text()],
            vec![],
            "graph+symbol+text-weak",
            "answer_candidate",
        ),
        (
            vec![queries()],
            vec![],
            vec![],
            "graph+symbol",
            "answer_candidate",
        ),
        (
            vec![],
            vec![],
            vec![call()],
            "graph+callsite-weak",
            "needs_verification",
        ),
        (
            vec![],
            vec![text()],
            vec![],
            "graph+text",
            "needs_verification",
        ),
        (
            vec![weak_symbol()],
            vec![],
            vec![],
            "graph+symbol-weak",
            "needs_verification",
        ),
        (vec![], vec![], vec![], "graph", "needs_verification"),
    ];
    for (symbols, texts, calls, level, policy) in rows {
        let trust = assess_trust(&one(), &[], &symbols, &texts, &calls);
        assert_eq!(trust.evidence_level, level);
        assert_eq!(trust.trust_policy, policy, "{level}");
        assert_eq!(
            trust.safe_to_use_as_answer,
            policy == "answer_candidate",
            "{level}"
        );
        assert!(trust.safe_to_use_as_navigation);
    }

    let nothing = assess_trust(&[], &[], &[], &[], &[]);
    assert_eq!(nothing.trust_policy, "failed");
    assert!(!nothing.safe_to_use_as_navigation);
    assert!(
        nothing.reason.starts_with("No anchors"),
        "{}",
        nothing.reason
    );
}

#[test]
fn verification_steps_point_at_the_evidence_that_exists() {
    let trust = |answers: &[AnswerItem]| assess_trust(answers, &[], &[], &[], &[]);
    let words = |steps: Vec<Value>| -> Vec<String> {
        steps
            .iter()
            .map(|step| step["step"].as_str().unwrap().to_string())
            .collect()
    };
    let text = item(
        "source_text_file",
        "t.rs",
        0.7,
        json!({"line_refs": [{"line": 12}]}),
    );
    let symbol = item(
        "symbol_search_file",
        "s.rs",
        0.76,
        json!({"matched_queries": ["load"]}),
    );
    let answers = [text.clone(), symbol];
    let steps = words(build_verification_steps(
        &answers,
        &[],
        &trust(&answers),
        &[text],
    ));
    assert_eq!(steps.len(), 3, "{steps:?}");
    assert!(steps[0].starts_with("Read t.rs:12 "), "{steps:?}");
    assert!(
        steps[1].contains("found in s.rs (matched load)"),
        "{steps:?}"
    );
    assert!(steps[2].contains("--detail standard"), "{steps:?}");

    let merged = [item(
        "source_text_file",
        "m.rs",
        0.7,
        json!({"also_symbol_search": {"matched_queries": []}}),
    )];
    let steps = words(build_verification_steps(&merged, &[], &trust(&merged), &[]));
    assert!(steps[0].contains("found in m.rs; "), "{steps:?}");

    let none = words(build_verification_steps(&[], &[], &trust(&[]), &[]));
    assert!(none[0].starts_with("Broaden the request"), "{none:?}");

    let sure = assess_trust(
        &answers,
        &[],
        &[item(
            "symbol_search_file",
            "s.rs",
            0.9,
            json!({"matched_queries": [1, 2]}),
        )],
        &[],
        &[],
    );
    let plain = [item("anchor", "p.rs", 0.9, json!({}))];
    let fallback = words(build_verification_steps(&plain, &[], &sure, &[]));
    assert!(
        fallback[0].starts_with("Open the top answer[]"),
        "{fallback:?}"
    );
}

#[test]
fn detail_and_depth_set_the_caps() {
    let base = ExploreParams::default();
    for (detail, factor) in [
        (Detail::Compact, 1),
        (Detail::Standard, 2),
        (Detail::Full, 4),
    ] {
        let mut params = base.clone();
        detail.apply_param_widening(&mut params);
        assert_eq!(params.max_answer_items, base.max_answer_items * factor);
        assert_eq!(params.max_text_line_refs, base.max_text_line_refs * factor);
        assert_eq!(params.max_callsite_symbols, base.max_callsite_symbols);
    }

    let at = |depth| {
        let mut params = ExploreParams {
            depth: Some(depth),
            ..ExploreParams::default()
        };
        params.apply_disclosure_level();
        params
    };
    assert_eq!(at(0).max_text_line_refs, 0);
    assert_eq!(at(0).max_filename_hints, 0);
    assert_eq!(at(0).max_callsite_results, 0);
    assert_eq!(
        at(1).max_filename_hints,
        2.min(base.max_filename_hints.max(2))
    );
    assert_eq!(at(1).max_callsite_symbols, 0);
    assert_eq!(at(2).max_text_line_refs, 4);
    assert_eq!(at(2).max_callsite_symbols, base.max_callsite_symbols);
    assert_eq!(at(3).max_text_line_refs, 10);
    assert_eq!(at(9).max_answer_items, at(3).max_answer_items);
}

#[test]
fn every_store_failure_has_a_status_and_a_reason() {
    use crate::store::redb::graph_store::GraphStoreError as E;
    let rows: Vec<(E, &str, &str)> = vec![
        (
            E::MissingGraphStore {
                path: PathBuf::from("x"),
            },
            "missing",
            "not been materialized",
        ),
        (
            E::SchemaMismatch {
                found: 1,
                expected: 2,
            },
            "incompatible",
            "schema 1 does not match required schema 2",
        ),
        (
            E::IncompatibleRedbFileFormat {
                path: PathBuf::from("x"),
                found: 3,
            },
            "incompatible",
            "file format 3 is incompatible",
        ),
        (
            E::IndexedAtDifferentCommit {
                indexed: "aaa".into(),
                head: "bbb".into(),
            },
            "stale",
            "from commit aaa but HEAD is now bbb",
        ),
        (
            E::Io(std::io::Error::other("boom")),
            "unavailable",
            "could not be read",
        ),
        (
            E::Db(redb::Error::Corrupted("boom".into())),
            "unavailable",
            "could not be opened",
        ),
        (
            E::Encode(Box::new(bincode::ErrorKind::SizeLimit)),
            "unavailable",
            "undecodable data",
        ),
    ];
    for (error, status, reason) in rows {
        let mapped = graph_store_explore_error(error).to_string();
        assert!(mapped.starts_with(&format!("graph {status}: ")), "{mapped}");
        assert!(mapped.contains(reason), "{reason:?} in {mapped}");
    }
    for (error, text) in [
        (
            ExploreError::InvalidResponse("m".into()),
            "invalid daemon response: m",
        ),
        (
            ExploreError::EngineAnalyzer("m".into()),
            "engine analyzer: m",
        ),
        (ExploreError::BadParams("m".into()), "bad params: m"),
    ] {
        assert_eq!(error.to_string(), text);
    }
}

#[test]
fn the_graph_free_envelope_keeps_only_what_the_profile_asks_for() {
    let repo = tempfile::tempdir().unwrap();
    std::fs::write(
        repo.path().join("billing.py"),
        "def reconcile_invoice(invoice):\n    return invoice.total\n",
    )
    .unwrap();
    let build = |detail, show| {
        let response = graph_unavailable_response(
            repo.path(),
            "reconcile invoice",
            "task_localization_query",
            "auto",
            "missing",
            "no store".into(),
        );
        serde_json::to_value(project_graph_free_output(response, detail, show)).unwrap()
    };

    let compact = build(Detail::Compact, false);
    assert_eq!(compact["status"], "degraded");
    assert_eq!(compact["safe_to_use_as_answer"], false);
    assert_eq!(compact["safe_to_use_as_navigation"], true);
    assert_eq!(compact["degraded_reasons"], json!(["graph_store_missing"]));
    assert_eq!(compact["navigation_hints"][0]["path"], "billing.py");
    let evidence = compact["navigation_hints"][0]["evidence"]
        .as_object()
        .unwrap();
    assert_eq!(evidence.keys().collect::<Vec<_>>(), ["line_refs"]);
    let observability = compact["observability"].as_object().unwrap();
    assert_eq!(observability.keys().collect::<Vec<_>>(), ["readiness"]);

    let shown = build(Detail::Compact, true);
    assert!(
        shown["navigation_hints"][0]["evidence"]["score"].is_number(),
        "{shown}"
    );
    assert_eq!(shown["observability"]["graph_store"]["reason"], "no store");
    assert!(
        shown["observability"]["source_fallback"]
            .get("scoring")
            .is_none()
    );
    let full = build(Detail::Full, false);
    assert!(
        full["observability"]["source_fallback"]
            .get("scoring")
            .is_some(),
        "{full}"
    );
}
