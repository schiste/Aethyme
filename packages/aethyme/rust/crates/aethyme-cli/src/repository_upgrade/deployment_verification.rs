//! Post-migration and marker verification.

use super::*;

pub fn verify_current_marker(repo: &Path, mode: RepositoryMode) -> Result<(), String> {
    let marker = read_marker(repo, mode)?.ok_or_else(|| {
        format!(
            "missing {}; run `aethyme upgrade plan --repo .`",
            mode.marker_path()
        )
    })?;
    if marker.schema_version != REPOSITORY_SCHEMA_VERSION {
        return Err(format!(
            "repository schema is {}, binary requires {}; run `aethyme upgrade plan --repo .`",
            marker.schema_version, REPOSITORY_SCHEMA_VERSION
        ));
    }
    if !marker
        .applied_migrations
        .iter()
        .any(|migration| migration == MIGRATION_ID)
    {
        return Err(format!(
            "{} does not record required migration {MIGRATION_ID}; run `aethyme upgrade plan --repo .`",
            mode.marker_path()
        ));
    }
    Ok(())
}

fn verify_managed_policy(repo: &Path, relative: &str) -> Result<(), String> {
    let actual = std::fs::read_to_string(repo.join(relative))
        .map_err(|error| format!("post-migration verification failed for {relative}: {error}"))?;
    let canonical = aethyme_enhance::agents::render_agents_document(Some(repo))?;
    let expected = marked_policy(&canonical);
    let begin_count = actual.matches(aethyme_enhance::BLOCK_BEGIN).count();
    let end_count = actual.matches(aethyme_enhance::BLOCK_END).count();
    if begin_count != 1
        || end_count != 1
        || aethyme_enhance::render::splice_generated_block(&actual, &expected) != actual
    {
        return Err(format!(
            "post-migration verification failed: {relative} does not contain exactly one current Aethyme managed block"
        ));
    }
    Ok(())
}

pub(super) fn verify_deployment(
    repo: &Path,
    mode: RepositoryMode,
    customizations: &[RepositoryCustomization],
) -> Result<(), String> {
    verify_current_marker(repo, mode)?;
    match mode {
        RepositoryMode::Canonical => {
            let results = aethyme_enhance::deploy::verify(repo)?;
            let failures = results
                .iter()
                .filter(|result| !result.exists || result.placeholder_present)
                .filter(|result| {
                    !matches!(result.relative_path.as_str(), "AGENTS.md" | "CLAUDE.md")
                })
                .map(|result| result.relative_path.clone())
                .collect::<Vec<_>>();
            if !failures.is_empty() {
                return Err(format!(
                    "post-migration verification failed: {}",
                    failures.join(", ")
                ));
            }
            for relative in ["AGENTS.md", "CLAUDE.md"] {
                let preserved = resolved_choice(customizations, relative)
                    == Some(RepositoryResolutionChoice::Preserve);
                if !preserved {
                    verify_managed_policy(repo, relative)?;
                }
            }
        }
        RepositoryMode::LocalOnly => {
            let preserved =
                resolved_choice(customizations, aethyme_enhance::local::LOCAL_POLICY_PATH)
                    == Some(RepositoryResolutionChoice::Preserve);
            let failures = aethyme_enhance::local::verify(repo)?
                .into_iter()
                .filter(|failure| {
                    !(preserved && failure.contains(aethyme_enhance::local::LOCAL_POLICY_PATH))
                })
                .collect::<Vec<_>>();
            if !failures.is_empty() {
                return Err(format!(
                    "post-migration verification failed: {}",
                    failures.join("; ")
                ));
            }
            if !preserved {
                verify_managed_policy(repo, aethyme_enhance::local::LOCAL_POLICY_PATH)?;
            }
        }
    }
    Ok(())
}
