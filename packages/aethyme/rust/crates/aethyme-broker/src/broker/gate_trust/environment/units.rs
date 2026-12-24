//! What one component runs, as the approval record holds it.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::super::PolicyCommand;
use crate::environments::compile::CompiledComponent;
use crate::environments::spec::Runtime;

/// Variables `env up` adds to a component for the shared environments it
/// uses. A repository file cannot declare `AETHYME_*` names, so leaving them
/// out of the comparison leaves out nothing the file chose.
const ADDED_BY_AETHYME: &str = "AETHYME_SHARED_";

/// One component's approved execution: field name to the SHA-256 of its value.
/// The record holds digests only, never the commands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unit {
    pub component: String,
    pub fields: BTreeMap<String, String>,
}

impl Unit {
    /// The unit and the text a person reads before approving it. `None` when
    /// the component runs nothing.
    pub(super) fn of(component: &CompiledComponent) -> Option<(Self, Vec<PolicyCommand>)> {
        let commands = &component.commands;
        let health = component.health.as_ref().and_then(|h| h.command.as_ref());
        let mut parts: Vec<(&'static str, &'static str, String)> = [
            ("build", "environment.build", commands.build.as_ref()),
            (
                "provision",
                "environment.provision",
                commands.provision.as_ref(),
            ),
            ("start", "environment.start", commands.start.as_ref()),
            ("stop", "environment.stop", commands.stop.as_ref()),
            ("destroy", "environment.destroy", commands.destroy.as_ref()),
            (
                "template",
                "environment.template",
                commands.template.as_ref(),
            ),
            (
                "template_destroy",
                "environment.template_destroy",
                commands.template_destroy.as_ref(),
            ),
            (
                "activity_probe",
                "environment.activity_probe",
                commands.activity_probe.as_ref(),
            ),
            ("health", "environment.health", health),
        ]
        .into_iter()
        .filter_map(|(field, source, text)| Some((field, source, text?.clone())))
        .collect();
        let engine_run = matches!(component.runtime, Runtime::Compose | Runtime::Container);
        if parts.is_empty() && !engine_run {
            return None;
        }
        let mut runtime = component.runtime.as_str().to_string();
        for (label, value) in [
            ("engine", component.engine.map(|e| e.as_str().to_string())),
            ("file", component.compose_file.clone()),
            ("image", component.image.clone()),
            (
                "services",
                (!component.services.is_empty()).then(|| format!("{:?}", component.services)),
            ),
            (
                "args",
                (!component.args.is_empty()).then(|| format!("{:?}", component.args)),
            ),
        ] {
            if let Some(value) = value {
                runtime.push_str(&format!(" {label}={value}"));
            }
        }
        parts.push(("runtime", "environment.runtime", runtime));
        let env: Vec<String> = component
            .env
            .iter()
            .filter(|(name, _)| !name.starts_with(ADDED_BY_AETHYME))
            .map(|(name, value)| format!("{name}={value:?}"))
            .collect();
        if !env.is_empty() {
            parts.push(("env", "environment.env", env.join("\n")));
        }
        if !component.pass_env.is_empty() {
            let names = format!("{:?}", component.pass_env);
            parts.push(("pass_env", "environment.pass_env", names));
        }
        let unit = Self {
            component: component.name.clone(),
            fields: parts
                .iter()
                .map(|(field, _, text)| {
                    let digest = format!("{:x}", Sha256::digest(text.as_bytes()));
                    (field.to_string(), digest)
                })
                .collect(),
        };
        let shown = parts
            .into_iter()
            .map(|(_, source, text)| PolicyCommand {
                source,
                name: printable(&component.name),
                command: printable(&text),
            })
            .collect();
        Some((unit, shown))
    }

    /// `None` when approved as it stands, else what differs from the latest
    /// approval of a component of this name.
    pub(super) fn difference(&self, approved: &[Unit]) -> Option<String> {
        if approved.contains(self) {
            return None;
        }
        let name = printable(&self.component);
        let Some(last) = approved
            .iter()
            .rev()
            .find(|unit| unit.component == self.component)
        else {
            return Some(format!("{name} (never approved)"));
        };
        let changed: Vec<&str> = self
            .fields
            .keys()
            .chain(last.fields.keys())
            .filter(|field| self.fields.get(*field) != last.fields.get(*field))
            .map(String::as_str)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        Some(format!("{name} ({} changed)", changed.join(", ")))
    }
}

/// Text safe to show in an approval prompt: control and direction-changing
/// characters are escaped, and continuation lines are indented so they cannot
/// pass for another entry.
fn printable(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '\n' => shown.push_str("\n        "),
            '\t' => shown.push('\t'),
            '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => {
                shown.extend(character.escape_unicode());
            }
            other if other.is_control() => shown.extend(other.escape_default()),
            other => shown.push(other),
        }
    }
    shown
}
