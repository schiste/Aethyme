//! Trimming the command metrics log.

use super::*;

#[test]
fn bounded_file_hash_stops_after_a_partial_gate_log_read() {
    let started = Instant::now();
    let deadline = started + Duration::from_secs(1);
    let content = vec![b'x'; GC_FILE_READ_CHUNK_BYTES * 3];
    let mut reader = std::io::Cursor::new(content.clone());
    let mut clock_calls = 0;
    let result = sha256_reader_until_with_clock(&mut reader, Some(deadline), || {
        clock_calls += 1;
        if clock_calls == 1 { started } else { deadline }
    })
    .unwrap();

    assert!(
        result.is_none(),
        "a partial digest is not a file fingerprint"
    );
    assert_eq!(
        reader.position(),
        GC_FILE_READ_CHUNK_BYTES as u64,
        "the reader stops before consuming a second chunk"
    );

    let mut retry = std::io::Cursor::new(content.clone());
    let result = sha256_reader_until_with_clock(
        &mut retry,
        Some(Instant::now() + Duration::from_secs(5)),
        Instant::now,
    )
    .unwrap()
    .expect("a fresh positive pass completes after the partial pass");
    assert_eq!(result.0, sha256(&content));
    assert_eq!(result.1, content.len() as u64);
}

#[test]
fn bounded_metrics_read_stops_before_returning_partial_contents() {
    let started = Instant::now();
    let deadline = started + Duration::from_secs(1);
    let content = vec![b'x'; GC_FILE_READ_CHUNK_BYTES * 3];
    let mut reader = std::io::Cursor::new(content.clone());
    let mut clock_calls = 0;
    let result = read_all_until_with_clock(&mut reader, Some(deadline), || {
        clock_calls += 1;
        if clock_calls == 1 { started } else { deadline }
    })
    .unwrap();

    assert!(
        result.is_none(),
        "partial metrics cannot produce a rewrite plan"
    );
    assert_eq!(reader.position(), GC_FILE_READ_CHUNK_BYTES as u64);

    let mut retry = std::io::Cursor::new(content.clone());
    let complete = read_all_until_with_clock(
        &mut retry,
        Some(Instant::now() + Duration::from_secs(5)),
        Instant::now,
    )
    .unwrap()
    .expect("a fresh positive pass completes after the partial pass");
    assert_eq!(complete, content);
}

#[test]
fn leading_metric_row_timestamp_reads_only_the_brokers_row_shape() {
    assert_eq!(
        leading_metric_row_timestamp(b"{\"ts\":42,\"a\":1}\n"),
        Some(42)
    );
    assert_eq!(leading_metric_row_timestamp(b"{\"ts\":42}\n"), Some(42));
    assert_eq!(
        leading_metric_row_timestamp(b"{\"ts\":-7,\"a\":1}"),
        Some(-7)
    );
    assert_eq!(leading_metric_row_timestamp(b"{\"ts\":0}"), Some(0));
    for other in [
        &b"{\"ts\": 42}"[..],
        b"{ \"ts\":42}",
        b"{\"a\":1,\"ts\":42}",
        b"{\"ts\":4.2}",
        b"{\"ts\":4e2}",
        b"{\"ts\":042}",
        b"{\"ts\":42",
        b"{\"ts\":\"42\"}",
        b"{\"ts\":-}",
        b"{\"ts\":99999999999999999999}",
        // `Value` reads `-0` as a float, which `as_i64` does not read.
        b"{\"ts\":-0}",
        b"{\"ts\":-0,\"a\":1}",
        b"not-json",
    ] {
        assert_eq!(leading_metric_row_timestamp(other), None, "{other:?}");
    }
}

