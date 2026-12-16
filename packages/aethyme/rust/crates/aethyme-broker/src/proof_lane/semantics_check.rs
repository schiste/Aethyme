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
//!   the digest with the pin of the last known-good build (`semantics_pin`),
//!   before lake runs. After the adapter exits it digests again. Whatever the adapter reports,
//!   a difference is an error and taints the semantics: flight sessions stay
//!   blocked until `repin-semantics`.
//!
//! What the adapter reports is only recorded (`adapter_claims`).

use std::path::{Path, PathBuf};

use super::adapter::AdapterRun;
use super::config_lane::ProjectLaneConfig;
use super::lane::ProjectLane;
use super::semantics_digest::digest;
use super::semantics_pin::{self as pin, PinState};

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

/// Why flight sessions are blocked, if they are: a taint, or a pin that
/// cannot be read (which fails closed, it is never "no pin").
pub(super) fn tainted(main_root: &Path) -> Option<String> {
    match pin::load(main_root) {
        PinState::Missing => None,
        PinState::Corrupt(why) => Some(why),
        PinState::Valid(pin) => pin.tainted,
    }
}

/// Check, build, digest and pin, right before the adapter. The order is the
/// point: a pin that matches the key is compared with `.lake` BEFORE lake runs
/// (a build over tampered state would execute it), and a missing pin or a new
/// key is pinned only from the clean path (delete `.lake`, fetch, build).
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
    let taint = |why: String| {
        crate::warn_unrecorded("record the semantics taint", pin::taint(main_root, &why));
        ("semantics_tainted", why)
    };
    let digest_now = || {
        digest(&dir)
            .map_err(|error| unavailable(format!("cannot digest the shared semantics: {error}")))
    };
    let build = |clean: bool| {
        super::semantics_build::build((main_root, &skill), config, clean)
            .map_err(|why| ("semantics_build_failed", why))
    };
    super::semantics_build::probe((main_root, &skill), config).map_err(unavailable)?;
    let (revision, toolchain) = super::semantics_build::key(&dir);
    let pinned = match pin::load(main_root) {
        PinState::Corrupt(why) => return Err(taint(why)),
        PinState::Valid(pin) if pin.tainted.is_some() => {
            return Err(("semantics_tainted", pin.tainted.unwrap_or_default()));
        }
        PinState::Valid(pin)
            if pin.revision == revision && pin.toolchain == toolchain && !pin.digest.is_empty() =>
        {
            Some(pin)
        }
        _ => None,
    };
    let before = if let Some(pin) = pinned {
        if digest_now()? != pin.digest {
            return Err(taint(
                "the semantics build outputs do not match the pinned known-good digest; \
                 no build was run over them"
                    .into(),
            ));
        }
        build(false)?;
        let before = digest_now()?;
        if before != pin.digest {
            return Err(taint(
                "the build of the semantics changed outputs that matched the pin".into(),
            ));
        }
        before
    } else {
        build(true)?;
        let before = digest_now()?;
        let pin = pin::SemanticsPin {
            schema: pin::PIN_SCHEMA.into(),
            revision,
            toolchain,
            digest: before.clone(),
            pinned_at: crate::audit::format_utc_ms(crate::clock::epoch_ms()),
            tainted: None,
        };
        pin::save(main_root, &pin).map_err(unavailable)?;
        before
    };
    Ok(Snapshot::Ready { dir, before })
}

/// Judge the finished session against the configuration and the disk. The
/// after-digest is always taken, and a difference is `Changed` whatever the
/// adapter claimed; a claim violation is reported in addition, never instead.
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
    let claimed = run
        .claims
        .as_ref()
        .and_then(|claims| claims.semantics_extended)
        == Some(true);
    let violation = "the adapter reported extending the shared semantics, which the configuration does not allow";
    let moved = match digest(dir) {
        Ok(after) if after == *before => None,
        Ok(_) => Some(CHANGED_REASON.to_string()),
        Err(error) => Some(format!(
            "cannot digest the shared semantics after the session: {error}"
        )),
    };
    match (moved, claimed) {
        (Some(reason), true) => Verdict::Changed(format!("{reason}; {violation}")),
        (Some(reason), false) => Verdict::Changed(reason),
        (None, true) => Verdict::Refused(violation.into()),
        (None, false) => Verdict::Intact,
    }
}
