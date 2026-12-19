use super::*;
use serde_json::json;
use std::io::Write;

const WINDOW: Window = Window {
    from_ms: 100,
    until_ms: 200,
};

#[test]
fn metric_window_releases_and_commands_share_each_boundary() {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    for ts in [99, 100, 101, 199, 200, 201] {
        let version = match ts {
            100 => Some("v1"),
            101 => None,
            _ => Some("v2"),
        };
        writeln!(
            file,
            "{}",
            json!({"ts":ts,"command":"status","duration_ms":ts,"exit":0,"aethyme_version":version})
        )
        .unwrap();
    }
    writeln!(file, "not JSON").unwrap();
    writeln!(file, "{}", json!({"ts":128,"command":"status"})).unwrap();
    let mut stats = Series::default();
    let mut seen = Vec::new();
    let releases = history::read(file.path(), WINDOW, &mut stats, |row| {
        seen.push(row["ts"].as_i64().unwrap())
    });
    assert_eq!(seen, [100, 101, 199]);
    assert_eq!(
        (
            stats.scanned,
            stats.included,
            stats.excluded,
            stats.invalid,
            stats.unattributed
        ),
        (8, 3, 3, 2, 1)
    );
    assert_eq!(stats.state(), "partial");
    assert_eq!(
        releases[1]["aethyme_version"],
        crate::scoreboard::UNVERSIONED
    );
    assert_eq!(
        releases
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["calls"].as_u64().unwrap())
            .sum::<u64>(),
        3
    );
    let output = Report {
        window: WINDOW,
        series: BTreeMap::from([("commands", stats)]),
    }
    .json();
    assert_eq!(output["series"]["commands"]["valid_fraction"], 0.75);
    assert_eq!(output["series"]["commands"]["last_ms"], 199);
}

#[test]
fn metric_window_distinguishes_empty_missing_invalid_outside_and_truncated() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rows");
    let state = || {
        let mut stats = Series::default();
        history::read(&path, WINDOW, &mut stats, |_| {});
        stats.state()
    };
    assert_eq!(state(), "missing");
    for (bytes, expected) in [
        (Vec::new(), "empty"),
        (vec![0xff], "invalid"),
        (br#"{"ts":0}"#.to_vec(), "outside_window"),
        (vec![b'\n'; ROW_LIMIT + 2], "truncated"),
        (vec![b'x'; 8 * 1024 * 1024 + 1], "truncated"),
    ] {
        std::fs::write(&path, bytes).unwrap();
        assert_eq!(state(), expected);
    }
}
