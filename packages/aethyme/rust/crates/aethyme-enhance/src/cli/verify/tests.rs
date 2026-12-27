//! Exercise the same per-target rendering as generated-only verification.

use super::*;
use crate::deploy::SETTINGS_FILE;
use std::fs;

#[test]
fn the_optional_hook_must_be_readable_and_active_to_report_ok() {
    let repo = std::env::temp_dir().join(format!("verify-hook-{}", std::process::id()));
    fs::create_dir(&repo).unwrap();
    fs::write(repo.join("README.md"), "# Fixture\n").unwrap();
    deploy(&repo, false).unwrap();
    let settings = repo.join(SETTINGS_FILE);
    let original = fs::read_to_string(&settings).unwrap();
    let check = |input: &str, marker: &str, note: &str| {
        fs::write(&settings, input).unwrap();
        let results = verify(&repo).unwrap();
        assert!(is_ok(&results));
        let hook = results
            .iter()
            .find(|r| r.relative_path.starts_with(SETTINGS_FILE))
            .unwrap();
        assert_eq!(
            result_line(hook),
            format!("  [{marker:<4}] {SETTINGS_FILE} (SessionStart hook){note}")
        );
        assert_eq!(fs::read_to_string(&settings).unwrap(), input);
    };

    check(&original, "OK", "");
    for input in ["{", "[]"] {
        check(input, "WARN", "  (cannot read settings as a JSON object)");
    }
    let absent = "  (optional local integration not installed)";
    check("{}", "WARN", absent);
    let disabled = original.replacen('{', r#"{"disableAllHooks":true,"#, 1);
    check(&disabled, "WARN", absent);
    let wrong_type = original.replace(r#""type": "command""#, r#""type": "prompt""#);
    check(&wrong_type, "WARN", absent);
    fs::remove_dir_all(&repo).unwrap();
}
