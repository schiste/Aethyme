use super::files::excluded;
mod report;

#[test]
fn source_excludes_tests_fixtures_generated_vendored_and_non_code() {
    for (path, reason) in [
        ("src/lease.rs", None),
        ("main.py", None),
        ("build/run.sh", None),
        ("src/latest.rs", None),
        ("src/contest.go", None),
        ("src/lease/tests.rs", Some("tests")),
        ("pkg/tests/e2e.rs", Some("tests")),
        ("web/app.test.ts", Some("tests")),
        ("svc/lease_test.go", Some("tests")),
        ("app/LeaseTests.swift", Some("tests")),
        ("py/test_lease.py", Some("tests")),
        ("fixtures/data.py", Some("fixtures")),
        ("api/lease.pb.go", Some("generated")),
        ("web/dist/app.js", Some("generated")),
        ("vendor/lib.c", Some("vendored")),
        ("README.md", Some("not_code")),
        ("Makefile", Some("not_code")),
        (".gitignore", Some("not_code")),
    ] {
        assert_eq!(excluded(path), reason, "{path}");
    }
}