/// Lines the validating walk must judge exactly as a `Value` parse does.
fn metric_row_corpus() -> Vec<Vec<u8>> {
    let mut corpus: Vec<Vec<u8>> = [
        // Well-formed broker rows.
        &b"{\"ts\":1,\"command\":\"gc\",\"n\":{\"x\":[1,2]}}\n"[..],
        b"{\"ts\":5000,\"command\":\"gc\"}\n",
        b"{\"ts\":1}",
        // Invalid UTF-8 in a value, a key, and a nested string.
        b"{\"ts\":1,\"a\":\"\xff\"}\n",
        b"{\"ts\":1,\"\xff\":1}\n",
        b"{\"ts\":1,\"a\":[{\"b\":\"\xc3\x28\"}]}\n",
        b"{\"ts\":5000,\"a\":\"\xed\xa0\x80\"}\n",
        // Valid non-ASCII text.
        "{\"ts\":1,\"a\":\"\u{e9}\u{1f600}\"}\n".as_bytes(),
        // Surrogate escapes: lone leading, lone trailing, unpaired, in a
        // key, and a valid pair.
        b"{\"ts\":1,\"a\":\"\\ud800\"}\n",
        b"{\"ts\":1,\"a\":\"\\udc00\"}\n",
        b"{\"ts\":1,\"a\":\"\\ud800\\u0041\"}\n",
        b"{\"ts\":1,\"a\":\"\\ud800x\"}\n",
        b"{\"ts\":1,\"\\ud800\":1}\n",
        b"{\"ts\":1,\"a\":[\"\\udfff\"]}\n",
        b"{\"ts\":1,\"a\":\"\\ud83d\\ude00\"}\n",
        // Other escapes.
        b"{\"ts\":1,\"a\":\"\\n\\t\\\"\\\\\\/\\b\\f\\r\"}\n",
        b"{\"ts\":1,\"a\":\"\\x\"}\n",
        b"{\"ts\":1,\"a\":\"\\u12\"}\n",
        b"{\"ts\":1,\"a\":\"\x01\"}\n",
        // Out-of-range and underflowing numbers.
        b"{\"ts\":1,\"a\":1e400}\n",
        b"{\"ts\":1,\"a\":-1e400}\n",
        b"{\"ts\":1,\"a\":[1e309]}\n",
        b"{\"ts\":1e400}\n",
        b"{\"ts\":1,\"a\":1e-400}\n",
        b"{\"ts\":1,\"a\":1.7976931348623157e308}\n",
        b"{\"ts\":1,\"a\":01}\n",
        b"{\"ts\":1,\"a\":1.}\n",
        b"{\"ts\":1,\"a\":-}\n",
        // Duplicate `ts`: `Value` keeps the last.
        b"{\"ts\":1,\"ts\":5000}\n",
        b"{\"ts\":5000,\"ts\":1}\n",
        b"{\"ts\":1,\"ts\":\"x\"}\n",
        b"{\"ts\":1,\"ts\":1.5}\n",
        b"{\"ts\":1,\"a\":2,\"ts\":3,\"b\":4}\n",
        // Negative zero and other floats.
        b"{\"ts\":-0}\n",
        b"{\"ts\":-0,\"a\":1}\n",
        b"{\"ts\":-0.0}\n",
        b"{\"ts\":0}\n",
        b"{\"ts\":1.0}\n",
        b"{\"ts\":1e2}\n",
        b"{\"ts\":-1}\n",
        // The edges of `i64` and `u64`.
        b"{\"ts\":-9223372036854775808}\n",
        b"{\"ts\":-9223372036854775809}\n",
        b"{\"ts\":9223372036854775807}\n",
        b"{\"ts\":9223372036854775808}\n",
        b"{\"ts\":18446744073709551615}\n",
        b"{\"ts\":18446744073709551616}\n",
        // `ts` keys that are not top-level.
        b"{\"a\":{\"ts\":1}}\n",
        b"{\"a\":[{\"ts\":1}],\"ts\":7}\n",
        b"{\"ts\":{\"ts\":1}}\n",
        b"{\"ts\":[1]}\n",
        b"[{\"ts\":1}]\n",
        b"{\"ts\":1,\"a\":{\"ts\":5000}}\n",
        // Keys spelled with escapes decode to `ts`.
        b"{\"t\\u0073\":1}\n",
        b"{\"\\u0074s\":1,\"a\":2}\n",
        b"{\"ts\":5000,\"t\\u0073\":1}\n",
        b"{\"t\\u0073\":5000,\"ts\":1}\n",
        b"{\"ts \":1}\n",
        b"{\"TS\":1}\n",
        // Whitespace, CRLF and trailing characters.
        b"{\"ts\":1}\r\n",
        b" {\"ts\":1} \n",
        b"{\r\n\"ts\"\t:\n1}\n",
        b"{\"ts\":1}\n\n",
        b"{\"ts\":1}x\n",
        b"{\"ts\":1}{\"ts\":2}\n",
        b"{\"ts\":1}\x0b\n",
        // Other malformed or timestamp-free lines.
        b"{\"ts\":1,}\n",
        b"{\"ts\":1,\"a\":[1,]}\n",
        b"{\"ts\":1,\"a\":[1\n",
        b"{\"ts\":1\n",
        b"{\"ts\":true}\n",
        b"{\"ts\":null}\n",
        b"{\"ts\":\"1\"}\n",
        b"{\"a\":tru}\n",
        b"{}\n",
        b"null\n",
        b"1\n",
        b"\"ts\"\n",
        b"\n",
        b"",
        b"not-json\n",
    ]
    .iter()
    .map(|line| line.to_vec())
    .collect();
    // Around `serde_json`'s nesting limit, in a value and in `ts` itself.
    for depth in [1_usize, 126, 127, 128, 129, 200] {
        let nested = format!("{}{}", "[".repeat(depth), "]".repeat(depth));
        corpus.push(format!("{{\"ts\":1,\"a\":{nested}}}\n").into_bytes());
        corpus.push(format!("{{\"ts\":{nested}}}\n").into_bytes());
        let objects = format!("{}1{}", "{\"ts\":".repeat(depth), "}".repeat(depth));
        corpus.push(format!("{objects}\n").into_bytes());
    }
    corpus
}

