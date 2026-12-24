//! The artifact's JSON form of a workspace.

use super::*;

pub(in crate::onboarding) fn workspace_value(
    workspace: &WorkspaceDescriptor,
    primary: bool,
) -> Value {
    obj(vec![
        ("root", Value::str(workspace.root.clone())),
        (
            "manifest",
            obj(vec![
                ("path", Value::str(workspace.manifest_path.clone())),
                ("kind", Value::str(workspace.manifest_kind.as_str())),
            ]),
        ),
        (
            "package_manager",
            Value::str(workspace.package_manager.clone()),
        ),
        (
            "languages",
            Value::Array(
                workspace
                    .languages
                    .iter()
                    .map(|language| Value::str(language.clone()))
                    .collect(),
            ),
        ),
        (
            "members",
            Value::Array(
                workspace
                    .members
                    .iter()
                    .map(|member| Value::str(member.clone()))
                    .collect(),
            ),
        ),
        (
            "lockfiles",
            Value::Array(
                workspace
                    .lockfiles
                    .iter()
                    .map(|lockfile| Value::str(lockfile.clone()))
                    .collect(),
            ),
        ),
        (
            "candidate_commands",
            Value::Array(
                workspace
                    .candidate_commands
                    .iter()
                    .map(|command| {
                        obj(vec![
                            ("kind", Value::str(command.kind.clone())),
                            ("command", Value::str(command.command.clone())),
                            ("source", Value::str(command.source.clone())),
                            ("confidence", Value::str(command.confidence.clone())),
                        ])
                    })
                    .collect(),
            ),
        ),
        (
            "evidence",
            Value::Array(
                workspace
                    .evidence
                    .iter()
                    .map(|evidence| {
                        obj(vec![
                            ("kind", Value::str(evidence.kind.clone())),
                            ("detail", Value::str(evidence.detail.clone())),
                            ("confidence", Value::str(evidence.confidence.clone())),
                        ])
                    })
                    .collect(),
            ),
        ),
        ("confidence", Value::str(workspace.confidence.clone())),
        ("primary", Value::Bool(primary)),
        (
            "ranking",
            obj(vec![
                ("root_manifest", Value::Bool(workspace.root == ".")),
                (
                    "declares_workspace",
                    Value::Bool(workspace.declares_workspace),
                ),
                ("member_count", Value::Int(workspace.members.len() as i128)),
                (
                    "ci_mentions",
                    Value::Int(workspace.ci_mention_count as i128),
                ),
                (
                    "executable_entrypoints",
                    Value::Int(workspace.executable_entrypoint_count as i128),
                ),
                (
                    "source_files",
                    Value::Int(workspace.source_file_count as i128),
                ),
            ]),
        ),
    ])
}
