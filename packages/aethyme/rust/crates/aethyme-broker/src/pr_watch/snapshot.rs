//! Turning GitHub JSON into a snapshot.

use super::*;

pub(super) fn parse_github_snapshot(
    bytes: &[u8],
    selected: &[PullRequestActivityKind],
) -> Result<PullRequestSnapshot, PullRequestWatchError> {
    let value: serde_json::Value = serde_json::from_slice(bytes)?;
    let string = |field: &str| {
        value
            .get(field)
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let head_sha = string("headRefOid").to_ascii_lowercase();
    if head_sha.len() != 40 || !head_sha.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(PullRequestWatchError::Invalid(
            "provider must return a full 40-character head SHA".into(),
        ));
    }
    let mut activities = Vec::new();
    if selected.contains(&PullRequestActivityKind::Comment) {
        append_github_items(
            &mut activities,
            &value,
            "comments",
            PullRequestActivityKind::Comment,
        );
    }
    if selected.contains(&PullRequestActivityKind::Review) {
        append_github_items(
            &mut activities,
            &value,
            "reviews",
            PullRequestActivityKind::Review,
        );
    }
    if selected.contains(&PullRequestActivityKind::Check) {
        // Mergeability is a provider check observation, not an acceptance rule.
        // Include both immutable tips: an unchanged author head can become
        // conflicting when the base advances. Unknown/pending data is not clean.
        let merge_state = json_string(&value, "mergeStateStatus");
        let base_sha = json_string(&value, "baseRefOid").unwrap_or_default();
        if let Some(state @ ("DIRTY" | "BEHIND" | "CLEAN" | "BLOCKED" | "UNSTABLE" | "HAS_HOOKS")) =
            merge_state
            && base_sha.len() == 40
            && base_sha.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            let stable = serde_json::to_vec(&(&head_sha, base_sha.to_ascii_lowercase(), state))
                .expect("serializable merge state");
            activities.push(PullRequestActivityMetadata {
                kind: PullRequestActivityKind::Check,
                provider_id: format!("github:merge-state:{:x}", Sha256::digest(stable)),
                author: None,
                state: Some(format!("merge_state:{state}")),
                url: json_string(&value, "url").map(str::to_string),
                updated_at: None,
            });
        }
        for check in value
            .get("statusCheckRollup")
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
        {
            // Rollup nodes are either CheckRun or legacy StatusContext.
            // https://docs.github.com/en/graphql/reference/commits#statuscontext
            let field = |name| json_string(check, name).filter(|text| !text.is_empty());
            let legacy = field("__typename") == Some("StatusContext")
                || (field("context").is_some() && field("name").is_none());
            let name = field("name")
                .or_else(|| field("context"))
                .unwrap_or("check");
            let url = field("detailsUrl")
                .or_else(|| field("targetUrl"))
                .map(str::to_string);
            let state = field("conclusion")
                .or_else(|| field("status"))
                .or_else(|| field("state"))
                .map(str::to_string);
            let provider_id = if legacy {
                // Legacy status URLs often stay the same across commits. A
                // prior failure must not suppress a failure on a later head.
                let stable = serde_json::to_vec(&(&head_sha, name, &url, &state))
                    .expect("serializable status context");
                format!("status-context:{:x}", Sha256::digest(stable))
            } else {
                // Keep existing CheckRun identities to avoid replaying them.
                let stable = serde_json::to_vec(&(name, &url, &state)).expect("serializable check");
                format!("check:{:x}", Sha256::digest(stable))
            };
            activities.push(PullRequestActivityMetadata {
                kind: PullRequestActivityKind::Check,
                provider_id,
                author: None,
                state,
                url,
                updated_at: None,
            });
        }
    }
    activities.sort_by(|a, b| (a.kind, &a.provider_id).cmp(&(b.kind, &b.provider_id)));
    Ok(PullRequestSnapshot {
        number: value
            .get("number")
            .and_then(serde_json::Value::as_i64)
            .unwrap_or_default(),
        title: string("title"),
        url: string("url"),
        state: string("state").to_ascii_lowercase(),
        target_branch: string("baseRefName"),
        head_branch: string("headRefName"),
        head_sha,
        is_draft: value
            .get("isDraft")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        // GitHub reports ISO-8601 with a `Z` offset. Anything else is left as
        // unknown rather than guessed: a mis-parsed instant is worse than an
        // absent one, because it looks like a measurement.
        created_at_ms: json_timestamp_ms(&value, "createdAt"),
        merged_at_ms: json_timestamp_ms(&value, "mergedAt"),
        activities,
    })
}

/// Parse a GitHub ISO-8601 timestamp into Unix milliseconds.
///
/// Accepts only the shape GitHub documents for these fields: `YYYY-MM-DD` plus
/// `THH:MM:SS` and an optional fractional part, always `Z`. Returns `None` for
/// anything else, including `null` — which is how GitHub reports a pull request
/// that has not merged yet.
fn json_timestamp_ms(value: &serde_json::Value, field: &str) -> Option<i64> {
    let raw = value.get(field)?.as_str()?;
    parse_iso8601_utc_ms(raw)
}

fn append_github_items(
    output: &mut Vec<PullRequestActivityMetadata>,
    value: &serde_json::Value,
    field: &str,
    kind: PullRequestActivityKind,
) {
    for item in value
        .get(field)
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
    {
        let provider_id = json_string(item, "id")
            .or_else(|| json_string(item, "url"))
            .unwrap_or_default();
        if provider_id.is_empty() {
            continue;
        }
        output.push(PullRequestActivityMetadata {
            kind,
            provider_id: provider_id.to_string(),
            author: item
                .get("author")
                .and_then(|author| json_string(author, "login"))
                .map(str::to_string),
            state: json_string(item, "state").map(str::to_string),
            url: json_string(item, "url").map(str::to_string),
            updated_at: json_string(item, "updatedAt")
                .or_else(|| json_string(item, "submittedAt"))
                .or_else(|| json_string(item, "createdAt"))
                .map(str::to_string),
        });
    }
}

fn json_string<'a>(value: &'a serde_json::Value, field: &str) -> Option<&'a str> {
    value.get(field).and_then(serde_json::Value::as_str)
}