#[test]
fn validated_metric_row_timestamp_equals_the_full_parse_on_every_input() {
    for line in metric_row_corpus() {
        assert_eq!(
            validated_metric_row_timestamp(&line),
            metric_row_timestamp(&line),
            "{}",
            String::from_utf8_lossy(&line)
        );
    }
    // Spot checks of what the full parse reads, so the corpus cannot
    // agree on a wrong answer unnoticed.
    for (line, expected) in [
        (&b"{\"ts\":1,\"ts\":5000}"[..], Some(5000)),
        (b"{\"ts\":5000,\"ts\":1}", Some(1)),
        (b"{\"t\\u0073\":1}", Some(1)),
        (b"{\"ts\":-0}", None),
        (b"{\"ts\":-9223372036854775808}", Some(i64::MIN)),
        (b"{\"ts\":9223372036854775808}", None),
        (b"{\"ts\":1,\"a\":\"\\ud800\"}", None),
        (b"{\"ts\":1,\"a\":\"\xff\"}", None),
        (b"{\"ts\":1,\"a\":1e400}", None),
        (b"{\"a\":{\"ts\":1}}", None),
        (b"{\"ts\":1}\r\n", Some(1)),
    ] {
        assert_eq!(metric_row_timestamp(line), expected, "{line:?}");
    }
}

#[test]
fn metric_row_verdict_never_removes_a_line_the_full_parse_keeps() {
    for line in metric_row_corpus() {
        let full = metric_row_timestamp(&line);
        for cutoff in [i64::MIN, -1, 0, 1, 2, 7, 1_000, 5_000, 5_001, i64::MAX] {
            let (removed, timestamp) = metric_row_verdict(&line, cutoff);
            let shown = String::from_utf8_lossy(&line);
            if removed {
                assert!(
                    full.is_some_and(|full| full < cutoff),
                    "removed a line the full parse keeps at {cutoff}: {shown}"
                );
            }
            match leading_metric_row_timestamp(&line) {
                // Kept early, reporting its leading `ts`.
                Some(leading) if leading >= cutoff => {
                    assert_eq!((removed, timestamp), (false, Some(leading)), "{shown}");
                }
                // Otherwise the verdict is the full parse's.
                _ => assert_eq!(
                    (removed, timestamp),
                    (full.is_some_and(|full| full < cutoff), full),
                    "at {cutoff}: {shown}"
                ),
            }
        }
    }
}

