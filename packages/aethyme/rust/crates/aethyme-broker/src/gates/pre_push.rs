//! Planning a pre-push validation.

use super::*;

/// Parse Git's pre-push stdin and prove that a single clean checkout can
/// truthfully validate every non-deletion update. Deletion-only pushes need no
/// content validation and therefore produce a plan without `pushed_sha`.
pub fn plan_pre_push(
    checkout: &GitRepo,
    remote: &str,
    input: &str,
) -> Result<PrePushPlan, PrePushValidationError> {
    let mut updates = Vec::new();
    for (index, line) in input.lines().enumerate() {
        let fields: Vec<_> = line.split_whitespace().collect();
        if fields.len() != 4 {
            return Err(PrePushValidationError::MalformedUpdate { line: index + 1 });
        }
        updates.push(PrePushUpdate {
            local_ref: fields[0].to_string(),
            local_sha: fields[1].to_string(),
            remote_ref: fields[2].to_string(),
            remote_sha: fields[3].to_string(),
        });
    }
    if updates.is_empty() {
        return Err(PrePushValidationError::NoUpdates);
    }
    updates.sort_by(|left, right| {
        left.local_ref
            .cmp(&right.local_ref)
            .then(left.remote_ref.cmp(&right.remote_ref))
            .then(left.local_sha.cmp(&right.local_sha))
    });

    let pushed_shas: BTreeSet<_> = updates
        .iter()
        .filter(|update| !update.local_sha.chars().all(|character| character == '0'))
        .map(|update| update.local_sha.clone())
        .collect();
    let pushed_sha = match pushed_shas.len() {
        0 => None,
        1 => pushed_shas.into_iter().next(),
        _ => {
            return Err(PrePushValidationError::MultipleTips {
                shas: pushed_shas.into_iter().collect::<Vec<_>>().join(", "),
            });
        }
    };
    if let Some(pushed_sha) = &pushed_sha {
        let head_sha = checkout.head_commit()?;
        if pushed_sha != &head_sha {
            return Err(PrePushValidationError::TipNotHead {
                pushed_sha: pushed_sha.clone(),
                head_sha,
            });
        }
        let dirty = checkout.dirty_paths()?;
        if !dirty.is_empty() {
            return Err(PrePushValidationError::DirtyCheckout {
                paths: dirty.into_iter().take(10).collect::<Vec<_>>().join(", "),
            });
        }
    }

    Ok(PrePushPlan {
        remote: remote.to_string(),
        pushed_sha,
        updates,
    })
}
