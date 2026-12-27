//! `deploy-skills` and `compile-skills`.

use super::*;

// ── skills ──────────────────────────────────────────────────────────────────

pub(in crate::repo_cli) fn run_deploy_skills(rest: &[String]) -> u8 {
    let parsed = match parse_args(rest, &["--force", "--remove"], &[]) {
        Ok(parsed) => parsed,
        Err(message) => return usage_error(&message),
    };
    let repo = match require_repo_dir(&parsed) {
        Ok(repo) => repo,
        Err(message) => return usage_error(&message),
    };
    if parsed.has_flag("--remove") {
        match skills::remove_skills(&repo) {
            Ok(removed) if !removed.is_empty() => {
                println!("Removed skills: {}", removed.join(", "));
            }
            Ok(_) => println!("No Aethyme skills found to remove."),
            Err(message) => return runtime_error(&message),
        }
        return 0;
    }
    match skills::deploy_skills(&repo, parsed.has_flag("--force")) {
        Ok(deployed) if !deployed.is_empty() => {
            println!("Deployed skills: {}", deployed.join(", "));
        }
        Ok(_) => println!("All skills already present (use --force to overwrite)."),
        Err(message) => return runtime_error(&message),
    }
    println!(
        "Note: `repo deploy-skills` is a compatibility path. Prefer `aethyme deploy --repo <path>`."
    );
    0
}

pub(in crate::repo_cli) fn run_compile_skills(rest: &[String]) -> u8 {
    let parsed = match parse_args(rest, &[], &["--skill"]) {
        Ok(parsed) => parsed,
        Err(message) => return usage_error(&message),
    };
    let repo = match require_repo_dir(&parsed) {
        Ok(repo) => repo,
        Err(message) => return usage_error(&message),
    };
    let skill_names: Vec<&str> = parsed.option_values("--skill");
    for skill in &skill_names {
        if *skill != "repo-onboarding" {
            return usage_error(&format!(
                "Invalid value for '--skill': '{skill}' is not one of 'repo-onboarding'."
            ));
        }
    }
    let selected: Vec<&str> = if skill_names.is_empty() {
        vec!["repo-onboarding"]
    } else {
        skill_names
    };
    let mut written: Vec<String> = Vec::new();
    if selected.contains(&"repo-onboarding") {
        let files = match onboarding::expected_onboarding_files(&repo) {
            Ok(files) => files,
            Err(message) => return runtime_error(&message),
        };
        for (relative_path, content) in files {
            let dest = repo.join(&relative_path);
            if let Some(parent) = dest.parent() {
                if let Err(e) = std::fs::create_dir_all(parent) {
                    return runtime_error(&format!("{}: {e}", parent.display()));
                }
            }
            if let Err(e) = std::fs::write(&dest, content) {
                return runtime_error(&format!("{}: {e}", dest.display()));
            }
            written.push(relative_path);
        }
    }

    for relative_path in &written {
        println!("  compiled   {relative_path}");
    }
    let mut payload = Value::object();
    payload.set(
        "selected_skills",
        Value::Array(selected.iter().map(|s| Value::str(*s)).collect()),
    );
    payload.set(
        "written_paths",
        Value::Array(written.iter().map(|p| Value::str(p.clone())).collect()),
    );
    match telemetry::event_payload_from_generated_artifacts(&repo) {
        Ok(Value::Object(entries)) => {
            for (key, value) in entries {
                payload.set(&key, value);
            }
        }
        Ok(_) => {}
        Err(message) => return runtime_error(&message),
    }
    if let Err(code) = append_event_or_error(&repo, "repo.compile-skills", payload) {
        return code;
    }
    println!(
        "Compiled repo skills for: {}",
        py_path_str(&parsed.positionals[0])
    );
    0
}
