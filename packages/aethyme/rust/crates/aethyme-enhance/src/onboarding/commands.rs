//! Accumulating the repository's commands without duplicates.

use super::*;

mod collect;
mod sources;

pub(in crate::onboarding) use collect::collect_commands;
pub(in crate::onboarding) use sources::commands_from_compose;
pub(in crate::onboarding) use sources::commands_from_github_actions;
pub(in crate::onboarding) use sources::commands_from_procfile;
pub(in crate::onboarding) use sources::COMPOSE_FILENAMES;

pub(in crate::onboarding) struct CommandAdder {
    pub(in crate::onboarding) commands: Vec<Value>,
    pub(in crate::onboarding) seen: HashSet<String>,
}

impl CommandAdder {
    pub(in crate::onboarding) fn new() -> Self {
        CommandAdder {
            commands: Vec::new(),
            seen: HashSet::new(),
        }
    }

    pub(in crate::onboarding) fn add(
        &mut self,
        kind: &str,
        command: &str,
        source: &str,
        confidence: &str,
    ) {
        if self.seen.contains(command) {
            return;
        }
        self.seen.insert(command.to_string());
        self.commands.push(obj(vec![
            ("kind", Value::str(kind)),
            ("command", Value::str(command)),
            ("source", Value::str(source)),
            ("confidence", Value::str(confidence)),
        ]));
    }

    pub(in crate::onboarding) fn add_workspace(
        &mut self,
        command: &WorkspaceCommand,
        workspace: &WorkspaceDescriptor,
    ) {
        if self.seen.contains(&command.command) {
            return;
        }
        self.seen.insert(command.command.clone());
        self.commands.push(obj(vec![
            ("kind", Value::str(command.kind.clone())),
            ("command", Value::str(command.command.clone())),
            ("source", Value::str(command.source.clone())),
            ("confidence", Value::str(command.confidence.clone())),
            ("workspace_root", Value::str(workspace.root.clone())),
            (
                "provenance",
                Value::str("derived from tracked workspace manifest"),
            ),
        ]));
    }
}
