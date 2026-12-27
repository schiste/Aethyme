//! `deploy --verify-only`: checking a deployed checkout.

use super::*;

/// Describe the checkout actually inspected. The upstream comparison uses only
/// existing local refs; failure to resolve either side is reported as unknown.
fn checkout_context(repo: &std::path::Path) -> String {
    let git = |args: &[&str]| -> Option<String> {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(args)
            .env("GIT_OPTIONAL_LOCKS", "0")
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        Some(String::from_utf8(output.stdout).ok()?.trim().to_owned())
    };
    let head = git(&["rev-parse", "--verify", "HEAD"])
        .filter(|value| value.len() >= 40 && value.chars().all(|c| c.is_ascii_hexdigit()));
    let behind = git(&["rev-list", "--count", "HEAD..@{upstream}"])
        .and_then(|value| value.parse::<u64>().ok());
    let head = head.as_deref().unwrap_or("unknown");
    let upstream = match behind {
        Some(count) => format!("{count} commits behind locally recorded upstream (no fetch)"),
        None => "upstream divergence unknown (no fetch)".to_string(),
    };
    format!(
        "Checkout inspected: {} (HEAD {head}; {upstream}).",
        repo.display()
    )
}

pub(in crate::cli) fn run_verify(rest: &[String]) -> u8 {
    let (repo, _force) = match parse_repo_arg("verify", rest) {
        Ok(parsed) => parsed,
        Err((message, code)) => {
            eprintln!("Error: {message}");
            return code;
        }
    };
    let results = match verify(&repo.given) {
        Ok(results) => results,
        Err(message) => {
            eprintln!("Error: {message}");
            return 1;
        }
    };
    for r in &results {
        println!("{}", result_line(r));
    }
    // A stale `.aethyme/**` path breaks the next session to start, not the
    // commit that moved the file, so name every one now (#289).
    let unresolved = crate::path_references::unresolved_path_references(&repo.given);
    for reference in &unresolved {
        let marker = if reference.kind.fails() {
            "FAIL"
        } else {
            "WARN"
        };
        println!("  [{marker:<4}] {reference}");
    }
    let references_ok = !unresolved.iter().any(|reference| reference.kind.fails());
    if !is_ok(&results) || !references_ok {
        eprintln!("{}", checkout_context(&repo.given));
        eprintln!("If this checkout is stale, inspect a fresh broker session before repairing guidance; preserve uncommitted work.");
        eprintln!("Verification failed.");
        return 1;
    }

    let summary = match summarize(&repo.given) {
        Ok(summary) => summary,
        Err(message) => {
            eprintln!("Error: {message}");
            return 1;
        }
    };
    let field =
        |value: &Value, key: &str| -> String { value.get(key).unwrap_or(&Value::Null).py_str() };
    let bool_field = |value: &Value, key: &str| -> String {
        match value.get(key) {
            Some(Value::Bool(b)) => py_bool(*b).to_string(),
            Some(other) => other.py_str(),
            None => "None".to_string(),
        }
    };

    let mut event_payload = Value::object();
    event_payload.set("ok", Value::Bool(true));
    event_payload.set(
        "recommended_skill",
        summary
            .get("recommended_skill")
            .cloned()
            .unwrap_or(Value::Null),
    );
    event_payload.set(
        "recommended_mode",
        summary
            .get("recommended_mode")
            .cloned()
            .unwrap_or(Value::Null),
    );
    event_payload.set(
        "experience_telemetry_before_write",
        summary
            .get("experience_telemetry")
            .cloned()
            .unwrap_or(Value::Null),
    );
    if let Err(message) = append_event(&repo.given, "enhance.verify", event_payload) {
        eprintln!("Error: {message}");
        return 1;
    }

    let empty = Value::object();
    let onboarding = summary.get("onboarding").unwrap_or(&empty);
    let act = summary.get("act").unwrap_or(&empty);
    let freshness = summary.get("freshness").unwrap_or(&empty);
    let experience = summary.get("experience_telemetry").unwrap_or(&empty);

    println!("Enhancement summary:");
    println!(
        "  Recommendation: load `{}` then run `{}`",
        field(&summary, "recommended_skill"),
        field(&summary, "recommended_mode"),
    );
    println!("  Reason: {}", field(&summary, "reason"));
    println!(
        "  Onboarding: commands={}, areas={}, entrypoints={}, notes={}, overrides={}",
        field(onboarding, "commands"),
        field(onboarding, "areas"),
        field(onboarding, "entrypoints"),
        field(onboarding, "notes"),
        bool_field(onboarding, "overrides_applied"),
    );
    println!(
        "  Act starter: fast_test={}, entrypoints={}, caution_zones={}",
        bool_field(act, "has_fast_test"),
        field(act, "entrypoints"),
        field(act, "caution_zones"),
    );
    if freshness
        .get("override_exists")
        .map(Value::truthy)
        .unwrap_or(false)
    {
        let stale_joined = freshness
            .get("stale_targets")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .map(Value::py_str)
                    .collect::<Vec<_>>()
                    .join(",")
            })
            .unwrap_or_default();
        println!(
            "  Override freshness: regeneration_required={}, stale_targets={}",
            bool_field(freshness, "regeneration_required"),
            if stale_joined.is_empty() {
                "none".to_string()
            } else {
                stale_joined
            },
        );
    }
    println!(
        "  Experience telemetry: events={}, last={}",
        field(experience, "event_count"),
        field(experience, "last_event_type"),
    );
    let status = match refresh_status(&repo.given) {
        Ok(status) => status,
        Err(message) => {
            eprintln!("Error: {message}");
            return 1;
        }
    };
    let next_command = status
        .get("recommended_next_action")
        .and_then(|r| r.get("command"))
        .unwrap_or(&Value::Null)
        .py_str();
    println!(
        "  Experience status: next=`{next_command}`, artifacts=.aethyme/generated/experience-status.json,.aethyme/generated/experience-status.md"
    );
    println!("All discoverability files present and substituted.");
    0
}

