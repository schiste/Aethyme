use super::*;

/// The command that starts the planned server.
pub fn server_command(plan: &Plan) -> Command {
    let argv = &plan.resolution.argv;
    let mut command = Command::new(&argv[0]);
    command
        .args(&argv[1..])
        .current_dir(&plan.cwd)
        .env_clear()
        .envs(plan.environment.0.iter().cloned());
    command
}

/// Checks that can fail now, while the fallback is still possible.
pub fn preflight(plan: &Plan) -> Result<(), String> {
    let program = Path::new(&plan.resolution.argv[0]);
    if !is_executable_file(program) {
        return Err(format!("{} is not an executable file", program.display()));
    }
    if let Some(interpreter) = plan
        .resolution
        .identity
        .as_ref()
        .and_then(|identity| identity.interpreter.as_ref())
        && !is_executable_file(&interpreter.path)
    {
        return Err(format!(
            "the interpreter {} is not executable",
            interpreter.path.display()
        ));
    }
    // A shell shim that was kept runs `node` from the server's PATH.
    let shell_script = read_shebang(program)
        .is_some_and(|line| line.split_whitespace().next().is_some_and(is_shell));
    if shell_script
        && std::fs::read_to_string(program).is_ok_and(|text| text.contains("exec node "))
    {
        let local = program.parent().map(|dir| dir.join("node"));
        let path = plan
            .environment
            .0
            .iter()
            .find(|(name, _)| name == "PATH")
            .map(|(_, value)| value.clone());
        let found = local.as_deref().is_some_and(is_executable_file)
            || search_path("node", path.as_deref()).is_some();
        if !found {
            return Err(format!(
                "{} runs `node`, which is not on the server's PATH (env_inherit = \"none\" \
                 without PATH in env_allow?)",
                program.display()
            ));
        }
    }
    Ok(())
}

/// The stem under which an entry's stable resolution is remembered.
pub fn record_name(entry: &Entry) -> String {
    let safe = |text: &str| -> String {
        text.chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                    c
                } else {
                    '_'
                }
            })
            .collect()
    };
    match (&entry.scope, &entry.repository) {
        (Scope::Repository, Some(anchor)) => {
            format!("repository-{}-{}", safe(&anchor.identity), entry.name)
        }
        _ => format!("host-{}", entry.name),
    }
}
