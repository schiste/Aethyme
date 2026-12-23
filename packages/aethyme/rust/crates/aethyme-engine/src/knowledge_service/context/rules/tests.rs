use super::*;

fn read(text: &str) -> Result<Rules, &'static str> {
    let dir = tempfile::tempdir().unwrap();
    let file = file(dir.path());
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, text).unwrap();
    load(&file)
}

#[test]
fn an_absent_file_has_no_rules_and_a_broken_one_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let none = load(&file(dir.path())).unwrap();
    assert!(none.governs.is_empty() && !none.for_people("docs/a.md"));
    for text in [
        "",
        "{}",
        r#"{"schema_version":2}"#,
        r#"{"schema_version":1,"other":true}"#,
        r#"{"schema_version":1,"governs":{"a":{}}}"#,
        r#"{"schema_version":1,"governs":{"a":{"paths":["src/*.rs"]}}}"#,
        r#"{"schema_version":1,"governs":{"a":{"paths":["/src"]}}}"#,
        r#"{"schema_version":1,"governs":{"a":{"paths":["src/../b"]}}}"#,
        r#"{"schema_version":1,"people_only":["/"]}"#,
    ] {
        assert!(read(text).is_err(), "{text}");
    }
}

#[test]
fn a_rule_covers_one_file_or_one_directory() {
    let rules = read(
        r#"{"schema_version":1,"people_only":["docs/a.md","guides/"],
            "governs":{"one":{"paths":["src/"],"gates":["unit"]}}}"#,
    )
    .unwrap();
    assert!(rules.for_people("docs/a.md") && rules.for_people("guides/deep/b.md"));
    assert!(!rules.for_people("docs/a.md.bak") && !rules.for_people("guides.md"));
    assert!(rules.governs["one"].paths.contains("src/"));
}
