//! What a verification result means, and how it prints.

use super::*;

impl VerifyResult {
    pub(crate) fn strict_policy(&self) -> bool {
        matches!(self.relative_path.as_str(), "AGENTS.md" | "CLAUDE.md")
    }

    pub(crate) fn verdict(&self) -> Verdict {
        if self.invalid_hook_settings() {
            return Verdict::Warn;
        }
        match (
            self.exists,
            self.placeholder_present,
            self.strict_policy(),
            self.matches_canonical,
        ) {
            (true, false, false, _) | (true, false, true, true) => Verdict::Ok,
            _ if self.required => Verdict::Fail,
            _ => Verdict::Warn,
        }
    }
}

/// True iff every target exists and has its placeholder substituted;
/// content drift is allowed except for the generated root documents.
pub fn is_ok(results: &[VerifyResult]) -> bool {
    results.iter().all(|r| r.verdict() != Verdict::Fail)
}

/// Small enhancement summary with recommendations.
pub fn summarize(repo: &Path) -> Result<Value, String> {
    let files = expected_onboarding_files(repo)?;
    let content_of = |path: &str| -> Result<Value, String> {
        let (_, content) = files
            .iter()
            .find(|(rel, _)| rel == path)
            .ok_or_else(|| format!("KeyError: '{path}'"))?;
        pyjson::loads(content)
    };
    let onboarding = content_of(ONBOARDING_JSON_PATH)?;
    let act = content_of(ACT_STARTER_JSON_PATH)?;
    let recommendation = recommendation_summary(repo)?;
    let req = |value: &Value, key: &str| -> Result<Value, String> {
        value
            .get(key)
            .cloned()
            .ok_or_else(|| format!("KeyError: '{key}'"))
    };
    let mut summary = Value::object();
    summary.set(
        "recommended_skill",
        req(&recommendation, "recommended_skill")?,
    );
    summary.set(
        "recommended_mode",
        req(&recommendation, "recommended_mode")?,
    );
    summary.set("reason", req(&recommendation, "reason")?);
    summary.set("onboarding", onboarding_summary_payload(&onboarding)?);
    summary.set("act", act_summary_payload(&act)?);
    summary.set("freshness", override_freshness(repo));
    summary.set("experience_telemetry", summarize_events(repo)?);
    Ok(summary)
}
