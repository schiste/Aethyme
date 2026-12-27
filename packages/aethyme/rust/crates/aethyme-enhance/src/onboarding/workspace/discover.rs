//! Discovering the workspaces of a snapshot.

use super::*;

impl WorkspaceInventory {
    pub(in crate::onboarding) fn discover(
        repo_path: &Path,
        surface_files: &OnboardingFileSnapshot,
    ) -> Result<Self, String> {
        let mut manifests = surface_files
            .sorted_paths()
            .into_iter()
            .filter(|path| MANIFEST_NAMES.contains(&file_name(path)))
            .collect::<Vec<_>>();
        manifests.sort();

        let mut candidates = manifests
            .iter()
            .filter_map(|path| {
                WorkspaceManifestKind::from_path(path)
                    .map(|kind| manifest_candidate(repo_path, path, kind))
            })
            .collect::<Result<Vec<_>, _>>()?;
        candidates.sort_by(|left, right| {
            path_depth(&left.root)
                .cmp(&path_depth(&right.root))
                .then(left.root.cmp(&right.root))
                .then(left.kind.cmp(&right.kind))
        });

        let cargo_roots = candidates
            .iter()
            .filter(|candidate| {
                candidate.kind == WorkspaceManifestKind::Cargo && candidate.declares_workspace
            })
            .map(|candidate| candidate.root.clone())
            .collect::<Vec<_>>();
        let pnpm_roots = candidates
            .iter()
            .filter(|candidate| candidate.kind == WorkspaceManifestKind::Pnpm)
            .map(|candidate| candidate.root.clone())
            .collect::<Vec<_>>();

        let workflow_text = tracked_workflow_text(repo_path, surface_files);
        let mut workspaces = Vec::new();
        for candidate in candidates {
            if candidate.kind == WorkspaceManifestKind::Cargo
                && !candidate.declares_workspace
                && nearest_ancestor_root(&candidate.root, &cargo_roots).is_some()
            {
                continue;
            }
            if candidate.kind == WorkspaceManifestKind::Node
                && pnpm_roots.iter().any(|root| {
                    *root == candidate.root || is_descendant_root(&candidate.root, root)
                })
            {
                continue;
            }

            let explicit_member_prefixes = candidate
                .declared_members
                .iter()
                .filter_map(|member| workspace_relative_member(&candidate.root, member))
                .map(normalized_path_components)
                .collect::<Vec<_>>();
            let excluded_member_prefixes = candidate
                .excluded_member_paths
                .iter()
                .map(|path| normalized_path_components(path))
                .collect::<Vec<_>>();
            let excludes_workspace_root = excluded_member_prefixes
                .iter()
                .any(|excluded| excluded.is_empty())
                && !explicit_member_prefixes
                    .iter()
                    .any(|explicit| explicit.is_empty());
            let mut members = candidate.declared_members;
            if candidate.kind == WorkspaceManifestKind::Cargo && candidate.declares_workspace {
                for path in &manifests {
                    if file_name(path) != "Cargo.toml" || *path == candidate.path {
                        continue;
                    }
                    let root = parent_path(path);
                    if is_descendant_root(&root, &candidate.root) {
                        members.push(root);
                    }
                }
            } else if candidate.kind == WorkspaceManifestKind::Pnpm {
                for path in &manifests {
                    if file_name(path) != "package.json" {
                        continue;
                    }
                    let root = parent_path(path);
                    if is_descendant_root(&root, &candidate.root) {
                        members.push(root);
                    }
                }
            }
            // Cargo excludes the root before enumeration; otherwise explicit member prefixes win.
            if excludes_workspace_root {
                members.clear();
            } else {
                members.retain(|member| {
                    if excluded_member_prefixes.is_empty() {
                        return true;
                    }
                    let Some(relative) = workspace_relative_member(&candidate.root, member) else {
                        return true;
                    };
                    let member_path = normalized_path_components(relative);
                    if explicit_member_prefixes
                        .iter()
                        .any(|explicit| member_path.starts_with(explicit.as_slice()))
                    {
                        return true;
                    }
                    !excluded_member_prefixes
                        .iter()
                        .any(|excluded| member_path.starts_with(excluded.as_slice()))
                });
            }
            members.sort();
            members.dedup();

            let mut lockfiles = surface_files
                .sorted_paths()
                .into_iter()
                .filter(|path| {
                    LOCKFILE_NAMES.contains(&file_name(path))
                        && is_within_root(path, &candidate.root)
                        && lockfile_matches(candidate.kind, file_name(path))
                })
                .collect::<Vec<_>>();
            lockfiles.sort();

            let package_manager = candidate
                .kind
                .package_manager(&candidate.root, &surface_files.paths)
                .to_string();
            let languages = candidate
                .kind
                .languages(&candidate.root, &surface_files.paths);
            let source_file_count = surface_files
                .paths
                .iter()
                .filter(|path| is_within_root(path, &candidate.root) && is_source_path(path))
                .count();
            let executable_entrypoint_count = surface_files
                .paths
                .iter()
                .filter(|path| {
                    is_within_root(path, &candidate.root) && is_executable_entrypoint(path)
                })
                .count();
            let ci_mention_count = if candidate.root == "." {
                0
            } else {
                workflow_text.matches(&candidate.root).count()
            };
            let confidence = if candidate.parsed { "high" } else { "medium" };
            let mut evidence = vec![WorkspaceEvidence {
                kind: "tracked_manifest".into(),
                detail: candidate.path.clone(),
                confidence: "high".into(),
            }];
            if candidate.root == "." {
                evidence.push(WorkspaceEvidence {
                    kind: "root_manifest".into(),
                    detail: "manifest is at repository root".into(),
                    confidence: "high".into(),
                });
            }
            if !members.is_empty() {
                evidence.push(WorkspaceEvidence {
                    kind: "workspace_members".into(),
                    detail: format!("{} tracked member roots", members.len()),
                    confidence: "high".into(),
                });
            }
            if ci_mention_count > 0 {
                evidence.push(WorkspaceEvidence {
                    kind: "ci_usage".into(),
                    detail: format!("workspace root mentioned {ci_mention_count} time(s) in CI"),
                    confidence: "medium".into(),
                });
            }

            let candidate_commands = workspace_commands(
                repo_path,
                surface_files,
                &candidate.root,
                &candidate.path,
                candidate.kind,
                candidate.declares_workspace,
                &package_manager,
            )?;
            workspaces.push(WorkspaceDescriptor {
                root: candidate.root,
                manifest_path: candidate.path,
                manifest_kind: candidate.kind,
                package_manager,
                languages,
                members,
                lockfiles,
                candidate_commands,
                evidence,
                confidence: confidence.into(),
                source_file_count,
                executable_entrypoint_count,
                ci_mention_count,
                declares_workspace: candidate.declares_workspace,
            });
        }
        workspaces.sort_by(|left, right| {
            left.root
                .cmp(&right.root)
                .then(left.manifest_kind.cmp(&right.manifest_kind))
        });
        Ok(Self {
            manifests,
            workspaces,
        })
    }
}
