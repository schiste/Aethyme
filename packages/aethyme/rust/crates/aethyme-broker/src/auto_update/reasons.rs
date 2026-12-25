//! Counter names and messages for skips and refusals.

use super::*;

impl Skip {
    pub(super) fn counter(self) -> &'static str {
        match self {
            Skip::OptedOut => "self_update_skipped_opt_out",
            Skip::ReleaseSourceOverride => "self_update_skipped_release_override",
            Skip::NotInstallerManaged => "self_update_skipped_not_managed",
            Skip::RateLimited => "self_update_skipped_rate_limited",
        }
    }
}

impl Refusal {
    pub fn counter(self) -> &'static str {
        match self {
            Refusal::ReleaseSourceOverride => "self_update_refused_release_override",
            Refusal::Unverified => "self_update_refused_unverified",
        }
    }

    pub fn message(self) -> &'static str {
        match self {
            Refusal::ReleaseSourceOverride => {
                "automatic update ignores a release-source override; run `aethyme update apply` to use it"
            }
            Refusal::Unverified => {
                "automatic update requires a verified release signature (cosign on PATH); nothing was installed"
            }
        }
    }
}
