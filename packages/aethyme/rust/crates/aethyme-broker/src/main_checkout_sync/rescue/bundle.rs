//! Writing the backup bundle.

use super::*;

/// Write `<common>/aethyme-rescue/<name>.bundle` holding the rescue branch
/// (the commits `upstream` lacks) and prove it with `git bundle verify`.
pub(super) fn write_bundle(
    ctx: &Ctx<'_>,
    inspection: &Inspection,
    reference: &str,
) -> Outcome<PathBuf> {
    let _span = crate::phase_telemetry::span("main_checkout_rescue_bundle");
    let directory = ctx.common.join(RESCUE_DIR);
    std::fs::create_dir_all(&directory)?;
    let file = directory.join(format!("{}.bundle", inspection.name.replace('/', "-")));
    if file.exists() {
        return Err(Refusal::new(
            "io_failed",
            format!("{} exists already", file.display()),
        ));
    }
    let partial = directory.join(format!(
        "{}.bundle.partial",
        inspection.name.replace('/', "-")
    ));
    std::fs::remove_file(&partial).ok();
    let partial_text = partial.to_string_lossy().into_owned();
    let exclude = format!("^{}", inspection.upstream_commit);
    let built = ctx
        .bytes(
            &["bundle", "create", "-q", &partial_text, reference, &exclude],
            None,
            None,
            false,
        )
        .and_then(|_| {
            ctx.bytes(
                &["bundle", "verify", "-q", &partial_text],
                None,
                None,
                false,
            )
        });
    if let Err(refusal) = built {
        std::fs::remove_file(&partial).ok();
        return Err(Refusal::new(
            "bundle_failed",
            format!(
                "the rescue bundle could not be written and verified: {}",
                refusal.message
            ),
        ));
    }
    std::fs::rename(&partial, &file)?;
    Ok(file)
}
