use crate::proof_lane::ProjectLane;
use crate::proof_lane::config::ProofConfig;
use crate::proof_lane::config_lane::{CERT_ADAPTER, FLIGHT_ADAPTER};

fn parse(text: &str) -> Result<ProofConfig, String> {
    let value: toml::Value = toml::from_str(text).unwrap();
    ProofConfig::from_value(value.get("proof"))
}

#[test]
fn the_project_lanes_are_off_by_default_with_reference_adapters() {
    let config = parse("[review]\n").unwrap();
    assert!(!config.flight.enabled && !config.cert.enabled);
    assert!(config.flight.project.is_empty());
    assert_eq!(
        config.flight.adapter_for(ProjectLane::Flight),
        FLIGHT_ADAPTER
    );
    assert_eq!(config.cert.adapter_for(ProjectLane::Cert), CERT_ADAPTER);
    assert_eq!(config.flight.budget.max_sessions_per_day, 2);
    assert_eq!(config.flight.budget.max_tokens_per_week, 20_000_000);
}

#[test]
fn a_full_flight_table_parses() {
    let config = parse(
        "[proof.flight]\nenabled = true\nadapter = \"x/flight.sh\"\nallow_semantics_extension = true\n\
         [[proof.flight.project]]\nname = \"parser\"\npaths = [\"src/parser/**\"]\n\
         [proof.flight.budget]\nmax_sessions_per_day = 3\nmax_tokens_per_session = 2_000_000\n\
         max_wall_seconds_per_session = 7200\nmax_tokens_per_week = 20_000_000\n\
         [proof.cert]\nenabled = true\n",
    )
    .unwrap();
    assert!(config.flight.enabled && config.cert.enabled);
    assert!(config.flight.allow_semantics_extension);
    assert_eq!(config.flight.project[0].name, "parser");
    assert_eq!(config.flight.budget.max_sessions_per_day, 3);
    assert_eq!(
        config.flight.adapter_for(ProjectLane::Flight),
        "x/flight.sh"
    );
    assert!(!config.enabled, "breeze stays off");
}

#[test]
fn unknown_keys_and_bad_values_are_errors() {
    for (text, needle) in [
        ("[proof.flight]\nenabeld = true\n", "unknown field"),
        ("[proof.cert.budget]\nmax_sessions = 1\n", "unknown field"),
        (
            "[[proof.flight.project]]\nname = \"a\"\npaths = [\"x\"]\nowner = \"me\"\n",
            "unknown field",
        ),
        (
            "[[proof.flight.project]]\nname = \"Parser\"\npaths = [\"x\"]\n",
            "[a-z0-9-]",
        ),
        (
            "[[proof.flight.project]]\nname = \"a\"\npaths = [\"x\"]\n[[proof.flight.project]]\nname = \"a\"\npaths = [\"y\"]\n",
            "unique",
        ),
        (
            "[[proof.flight.project]]\nname = \"a\"\npaths = []\n",
            "at least one path",
        ),
        (
            "[[proof.cert.project]]\nname = \"a\"\npaths = [\"[\"]\n",
            "path",
        ),
        (
            "[proof.flight.budget]\nmax_sessions_per_day = 0\n",
            "max_sessions_per_day",
        ),
        (
            "[proof.cert.budget]\nmax_tokens_per_week = 5\n",
            "max_tokens_per_week",
        ),
        (
            "[proof.flight.budget]\nmax_wall_seconds_per_session = 5\n",
            "max_wall_seconds_per_session",
        ),
        (
            "[proof.flight]\nadapter = \"../x.sh\"\n",
            "repository-relative",
        ),
        ("[proof.cert]\nadapter = \"/x.sh\"\n", "repository-relative"),
        (
            "[proof.cert]\nallow_semantics_extension = true\n",
            "no semantics extension",
        ),
    ] {
        let error = parse(text).unwrap_err();
        assert!(error.contains(needle), "{text}: {error}");
    }
    let forty = "a".repeat(40);
    let ok = format!("[[proof.flight.project]]\nname = \"{forty}\"\npaths = [\"x\"]\n");
    assert!(parse(&ok).is_ok());
    let long = format!("[[proof.flight.project]]\nname = \"{forty}a\"\npaths = [\"x\"]\n");
    assert!(parse(&long).is_err());
}
