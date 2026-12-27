//! Size limits, branch names and path lists.

use super::*;

pub(super) fn refuse_oversized(main_root: &Path, untracked: &[String]) -> Outcome<()> {
    let mut total = 0_u64;
    let mut sizes: Vec<(u64, &str)> = Vec::new();
    for path in untracked {
        if let Ok(metadata) = std::fs::symlink_metadata(main_root.join(path))
            && metadata.is_file()
        {
            total = total.saturating_add(metadata.len());
            sizes.push((metadata.len(), path));
        }
    }
    if total <= UNTRACKED_MAX_BYTES {
        return Ok(());
    }
    sizes.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));
    let largest = sizes
        .iter()
        .take(LARGEST_NAMED)
        .map(|(size, path)| format!("{path} ({size} bytes)"))
        .collect::<Vec<_>>()
        .join(", ");
    Err(Refusal::new(
        "snapshot_too_large",
        format!(
            "untracked files hold {total} bytes, over the {UNTRACKED_MAX_BYTES} byte limit; largest: {largest}"
        ),
    ))
}

/// `rescue/main-checkout-<UTC date>-<head7>`, with a numeric suffix when the
/// branch exists already.
pub(super) fn pick_name(ctx: &Ctx<'_>, head: &str) -> Outcome<String> {
    let date = crate::audit::format_utc_ms(crate::clock::epoch_ms())
        .chars()
        .take(10)
        .filter(char::is_ascii_digit)
        .collect::<String>();
    let base = format!(
        "rescue/main-checkout-{date}-{}",
        head.chars().take(7).collect::<String>()
    );
    for attempt in 0..NAME_ATTEMPTS {
        let candidate = if attempt == 0 {
            base.clone()
        } else {
            format!("{base}-{attempt}")
        };
        if !ctx.ref_exists(&format!("refs/heads/{candidate}"))? {
            return Ok(candidate);
        }
    }
    Err(Refusal::new(
        "git_failed",
        format!("{NAME_ATTEMPTS} rescue branches named {base} exist already"),
    ))
}

pub(super) fn nul_paths(bytes: &[u8]) -> Vec<String> {
    bytes
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(|path| String::from_utf8_lossy(path).into_owned())
        .collect()
}
