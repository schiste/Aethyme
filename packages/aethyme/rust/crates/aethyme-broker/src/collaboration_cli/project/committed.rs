//! Reading the committed enrollment.

use super::*;

pub(in super::super) fn committed_enrollment(
    config: &str,
) -> Result<(ProjectKey, String), Failure> {
    // This path validates the exact committed file, instead of consulting the
    // mutable/default-branch config selector used by submit and capture.
    let parsed = config
        .parse::<toml::Value>()
        .map_err(|error| Failure::refused("config_unreadable", error.to_string(), CONFIRM_NEXT))?;
    let table = parsed
        .get("collaboration")
        .and_then(toml::Value::as_table)
        .ok_or_else(|| {
            Failure::refused(
                "collaboration_disabled",
                "committed config has no [collaboration] table",
                CONFIRM_NEXT,
            )
        })?;
    let mut unknown: Vec<&str> = table
        .keys()
        .map(String::as_str)
        .filter(|key| !["capture", "project", DESCRIPTOR_SETTING].contains(key))
        .collect();
    unknown.sort_unstable();
    if !unknown.is_empty() {
        return Err(Failure::refused(
            "unknown_setting",
            format!(
                "committed [collaboration] has unsupported keys: {}",
                unknown.join(", ")
            ),
            CONFIRM_NEXT,
        ));
    }
    match table.get("capture").and_then(toml::Value::as_str) {
        Some("advisory" | "required") => {}
        _ => {
            return Err(Failure::refused(
                "collaboration_disabled",
                "committed [collaboration] capture must be advisory or required",
                CONFIRM_NEXT,
            ));
        }
    }
    let project = table
        .get("project")
        .and_then(toml::Value::as_str)
        .ok_or_else(|| {
            Failure::refused(
                "not_configured",
                "committed [collaboration] must name its local project key",
                CONFIRM_NEXT,
            )
        })?;
    let project = ProjectKey::parse(project)
        .map_err(|error| Failure::refused("not_configured", error.to_string(), CONFIRM_NEXT))?;
    let pointer = table
        .get(DESCRIPTOR_SETTING)
        .and_then(toml::Value::as_str)
        .ok_or_else(|| {
            Failure::refused(
                "descriptor_pointer_missing",
                "committed [collaboration] must name the descriptor path",
                CONFIRM_NEXT,
            )
        })?
        .to_string();
    Ok((project, pointer))
}

/// The committed `.aethyme/config` in either format (#1223), as TOML text,
/// read with [`committed_regular_file`]'s regular-file and size checks.
pub(in super::super) fn committed_config_toml(
    repo: &Path,
    commit: &CommitOid,
    snapshot: &SourceSnapshot,
    limit: usize,
) -> Result<String, Failure> {
    let present: Vec<String> = aethyme_config::candidate_relpaths("config")
        .into_iter()
        .filter(|path| {
            snapshot
                .entries()
                .iter()
                .any(|entry| entry.path() == path.as_bytes())
        })
        .collect();
    if present.len() > 1 {
        return Err(Failure::refused(
            "config_ambiguous_format",
            format!(
                "{} are both committed; keep exactly one configuration file",
                present.join(" and ")
            ),
            CONFIRM_NEXT,
        ));
    }
    let path = present
        .into_iter()
        .next()
        .unwrap_or_else(|| CONFIG_PATH.into());
    let bytes = committed_regular_file(repo, commit, snapshot, &path, limit)?;
    let text = String::from_utf8(bytes).map_err(|_| {
        Failure::refused(
            "config_unreadable",
            "committed config is not UTF-8",
            CONFIRM_NEXT,
        )
    })?;
    let text = aethyme_config::ConfigText {
        format: aethyme_config::ConfigFormat::from_path(Path::new(&path))
            .unwrap_or(aethyme_config::ConfigFormat::Toml),
        path: path.into(),
        text,
    };
    text.toml_text()
        .map(|toml| toml.into_owned())
        .map_err(|error| Failure::refused("config_invalid", error.to_string(), CONFIRM_NEXT))
}

pub(in super::super) fn is_ancestor(
    repo: &Path,
    ancestor: &CommitOid,
    descendant: &CommitOid,
) -> Result<bool, Failure> {
    let output = archive::git(repo)
        .args([
            "merge-base",
            "--is-ancestor",
            ancestor.as_str(),
            descendant.as_str(),
        ])
        .stdin(Stdio::null())
        .output()
        .map_err(|error| {
            Failure::domain("git", format!("could not verify commit ancestry: {error}"))
        })?;
    match output.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(Failure::domain(
            "git",
            format!(
                "could not verify commit ancestry: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ),
        )),
    }
}

pub(super) fn retain_anchor(
    store: &CollaborationStore,
    descriptor: &ProjectDescriptor,
    expected: &SourceSnapshot,
) -> Result<(), Failure> {
    let retained = archive::retained(store, descriptor.anchor_snapshot())
        .map_err(|error| Failure::domain("archive", error.to_string()))?
        .ok_or_else(|| {
            Failure::refused(
                "anchor_not_retained",
                "the exact descriptor anchor is not retained in this local archive",
                "capture and retain the anchor commit in this local store before binding",
            )
        })?;
    if retained.commit.as_str() != descriptor.anchor_commit() {
        return Err(Failure::domain(
            "archive",
            "retained anchor snapshot points at a different commit".into(),
        ));
    }
    let manifest_digest = ObjectDigest::of_snapshot(descriptor.anchor_snapshot());
    let bytes = archive::read_object(store, &manifest_digest)
        .map_err(|error| Failure::domain("archive", error.to_string()))?;
    let manifest = archive::parse_manifest(&bytes)
        .ok_or_else(|| Failure::domain("archive", "retained anchor manifest is invalid".into()))?;
    if &manifest != expected {
        return Err(Failure::domain(
            "archive",
            "retained anchor manifest differs from the committed descriptor anchor".into(),
        ));
    }
    for entry in manifest.entries() {
        let digest = ObjectDigest::from_bytes(*entry.content_sha256());
        archive::read_object(store, &digest)
            .map_err(|error| Failure::domain("archive", error.to_string()))?;
    }
    Ok(())
}
