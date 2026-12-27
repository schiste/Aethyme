use super::super::super::{GatePolicy, PolicySource};
use super::*;

fn source(label: &'static str, component: &str) -> PolicySource {
    PolicySource {
        source: label,
        trusted: false,
        policy: GatePolicy {
            policy_sha256: component.into(),
            commands: Vec::new(),
        },
        units: vec![Unit {
            component: component.into(),
            fields: Default::default(),
        }],
    }
}

fn gate(digest: &str) -> PolicySource {
    PolicySource {
        units: Vec::new(),
        ..source("checkout", digest)
    }
}

#[test]
fn commands_that_changed_after_they_were_shown_are_not_recorded() {
    let recorded = as_shown(
        vec![source("environments:checkout", "changed")],
        &[source("environments:checkout", "shown")],
    )
    .unwrap();
    let names: Vec<&str> = recorded
        .iter()
        .flat_map(|entry| &entry.units)
        .map(|unit| unit.component.as_str())
        .collect();
    assert_eq!(names, ["shown"]);
}

#[test]
fn a_gate_policy_that_changed_after_it_was_shown_refuses() {
    assert!(as_shown(vec![gate("changed")], &[gate("shown")]).is_none());
    assert!(as_shown(vec![gate("shown")], &[gate("shown")]).is_some());
}