fn result_line(r: &crate::deploy::VerifyResult) -> String {
    let strict = r.strict_policy();
    let marker = match r.verdict() {
        crate::deploy::Verdict::Ok => "OK",
        crate::deploy::Verdict::Warn => "WARN",
        crate::deploy::Verdict::Fail => "FAIL",
    };
    let mut notes: Vec<String> = Vec::new();
    if !r.exists {
        notes.push(if r.required {
            "missing".into()
        } else {
            "optional local integration not installed".into()
        });
    } else if r.placeholder_present {
        notes.push("placeholder not substituted".into());
    }
    if r.exists && !r.matches_canonical {
        if r.invalid_hook_settings() {
            notes.push("cannot read settings as a JSON object".into());
        } else if strict {
            notes.push(match r.policy_provenance.as_ref() {
                Some(PolicyProvenance::StaleGenerated { generator_version }) => format!(
                    "generated by Aethyme {generator_version}; current is {} — run `aethyme deploy --repo <repo>`",
                    env!("CARGO_PKG_VERSION")
                ),
                Some(PolicyProvenance::ModifiedAfterGeneration {
                    generator_version,
                }) => format!(
                    "content changed after Aethyme {generator_version} generation; direct edits unsupported; use .aethyme/overrides/agents.json"
                ),
                Some(PolicyProvenance::LegacyGenerated) =>
                    "generated content differs, but deployment provenance is unavailable — review `aethyme upgrade plan --repo . --diff`, then run `aethyme deploy --repo <repo>`".into(),
                Some(PolicyProvenance::Unmanaged) | None =>
                    "content is not recognized as Aethyme-generated; use .aethyme/overrides/agents.json instead of direct edits".into(),
                Some(PolicyProvenance::Current) =>
                    "generated policy does not match the current managed layout".into(),
            });
        } else {
            notes.push("content drift (allowed)".into());
        }
    }
    let suffix = if notes.is_empty() {
        String::new()
    } else {
        format!("  ({})", notes.join(", "))
    };
    // Python: f"  [{marker:4}] {path}{suffix}"
    format!("  [{marker:<4}] {}{suffix}", r.relative_path)
}

#[cfg(test)]
mod tests;
