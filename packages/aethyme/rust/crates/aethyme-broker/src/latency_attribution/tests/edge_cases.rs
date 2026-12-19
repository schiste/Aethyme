use std::collections::BTreeMap;

use super::super::{Bucket, attribute};

use super::support::interval;

const NANOS_PER_MILLISECOND: u64 = 1_000_000;

#[test]
fn censored_intervals_are_clamped_and_missing_work_stays_unknown() {
    let spans = [interval(
        10,
        110,
        Bucket::RepositoryTest,
        7,
        9,
        Some(3),
        "repository_test",
    )];
    let report = attribute(70 * NANOS_PER_MILLISECOND, &spans, 1, 1, 0, 0);
    assert_eq!(report.exclusive_wall_ms["repository_test"], 60);
    assert_eq!(report.exclusive_wall_ms["unknown"], 10);
    let test_interval = report
        .critical_path_intervals
        .iter()
        .find(|interval| interval.bucket == Some(Bucket::RepositoryTest))
        .unwrap();
    assert_eq!(test_interval.start_ns, 10 * NANOS_PER_MILLISECOND);
    assert_eq!(test_interval.end_ns, 70 * NANOS_PER_MILLISECOND);

    let no_spans = attribute(5 * NANOS_PER_MILLISECOND, &[], 0, 0, 0, 0);
    assert_eq!(no_spans.exclusive_wall_ms["unknown"], 5);
    assert_eq!(no_spans.unknown_fraction_ppm, Some(1_000_000));
}

#[test]
fn dropped_intervals_make_the_whole_partition_unknown() {
    let spans = [interval(0, 8, Bucket::Git, 1, 1, None, "subprocess_git")];
    let report = attribute(10 * NANOS_PER_MILLISECOND, &spans, 513, 0, 1, 0);
    assert_eq!(report.exclusive_wall_ms, BTreeMap::from([("unknown", 10)]));
    assert_eq!(report.dropped_spans, 1);
    assert_eq!(report.unknown_fraction_ppm, Some(1_000_000));
}
