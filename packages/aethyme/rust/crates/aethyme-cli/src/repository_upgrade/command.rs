//! `aethyme upgrade` argument handling and output.

use super::*;

pub fn run(args: &[String]) -> u8 {
    match run_inner(args) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("aethyme upgrade: {error}");
            1
        }
    }
}

fn run_inner(args: &[String]) -> Result<(), String> {
    if args
        .iter()
        .any(|arg| matches!(arg.as_str(), "--help" | "-h"))
    {
        print_usage();
        return Ok(());
    }
    let action = args
        .first()
        .map(String::as_str)
        .ok_or_else(|| "expected plan, apply, or recover".to_string())?;
    if action == "recover" {
        return run_recover(&args[1..]);
    }
    let mut repo = PathBuf::from(".");
    let mut mode = None;
    let mut confirm = None;
    let mut resolution_file = None;
    let mut json = false;
    let mut diff = false;
    let mut index = 1;
    while index < args.len() {
        match args[index].as_str() {
            "--repo" => {
                repo = PathBuf::from(args.get(index + 1).ok_or("--repo requires a path")?);
                index += 2;
            }
            "--local-only" => {
                mode = Some(RepositoryMode::LocalOnly);
                index += 1;
            }
            "--confirm" => {
                confirm = Some(
                    args.get(index + 1)
                        .ok_or("--confirm requires a digest")?
                        .clone(),
                );
                index += 2;
            }
            "--resolution-file" => {
                resolution_file = Some(PathBuf::from(
                    args.get(index + 1)
                        .ok_or("--resolution-file requires a path")?,
                ));
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            "--diff" => {
                diff = true;
                index += 1;
            }
            option => return Err(format!("unknown option {option}")),
        }
    }
    if diff && json {
        return Err("--diff and --json are separate review formats; choose one".into());
    }
    let mut migration_diff = None;
    let report = match action {
        "plan" => {
            let built = build_plan(
                &repo,
                mode,
                resolution_file.as_deref(),
                None,
                RepositoryPlanIntent::SchemaUpgrade,
            )?;
            if diff {
                migration_diff = Some(built.migration_diff);
            }
            built.report
        }
        "apply" => {
            if diff {
                return Err("--diff is available only for upgrade plan".into());
            }
            apply_with_resolution_file(
                &repo,
                mode,
                confirm
                    .as_deref()
                    .ok_or("apply requires --confirm <plan-sha256>")?,
                resolution_file.as_deref(),
            )?
        }
        other => {
            return Err(format!(
                "unknown action {other}; expected plan, apply, or recover"
            ));
        }
    };
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).map_err(|error| error.to_string())?
        );
    } else {
        println!(
            "Repository schema: {} -> {}",
            report.from_schema, report.to_schema
        );
        println!("Mode: {:?}", report.mode);
        println!("Applied: {}", report.applied);
        println!("Source HEAD: {}", report.repository_head);
        println!(
            "Existing managed state: {}",
            report.existing_managed_state_digest
        );
        println!("Migration diff SHA-256: {}", report.diff_sha256);
        println!("Plan SHA-256: {}", report.plan_digest);
        for migration in &report.migrations {
            println!("  migration: {migration}");
        }
        for path in &report.dirty_paths {
            println!("  dirty path: {path}");
        }
        for path in &report.overlapping_dirty_paths {
            println!("  overlapping dirty path: {path}");
        }
        for path in &report.disjoint_dirty_paths {
            println!("  disjoint dirty path: {path}");
        }
        for session in &report.active_sessions {
            println!(
                "  live session: {} ({:?})",
                session.session_id, session.status
            );
        }
        for lease in &report.relevant_leases {
            println!(
                "  relevant lease: {} by session {} ({:?}, overlaps {})",
                lease.path,
                lease.session_id,
                lease.kind,
                lease.overlapping_planned_paths.join(", ")
            );
        }
        for warning in &report.warnings {
            println!("  warning: {warning}");
        }
        for blocker in &report.blockers {
            println!("  blocker: {blocker}");
        }
        for customization in &report.customizations {
            println!(
                "  policy: {} ({:?}{})",
                customization.path,
                customization.classification,
                customization
                    .resolution
                    .map(|choice| format!(", resolution: {choice:?}"))
                    .unwrap_or_default()
            );
        }
        println!("Next: {}", report.next_action);
        if let Some(migration_diff) = migration_diff {
            print!(
                "{}",
                render_migration_diff_preview(
                    &migration_diff,
                    &report.diff_sha256,
                    DIFF_PREVIEW_LIMIT_BYTES,
                )
            );
        }
    }
    Ok(())
}

pub(super) fn render_migration_diff_preview(
    migration_diff: &str,
    raw_diff_sha256: &str,
    preview_limit_bytes: usize,
) -> String {
    let (preview, truncated) = bounded_terminal_text_preview(migration_diff, preview_limit_bytes);
    let mut rendered = format!(
        "Migration diff preview: {} escaped bytes shown from {} raw bytes; SHA-256 (raw) {}\nMigration diff:\n",
        preview.len(),
        migration_diff.len(),
        raw_diff_sha256
    );
    if migration_diff.is_empty() {
        rendered.push_str("(no changes)\n");
        return rendered;
    }

    rendered.push_str(&preview);
    if truncated {
        if !preview.ends_with('\n') {
            rendered.push('\n');
        }
        rendered.push_str(
            "[terminal-safe diff preview truncated at a complete line boundary; raw SHA-256 covers the complete diff]\n",
        );
    }
    rendered
}

fn run_recover(args: &[String]) -> Result<(), String> {
    let mut repo = PathBuf::from(".");
    let mut plan_digest = None;
    let mut json = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--repo" => {
                repo = PathBuf::from(args.get(index + 1).ok_or("--repo requires a path")?);
                index += 2;
            }
            "--plan" => {
                plan_digest = Some(
                    args.get(index + 1)
                        .ok_or("--plan requires a digest")?
                        .clone(),
                );
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            option => return Err(format!("unknown recover option {option}")),
        }
    }

    let recovery = recover(
        &repo,
        plan_digest
            .as_deref()
            .ok_or("recover requires --plan <plan-sha256>")?,
    )?;
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&recovery).map_err(|error| error.to_string())?
        );
    } else {
        println!("Recovered plan: {}", recovery.plan_digest);
        for path in &recovery.restored_paths {
            println!("  restored: {path}");
        }
        println!("Next: {}", recovery.next_action);
    }
    Ok(())
}
