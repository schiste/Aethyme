//! What a killed gate leaves outside the broker's own stores, and the reviewed
//! plan that removes it (#287).
//!
//! A gate command that starts a container keeps it running after the gate is
//! killed, and the container keeps its volume mounted, so the next run of the
//! same gate refuses with "already mounted". Nothing in `broker.db`, the host
//! ledgers or the gate pidfiles names that container, so no broker view
//! showed it. The broker cannot start containers itself -- gate commands do --
//! but it does start every gate command, so it hands each one the labels to
//! put on what it starts (`AETHYME_GATE_LABELS`, `AETHYME_GATE_RUN_ID`) and
//! records the run id in the gate's pidfile. `broker doctor` then lists the
//! labelled resources with their owner's liveness next to the blockers of
//! every other store, and `doctor apply` removes, through a digest the
//! operator reviewed, only the ones whose owning run is verifiably over.
//! Everything whose owner it cannot establish is reported and kept.

use crate::{Broker, BrokerOpError, SessionStatus};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

mod cli_runtime;
mod cli_runtime_resources;
mod naming;
mod ownership_checks;
mod plan_removal;
mod plan_types;
mod planning;
mod run_labels;
mod runtime_output;
mod runtime_types;

pub use cli_runtime::CliContainerRuntime;
use naming::{hex, plan_digest, runtime_id, valid_gate_name};
pub use plan_types::{
    DebrisAction, DebrisApplyOutcome, DebrisApplyReport, DebrisItem, DebrisOwner, DebrisPlan,
    DebrisRemoval, DebrisRuntime,
};
pub use run_labels::GateRunLabels;
use runtime_output::{find_on_path, parse_runtime_lines};
pub use runtime_types::{ContainerRuntime, RuntimeResource, RuntimeResourceKind};

/// The run id of the gate command being executed, unique per run.
pub const GATE_RUN_ID_ENV: &str = "AETHYME_GATE_RUN_ID";

/// Space-separated `key=value` labels a gate command should put on every
/// container, volume or other runtime resource it starts.
pub const GATE_LABELS_ENV: &str = "AETHYME_GATE_LABELS";

/// The container CLI `broker doctor` asks (`docker`, `podman`, a path), or
/// `none` to skip the container runtime entirely.
pub const CONTAINER_RUNTIME_ENV: &str = "AETHYME_CONTAINER_RUNTIME";

/// Event recorded for every resource `doctor apply` removes.
pub const DOCTOR_REMOVED: &str = "broker.doctor.removed";

pub const DOCTOR_PLAN_SCHEMA_VERSION: u32 = 1;

const LABEL_GATE: &str = "aethyme.gate";

const LABEL_SESSION: &str = "aethyme.session";

const LABEL_REPO: &str = "aethyme.repo";

const LABEL_RUN: &str = "aethyme.run";

/// One container CLI call. A wedged daemon must not hang the doctor.
const RUNTIME_BUDGET: Duration = Duration::from_secs(10);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn docker_and_podman_label_shapes_both_parse() {
        let docker =
            r#"{"ID":"abcdef0123456789","Names":"pg","Labels":"aethyme.repo=k,aethyme.run=r1"}"#;
        let podman = r#"{"Name":"vol","Labels":{"aethyme.repo":"k","aethyme.gate":"g"}}"#;
        let containers = parse_runtime_lines(RuntimeResourceKind::Container, docker).unwrap();
        assert_eq!(containers[0].labels["aethyme.run"], "r1");
        assert_eq!(runtime_id(&containers[0]), "container:abcdef012345");
        let volumes = parse_runtime_lines(RuntimeResourceKind::Volume, podman).unwrap();
        assert_eq!(volumes[0].labels["aethyme.gate"], "g");
        assert_eq!(runtime_id(&volumes[0]), "volume:vol");
    }

    #[test]
    fn run_labels_name_every_owner_field() {
        let labels = GateRunLabels::new("quality", Some(7), "repokey");
        let value = labels.env_value();
        for expected in [
            "aethyme.gate=quality",
            "aethyme.session=7",
            "aethyme.repo=repokey",
            &format!("aethyme.run={}", labels.run),
        ] {
            assert!(value.split(' ').any(|pair| pair == expected), "{value}");
        }
        assert_ne!(
            labels.run,
            GateRunLabels::new("quality", Some(7), "repokey").run
        );
    }

    #[test]
    fn the_digest_ignores_wording_but_not_verdicts() {
        let item = DebrisItem {
            id: "container:abc".into(),
            kind: "container".into(),
            name: "pg".into(),
            session_id: Some(1),
            gate: Some("g".into()),
            run: Some("r".into()),
            owner: DebrisOwner::Dead,
            action: DebrisAction::Remove,
            reason: "one wording".into(),
            clear: None,
        };
        let reworded = DebrisItem {
            reason: "another wording".into(),
            ..item.clone()
        };
        assert_eq!(
            plan_digest(std::slice::from_ref(&item)),
            plan_digest(&[reworded])
        );
        let live = DebrisItem {
            owner: DebrisOwner::Live,
            action: DebrisAction::Report,
            ..item.clone()
        };
        assert_ne!(plan_digest(&[item]), plan_digest(&[live]));
    }
}
