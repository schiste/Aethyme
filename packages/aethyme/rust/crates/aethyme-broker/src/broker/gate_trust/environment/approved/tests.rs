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

#[test]
fn commands_that_changed_after_they_were_shown_are_not_recorded() {
    let recorded = as_shown(
        vec![source("environments:checkout", "changed")],
        &[source("environments:checkout", "shown")],
    );
    let names: Vec<&str> = recorded
        .iter()
        .flat_map(|entry| &entry.units)
        .map(|unit| unit.component.as_str())
        .collect();
    assert_eq!(names, ["shown"]);
}