#[test]
fn metric_row_verdict_keeps_damaged_rows_and_reports_kept_early_ones_by_their_leading_ts() {
    // Expired and well-formed: removed.
    assert_eq!(
        metric_row_verdict(b"{\"ts\":1,\"a\":[1]}\n", 2),
        (true, Some(1))
    );
    // Expired by its leading ts but damaged later: kept, as malformed.
    assert_eq!(
        metric_row_verdict(b"{\"ts\":1,\"a\":[1\n", 2),
        (false, None)
    );
    assert_eq!(
        metric_row_verdict(b"{\"ts\":1,\"a\":\"\\ud800\"}\n", 2),
        (false, None)
    );
    // Expired by its leading ts, but a later duplicate is recent: kept.
    assert_eq!(
        metric_row_verdict(b"{\"ts\":1,\"ts\":5000}\n", 2),
        (false, Some(5000))
    );
    // Inside retention by its leading ts: kept without being read
    // further, so damage after it is not reported as malformed, and the
    // leading ts (not the full parse's `None` or later duplicate) is the
    // one reported. Neither changes what is kept.
    assert_eq!(
        metric_row_verdict(b"{\"ts\":3,\"a\":[1\n", 2),
        (false, Some(3))
    );
    assert_eq!(
        metric_row_verdict(b"{\"ts\":3,\"ts\":1}\n", 2),
        (false, Some(3))
    );
    // Other shapes take the validating walk.
    assert_eq!(
        metric_row_verdict(b"{\"a\":1,\"ts\":1}\n", 2),
        (true, Some(1))
    );
    assert_eq!(metric_row_verdict(b"{ \"ts\": 3 }\n", 2), (false, Some(3)));
    assert_eq!(metric_row_verdict(b"{\"ts\":1.5}\n", 2), (false, None));
    assert_eq!(metric_row_verdict(b"{\"ts\":-0}\n", 2), (false, None));
    assert_eq!(metric_row_verdict(b"{}\n", 2), (false, None));
    assert_eq!(metric_row_verdict(b"not-json\n", 2), (false, None));
}

#[test]
fn metric_row_verdict_matches_the_full_parse_on_well_formed_rows() {
    let cutoff = 1_000;
    for ts in [i64::MIN, -5_i64, 0, 999, 1_000, 1_001, i64::MAX] {
        let row = format!("{{\"ts\":{ts},\"command\":\"gc\",\"n\":{{\"x\":[1,2]}}}}\n");
        let full = metric_row_timestamp(row.as_bytes());
        let expected = (full.is_some_and(|value| value < cutoff), full);
        assert_eq!(
            metric_row_verdict(row.as_bytes(), cutoff),
            expected,
            "{row}"
        );
    }
}

#[test]
fn full_metrics_rewrite_preserves_per_malformed_line_blockers_and_output() {
    let tmp = tempfile::tempdir().unwrap();
    let directory = tmp.path().join(".aethyme/logs");
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("command-metrics.jsonl");
    let before = b"{\"ts\":1}\nnot-json\n{\"ts\":3}\n{}\n";
    let after = b"not-json\n{\"ts\":3}\n{}\n";
    std::fs::write(&path, before).unwrap();
    let mut blockers = Vec::new();

    let MetricsRewrite::Complete(Some(candidate)) =
        metrics_rewrite(tmp.path(), 2, &mut blockers, None).unwrap()
    else {
        panic!("old metrics should yield a complete rewrite candidate");
    };

    let expected_after_sha256 = sha256(after);
    assert_eq!(candidate.before_sha256, sha256(before));
    assert_eq!(
        candidate.after_sha256.as_deref(),
        Some(expected_after_sha256.as_str())
    );
    assert_eq!(retained_metric_bytes(before, 2), after);
    assert_eq!(
        blockers
            .iter()
            .filter(|blocker| blocker.kind == "command_metric_line")
            .count(),
        2,
        "full GC retains its historical per-line blocker count"
    );
}

