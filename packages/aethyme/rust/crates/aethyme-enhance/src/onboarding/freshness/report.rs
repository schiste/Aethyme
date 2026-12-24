//! Whether generated artifacts are fresh against the override.

use super::*;

fn mtime_f64(repo_path: &Path, path: &Path) -> Option<f64> {
    let (_file, metadata) = open_regular_file_nofollow(repo_path, path, u64::MAX).ok()?;
    mtime_from_metadata(&metadata)
}

fn generated_artifact_matches(repo_path: &Path, relative_path: &str, expected: &str) -> bool {
    let path = repo_path.join(relative_path);
    read_regular_file_nofollow(repo_path, &path, expected.len() as u64)
        .is_ok_and(|(actual, _)| actual.as_slice() == expected.as_bytes())
}

/// Whether generated onboarding artifacts are fresh relative to overrides.
pub fn override_freshness(repo_path: &Path) -> Value {
    let repo_path = resolve_path(repo_path);
    let override_path = repo_path.join(ONBOARDING_OVERRIDE_PATH);
    let onboarding_path = repo_path.join(ONBOARDING_JSON_PATH);
    let act_path = repo_path.join(ACT_STARTER_JSON_PATH);

    let onboarding_exists = onboarding_path.exists();
    let act_exists = act_path.exists();
    if !override_path.exists() {
        return obj(vec![
            ("override_exists", Value::Bool(false)),
            (
                "generated_exists",
                obj(vec![
                    ("onboarding", Value::Bool(onboarding_exists)),
                    ("act", Value::Bool(act_exists)),
                ]),
            ),
            ("regeneration_required", Value::Bool(false)),
            ("stale_targets", Value::Array(vec![])),
        ]);
    }

    let override_read =
        read_regular_file_nofollow(&repo_path, &override_path, MAX_OVERRIDE_PROOF_BYTES);
    let override_mtime = override_read.as_ref().ok().and_then(|(_, mtime)| *mtime);
    let override_mtime_value = override_mtime.unwrap_or(0.0);
    let override_text = override_read
        .as_ref()
        .ok()
        .and_then(|(bytes, _)| std::str::from_utf8(bytes).ok());

    let onboarding_mtime = if onboarding_exists {
        mtime_f64(&repo_path, &onboarding_path)
    } else {
        None
    };
    let act_mtime = if act_exists {
        mtime_f64(&repo_path, &act_path)
    } else {
        None
    };

    let mut onboarding_stale = match (onboarding_mtime, override_mtime) {
        (Some(generated), Some(override_mtime)) if onboarding_exists => generated < override_mtime,
        _ => true,
    };
    let mut act_stale = match (act_mtime, override_mtime) {
        (Some(generated), Some(override_mtime)) if act_exists => generated < override_mtime,
        _ => true,
    };
    if (onboarding_stale || act_stale)
        && override_text.is_some_and(|text| {
            matches!(
                validate_override_text(text).get("ok"),
                Some(Value::Bool(true))
            )
        })
    {
        let text = override_text.expect("validated override text");
        let overrides = load_overrides_from_text(text);
        if let Ok(expected_files) = expected_onboarding_files_with_overrides(&repo_path, &overrides)
        {
            for (relative_path, expected) in expected_files {
                match relative_path.as_str() {
                    ONBOARDING_JSON_PATH if onboarding_stale && onboarding_exists => {
                        if generated_artifact_matches(&repo_path, &relative_path, &expected) {
                            onboarding_stale = false;
                        }
                    }
                    ACT_STARTER_JSON_PATH
                        if act_stale
                            && act_exists
                            && generated_artifact_matches(
                                &repo_path,
                                &relative_path,
                                &expected,
                            ) =>
                    {
                        act_stale = false;
                    }
                    _ => {}
                }
            }
        }
    }

    let mut stale_targets = Vec::new();
    if onboarding_stale {
        stale_targets.push(Value::str("onboarding"));
    }
    if act_stale {
        stale_targets.push(Value::str("act"));
    }

    obj(vec![
        ("override_exists", Value::Bool(true)),
        ("override_path", Value::str(ONBOARDING_OVERRIDE_PATH)),
        ("override_mtime", Value::Float(override_mtime_value)),
        (
            "generated_exists",
            obj(vec![
                ("onboarding", Value::Bool(onboarding_exists)),
                ("act", Value::Bool(act_exists)),
            ]),
        ),
        (
            "generated_mtime",
            obj(vec![
                (
                    "onboarding",
                    onboarding_mtime.map(Value::Float).unwrap_or(Value::Null),
                ),
                ("act", act_mtime.map(Value::Float).unwrap_or(Value::Null)),
            ]),
        ),
        (
            "regeneration_required",
            Value::Bool(!stale_targets.is_empty()),
        ),
        ("stale_targets", Value::Array(stale_targets)),
    ])
}

/// Small deterministic recommendation surface for the repo.
pub fn recommendation_summary(repo_path: &Path) -> Result<Value, String> {
    let artifact = build_onboarding_artifact(repo_path)?;
    Ok(obj(vec![
        ("recommended_skill", Value::str("repo-onboarding")),
        ("recommended_mode", Value::str("explore")),
        (
            "reason",
            Value::str("broad repo orientation and safe first-step guidance"),
        ),
        ("summon", req(&artifact, "summon")?.clone()),
        ("telemetry", req(&artifact, "telemetry")?.clone()),
    ]))
}
