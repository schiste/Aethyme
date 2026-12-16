//! The flight lane's shared semantics must not change during a session.
//!
//! The skill's `semantics/` tree is trusted: later sessions and other
//! projects load its `.lake` build outputs (`.olean`, `.trace`). The adapter
//! denies the agent every write under it, but the broker does not take its
//! word, and it does not let the adapter build anything either:
//!
//! - The semantics directory is `<skill dir>/semantics`, the skill dir being
//!   `[proof.flight] skill_dir` or the broker's `CODE_PROOF_SKILL_DIR`; it is
//!   handed to the adapter in `target.json`.
//! - Whether the session may extend the semantics is
//!   `allow_semantics_extension` from the configuration, never a claim.
//! - Before each session the broker runs the trusted build itself
//!   (`semantics_build`), digests `.lake` (`semantics_digest`), and compares
//!   the digest with the pin of the last known-good build (`semantics_pin`).
//!   After the adapter exits it digests again. Whatever the adapter reports,
//!   a difference is an error and taints the semantics: flight sessions stay
//!   blocked until `repin-semantics`.
//!
//! What the adapter reports is only recorded (`adapter_claims`).

use std::path::{Path, PathBuf};

use super::adapter::AdapterRun;
use super::config_lane::ProjectLaneConfig;
use super::lane::ProjectLane;
use super::semantics_digest::digest;

/// The reason recorded when the build outputs changed.
pub(super) const CHANGED_REASON: &str = "semantics build outputs changed during the session";

/// What the broker saw of the semantics right before the adapter ran.
pub(super) enum Snapshot {
    /// Not checked: another lane, or the config lets the session extend it.
    Off,
    Ready {
        dir: PathBuf,
        before: String,
    },
}

/// A session the broker refuses to start: a `status` and why.
pub(super) type Blocked = (&'static str, String);

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Verdict {
    NotApplicable,
    /// The configuration lets the session extend the semantics.
    Extended,
    /// The digest after equals the digest before.
    Intact,
    /// The adapter claimed something the configuration does not allow.
    Refused(String),
    /// The outputs moved or cannot be read: not trusted, and tainted.
    Changed(String),
}

/// The skill directory: the configured one, else the broker's environment.
pub(super) fn skill_dir(config: &ProjectLaneConfig) -> Option<PathBuf> {
    config.skill_dir.clone().map(PathBuf::from).or_else(|| {
        std::env::var_os("CODE_PROOF_SKILL_DIR")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    })
}

/// Build, digest and check against the pin, right before the adapter.
pub(super) fn snapshot(
    main_root: &Path,
    lane: ProjectLane,
    config: &ProjectLaneConfig,
) -> Result<Snapshot, Blocked> {
    if lane != ProjectLane::Flight || config.allow_semantics_extension {
        return Ok(Snapshot::Off);
    }
    let unavailable = |why: String| ("semantics_unavailable", why);
    let skill = skill_dir(config).ok_or_else(|| {
        unavailable("no skill directory is configured ([proof.flight] skill_dir)".into())
    })?;
    let dir = skill.join("semantics");
    if !dir.is_dir() {
        return Err(unavailable(format!(
            "the shared semantics {} is missing",
            dir.display()
        )));
    }
    super::semantics_build::build((main_root, &skill), config, false)
        .map_err(|why| ("semantics_build_failed", why))?;
    let before = digest(&dir)
        .map_err(|error| unavailable(format!("cannot digest the shared semantics: {error}")))?;
    let (revision, toolchain) = super::semantics_pin::key(&dir);
    let pinned = super::semantics_pin::load(main_root).filter(|pin| {
        pin.revision == revision && pin.toolchain == toolchain && !pin.digest.is_empty()
    });
    if let Some(pin) = pinned {
        if pin.digest != before {
            let why =
                "the semantics build outputs do not match the pinned known-good digest".to_string();
            crate::warn_unrecorded(
                "record the semantics taint",
                super::semantics_pin::taint(main_root, &why),
            );
            return Err(("semantics_tainted", why));
        }
    } else {
        // First build, or a new semantics revision: only the broker's own
        // build gets here, so it becomes the pin.
        let pin = super::semantics_pin::SemanticsPin {
            schema: super::semantics_pin::PIN_SCHEMA.into(),
            revision,
            toolchain,
            digest: before.clone(),
            pinned_at: crate::audit::format_utc_ms(crate::clock::epoch_ms()),
            tainted: None,
        };
        super::semantics_pin::save(main_root, &pin).map_err(unavailable)?;
    }
    Ok(Snapshot::Ready { dir, before })
}

/// Judge the finished session against the configuration and the disk.
pub(super) fn verify(
    (lane, config): (ProjectLane, &ProjectLaneConfig),
    snapshot: &Snapshot,
    run: &AdapterRun,
) -> Verdict {
    if lane != ProjectLane::Flight {
        return Verdict::NotApplicable;
    }
    if config.allow_semantics_extension {
        return Verdict::Extended;
    }
    let Snapshot::Ready { dir, before } = snapshot else {
        return Verdict::NotApplicable;
    };
    if run
        .claims
        .as_ref()
        .and_then(|claims| claims.semantics_extended)
        == Some(true)
    {
        return Verdict::Refused(
            "the adapter reported extending the shared semantics, which the configuration does not allow"
                .into(),
        );
    }
    match digest(dir) {
        Ok(after) if after == *before => Verdict::Intact,
        Ok(_) => Verdict::Changed(CHANGED_REASON.into()),
        Err(error) => Verdict::Changed(format!(
            "cannot digest the shared semantics after the session: {error}"
        )),
    }
}
