//! Checking a deployment against what would be generated.

use super::*;

mod policy;

pub(in crate::deploy) use policy::policy_receipt_body_is_intact;
pub(in crate::deploy) use policy::verify_policy_content;

/// Check each target plus the merged settings hook entry.
pub fn verify(repo: &Path) -> Result<Vec<VerifyResult>, String> {
    let mut out: Vec<VerifyResult> = Vec::new();
    out.push(verify_agents_document(repo)?);
    for (relative_path, template) in TARGETS {
        let dest = repo.join(relative_path);
        if !dest.exists() {
            out.push(VerifyResult {
                relative_path: relative_path.to_string(),
                required: !relative_path.starts_with(".claude/"),
                exists: false,
                placeholder_present: false,
                matches_canonical: false,
                policy_provenance: None,
            });
            continue;
        }
        let actual = read_text(&dest)?;
        let canonical = render_target(repo, relative_path, template)?;
        let (matches_canonical, policy_provenance) = if *relative_path == "CLAUDE.md" {
            let (matches, provenance) = verify_policy_content(&actual, &canonical);
            (matches, Some(provenance))
        } else {
            (actual == canonical, None)
        };
        out.push(VerifyResult {
            relative_path: relative_path.to_string(),
            required: !relative_path.starts_with(".claude/"),
            exists: true,
            placeholder_present: actual.contains(PLACEHOLDER),
            matches_canonical,
            policy_provenance,
        });
    }

    for (relative_path, content) in expected_onboarding_files(repo)? {
        let dest = repo.join(&relative_path);
        if !dest.exists() {
            let required = !relative_path.starts_with(".claude/");
            out.push(VerifyResult {
                relative_path,
                required,
                exists: false,
                placeholder_present: false,
                matches_canonical: false,
                policy_provenance: None,
            });
            continue;
        }
        let actual = read_text(&dest)?;
        out.push(VerifyResult {
            required: !relative_path.starts_with(".claude/"),
            relative_path,
            exists: true,
            placeholder_present: actual.contains(PLACEHOLDER),
            matches_canonical: actual == content,
            policy_provenance: None,
        });
    }

    // Settings hook check.
    let settings_label = format!("{SETTINGS_FILE} (SessionStart hook)");
    let settings_path = repo.join(SETTINGS_FILE);
    if !settings_path.exists() {
        out.push(VerifyResult {
            relative_path: settings_label,
            required: false,
            exists: false,
            placeholder_present: false,
            matches_canonical: false,
            policy_provenance: None,
        });
    } else {
        let text = read_text(&settings_path)?;
        match pyjson::loads(&text) {
            Err(_) => out.push(VerifyResult {
                relative_path: settings_label,
                required: false,
                exists: true,
                placeholder_present: false,
                matches_canonical: false,
                policy_provenance: None,
            }),
            Ok(settings) => {
                let installed = settings_has_hook(&settings);
                out.push(VerifyResult {
                    relative_path: settings_label,
                    required: false,
                    exists: installed,
                    placeholder_present: false,
                    matches_canonical: installed,
                    policy_provenance: None,
                });
            }
        }
    }

    Ok(out)
}

fn verify_agents_document(repo: &Path) -> Result<VerifyResult, String> {
    let dest = repo.join("AGENTS.md");
    if !dest.exists() {
        return Ok(VerifyResult {
            relative_path: "AGENTS.md".to_string(),
            required: true,
            exists: false,
            placeholder_present: false,
            matches_canonical: false,
            policy_provenance: None,
        });
    }
    let actual = read_text(&dest)?;
    let content = render_agents_document(Some(repo))?;
    let (matches_canonical, policy_provenance) = verify_policy_content(&actual, &content);
    Ok(VerifyResult {
        relative_path: "AGENTS.md".to_string(),
        required: true,
        exists: true,
        placeholder_present: actual.contains(PLACEHOLDER),
        matches_canonical,
        policy_provenance: Some(policy_provenance),
    })
}