#[test]
fn gc_age_anchor_stabilizes_near_cutoff_metrics_and_is_in_the_plan_digest() {
    let days = 30;
    let day_start = 40 * MILLIS_PER_DAY;
    let evaluated_first = day_start + MILLIS_PER_DAY / 4;
    let evaluated_later = day_start + 3 * MILLIS_PER_DAY / 4;
    let age_anchor_ms = utc_day_floor_ms(evaluated_first);
    assert_eq!(utc_day_floor_ms(evaluated_later), age_anchor_ms);
    assert_ne!(cutoff(evaluated_first, days), cutoff(evaluated_later, days));

    let stable_cutoff = cutoff(age_anchor_ms, days);
    let within_day = stable_cutoff + MILLIS_PER_DAY / 2;
    let boundary_line = format!("{{\"ts\":{stable_cutoff},\"command\":\"boundary\"}}\n");
    let within_day_line = format!("{{\"ts\":{within_day},\"command\":\"within-day\"}}\n");
    let old_line = format!("{{\"ts\":{},\"command\":\"old\"}}\n", stable_cutoff - 1);
    let before = format!("{old_line}{within_day_line}{boundary_line}").into_bytes();

    let legacy_first = retained_metric_bytes(&before, cutoff(evaluated_first, days));
    let legacy_later = retained_metric_bytes(&before, cutoff(evaluated_later, days));
    assert_ne!(
        legacy_first, legacy_later,
        "the exact-time cutoff moves within the day"
    );

    let retained_first = retained_metric_bytes(&before, stable_cutoff);
    let retained_later =
        retained_metric_bytes(&before, cutoff(utc_day_floor_ms(evaluated_later), days));
    assert_eq!(retained_first, retained_later);
    assert_eq!(
        retained_first,
        format!("{within_day_line}{boundary_line}").as_bytes()
    );

    let next_day_anchor = age_anchor_ms + MILLIS_PER_DAY;
    let retained_next_day = retained_metric_bytes(&before, cutoff(next_day_anchor, days));
    assert!(
        retained_next_day.is_empty(),
        "the boundary row ages out only after the UTC-day cutoff advances"
    );

    let metric_candidate = |after: &[u8]| GcFileCandidate {
        path: ".aethyme/logs/command-metrics.jsonl".into(),
        action: GcFileAction::Rewrite,
        before_sha256: sha256(&before),
        after_sha256: Some(sha256(after)),
        bytes_before: before.len() as u64,
        bytes_after: after.len() as u64,
        source_row_ids: Vec::new(),
    };
    let make_plan = |evaluated_at: i64, anchor: i64, after: &[u8]| -> GcPlan {
        serde_json::from_value(serde_json::json!({
            "schema_version": GC_PLAN_SCHEMA_VERSION,
            "digest": "",
            "evaluated_at": evaluated_at,
            "age_anchor_ms": anchor,
            "policy": RetentionPolicy::default(),
            "rows": [],
            "files": [metric_candidate(after)],
            "worktrees": [],
            "artifacts": [],
            "orphans": [],
            "blockers": [],
            "estimated_reclaimable_bytes": 0,
            "estimated_retained_bytes": 0,
            "estimated_blocked_bytes": 0
        }))
        .unwrap()
    };
    let mut first_plan = make_plan(evaluated_first, age_anchor_ms, &retained_first);
    first_plan.finish_digest().unwrap();
    let mut later_plan = make_plan(evaluated_later, age_anchor_ms, &retained_later);
    later_plan.finish_digest().unwrap();
    assert_eq!(first_plan.digest, later_plan.digest);

    let mut changed_anchor = first_plan.clone();
    changed_anchor.age_anchor_ms = Some(next_day_anchor);
    changed_anchor.finish_digest().unwrap();
    assert_ne!(first_plan.digest, changed_anchor.digest);

    let mut next_day_plan = make_plan(evaluated_later, next_day_anchor, &retained_next_day);
    next_day_plan.finish_digest().unwrap();
    assert_ne!(first_plan.digest, next_day_plan.digest);
}
