use super::*;
use crate::insights::Window;

#[test]
fn metric_window_sql_series_share_bounds_and_keep_missing_duration_unknown() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join(".aethyme")).unwrap();
    let store = BrokerStore::open_in_repo(root.path()).unwrap();
    let mut report = Report {
        window: Window {
            from_ms: 100,
            until_ms: 200,
        },
        series: Default::default(),
    };
    for ts in [200, 99, 199, 100, 201, 101] {
        store.conn.execute("INSERT INTO events(schema_version, ts, kind, payload_json) VALUES(1,?1,'gate.cached',?2)",
            rusqlite::params![ts, if ts == 101 { "{}" } else { r#"{"saved_ms":10}"# }]).unwrap();
        store.conn.execute("INSERT INTO gate_results(gate_name,tree_hash,status,duration_ms,created_at) VALUES('lint','abc','pass',?1,?2)",
            rusqlite::params![(ts != 101).then_some(10),ts]).unwrap();
        store.conn.execute("INSERT INTO broker_events(ts_utc,trace_id,stage,outcome,duration_ms) VALUES(?1,'t','gate_run','ok',12)",
            [crate::audit::format_utc_ms(ts)]).unwrap();
    }
    assert_eq!(
        store
            .metric_events("gate.cached", &mut report)
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        store.metric_gates(&mut report).unwrap(),
        vec![("lint".to_string(), 2, 20)]
    );
    assert_eq!(store.metric_audit(&mut report).unwrap().len(), 3);
    for kind in ["gate.cached", "gates", "optimization"] {
        let s = &report.series[kind];
        assert_eq!(
            (s.scanned, s.excluded, s.first_ms, s.last_ms),
            (6, 3, Some(100), Some(199))
        );
        assert_eq!(s.invalid, usize::from(kind != "optimization"));
    }
}
