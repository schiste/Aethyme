use crate::proof_lane::config::{DEFAULT_ADAPTER, ProofConfig};

fn parse(text: &str) -> Result<ProofConfig, String> {
    let value: toml::Value = toml::from_str(text).unwrap();
    ProofConfig::from_value(value.get("proof"))
}

#[test]
fn missing_table_is_the_disabled_default() {
    let config = parse("[review]\nrun_on_push = true\n").unwrap();
    assert!(!config.enabled);
    assert_eq!(config, ProofConfig::default());
    assert_eq!(config.adapter, DEFAULT_ADAPTER);
    assert_eq!(config.budget.max_targets_per_pr, 2);
    assert_eq!(config.budget.max_tokens_per_target, 800_000);
    assert_eq!(config.kill.window_days, 14);
}

#[test]
fn defaults_fill_a_partial_table() {
    let config = parse("[proof]\nenabled = true\nrisk_paths = [\"src/**\"]\n[proof.budget]\nmax_runs_per_day = 3\n").unwrap();
    assert!(config.enabled);
    assert_eq!(config.budget.max_runs_per_day, 3);
    assert_eq!(config.budget.max_tokens_per_day, 6_000_000);
    assert_eq!(config.kill.max_tokens_per_confirmed_bug, 8_000_000);
}

#[test]
fn unknown_fields_are_refused_at_every_level() {
    for text in [
        "[proof]\nenabeld = true\n",
        "[proof.budget]\nmax_runs = 3\n",
        "[proof.kill]\nwindow = 3\n",
    ] {
        let error = parse(text).unwrap_err();
        assert!(error.contains("unknown field"), "{text}: {error}");
    }
}

#[test]
fn ranges_and_paths_are_checked() {
    for (text, needle) in [
        (
            "[proof.budget]\nmax_targets_per_pr = 0\n",
            "max_targets_per_pr",
        ),
        (
            "[proof.budget]\nmax_tokens_per_day = 1000\n",
            "max_tokens_per_day",
        ),
        (
            "[proof.budget]\nmax_wall_seconds_per_target = 0\n",
            "max_wall_seconds_per_target",
        ),
        ("[proof.kill]\nwindow_days = 0\n", "window_days"),
        ("[proof]\nadapter = \"/bin/sh\"\n", "repository-relative"),
        ("[proof]\nadapter = \"../x.sh\"\n", "repository-relative"),
        ("[proof]\nrisk_paths = [\"src/[\"]\n", "risk_paths"),
    ] {
        let error = parse(text).unwrap_err();
        assert!(error.contains(needle), "{text}: {error}");
    }
}

#[test]
fn load_reads_the_main_checkout_config() {
    let dir = tempfile::tempdir().unwrap();
    assert!(!ProofConfig::load(dir.path()).unwrap().enabled);
    std::fs::create_dir_all(dir.path().join(".aethyme")).unwrap();
    std::fs::write(
        dir.path().join(".aethyme/config.toml"),
        "[proof]\nenabled = true\n",
    )
    .unwrap();
    assert!(ProofConfig::load(dir.path()).unwrap().enabled);
    std::fs::write(
        dir.path().join(".aethyme/config.toml"),
        "[proof]\nbogus = 1\n",
    )
    .unwrap();
    assert!(ProofConfig::load(dir.path()).is_err());
}

#[test]
fn comment_on_pr_is_off_unless_asked_for() {
    assert!(!parse("[proof]\nenabled = true\n").unwrap().comment_on_pr);
    assert!(
        parse("[proof]\nenabled = true\ncomment_on_pr = true\n")
            .unwrap()
            .comment_on_pr
    );
}
