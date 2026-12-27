//! Listing the refs of one namespace.

use super::*;

/// Every ref of the three namespaces, in name order.
pub(super) fn list_refs(root: &Path) -> Result<Vec<RefEntry>, String> {
    let output = run_git(
        root,
        &[
            "for-each-ref",
            "--sort=refname",
            "--format=%(objectname) %(refname) %(creatordate:unix)",
            PREREQUISITE_PREFIX,
            RETIRED_PREFIX,
            SNAPSHOT_PREFIX,
        ],
        None,
        LIST_BUDGET,
    )?;
    let text =
        std::str::from_utf8(&output.stdout).map_err(|_| "ref listing was not UTF-8".to_string())?;
    let mut entries = Vec::new();
    for line in text.lines() {
        let mut fields = line.splitn(3, ' ');
        let (Some(oid), Some(name)) = (fields.next(), fields.next()) else {
            return Err("ref listing line was malformed".into());
        };
        let created_ms = fields
            .next()
            .and_then(|seconds| seconds.trim().parse::<i64>().ok())
            .map(|seconds| seconds.saturating_mul(1000));
        let kind = if name.starts_with(PREREQUISITE_PREFIX) {
            Kind::RecoveryPrerequisite
        } else if name.starts_with(RETIRED_PREFIX) {
            Kind::Retired
        } else if name.starts_with(SNAPSHOT_PREFIX) {
            Kind::Snapshot
        } else {
            return Err("ref listing returned a ref outside its namespaces".into());
        };
        entries.push(RefEntry {
            name: name.to_string(),
            oid: oid.to_string(),
            kind,
            created_ms,
        });
    }
    entries.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(entries)
}
