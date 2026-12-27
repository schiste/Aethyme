use super::*;

/// Validate the managed fields. `Ok(None)`: the entry is not managed.
pub fn validate_spec(raw: &RawSpec<'_>, scope: Scope) -> Result<Option<ManagedSpec>, SpecError> {
    let any_field = !raw.match_packages.is_empty()
        || !raw.match_executables.is_empty()
        || raw.repair.is_some()
        || raw.args.is_some()
        || !raw.base_args.is_empty();
    if scope == Scope::Repository && (raw.managed || any_field) {
        return Err((
            "managed",
            "managed_in_repository",
            "only the host file (<host state>/mcp/services.toml) can mark a server managed; a \
             repository file never can"
                .into(),
        ));
    }
    if !raw.managed {
        if any_field {
            let field = if !raw.match_packages.is_empty() {
                "match_packages"
            } else if !raw.match_executables.is_empty() {
                "match_executables"
            } else if raw.repair.is_some() {
                "repair"
            } else if raw.args.is_some() {
                "args"
            } else {
                "base_args"
            };
            return Err((
                field,
                "managed_fields_without_managed",
                format!("{field} has no effect without managed = true"),
            ));
        }
        return Ok(None);
    }
    if raw.match_packages.is_empty() && raw.match_executables.is_empty() {
        return Err((
            "match_packages",
            "managed_without_matchers",
            "a managed entry needs match_packages or match_executables".into(),
        ));
    }
    let mut match_packages = Vec::new();
    for word in raw.match_packages {
        let Some(name) = package_name(word) else {
            return Err((
                "match_packages",
                "invalid_package",
                format!("{word:?} is not a registry package name"),
            ));
        };
        if !match_packages.contains(&name) {
            match_packages.push(name);
        }
    }
    let mut match_executables = Vec::new();
    for name in raw.match_executables {
        if !valid_executable(name) {
            return Err((
                "match_executables",
                "invalid_executable",
                format!(
                    "{name:?} is not a program basename (A-Z, a-z, 0-9, '-', '_', '.', '+'; no \
                     '/')"
                ),
            ));
        }
        if name.starts_with("aethyme") || LAUNCHERS.contains(&name.as_str()) {
            return Err((
                "match_executables",
                "reserved_executable",
                format!(
                    "{name:?} is a launcher or Aethyme itself; launchers are always intercepted \
                     and matched by the package they run"
                ),
            ));
        }
        if !match_executables.contains(name) {
            match_executables.push(name.clone());
        }
    }
    let args = raw.args.unwrap_or_default();
    match args {
        ArgsMode::Caller => caller_shape(raw.argv, raw.base_args)?,
        ArgsMode::Pinned if !raw.base_args.is_empty() => {
            return Err((
                "base_args",
                "base_args_with_pinned",
                "with args = \"pinned\" the entry's arguments belong in argv".into(),
            ));
        }
        ArgsMode::Pinned => {}
    }
    Ok(Some(ManagedSpec {
        match_packages,
        match_executables,
        repair: raw.repair.unwrap_or_default(),
        args,
        base_args: raw.base_args.to_vec(),
    }))
}

/// `args = "caller"` appends the caller's arguments to the argv, which is
/// only correct for a top-level launcher (`npx`, `npm exec`, `pnpm exec`,
/// `pnpm dlx`, `pnpx`, `bunx`, `bun x`, `yarn dlx`) or a program run
/// directly, with nothing after the package or program: base options go in
/// `base_args`, and positionals would end up mixed with the caller's.
pub(super) fn caller_shape(argv: &[String], base_args: &[String]) -> Result<(), SpecError> {
    let refuse = |code: &'static str, message: String| Err(("args", code, message));
    let program = argv.first().map(|program| basename(program)).unwrap_or("");
    if matches!(
        program,
        "env" | "sh" | "bash" | "dash" | "zsh" | "node" | "nodejs" | "bun"
    ) && launcher_start(argv).is_none()
    {
        return refuse(
            "caller_args_unsupported_form",
            format!(
                "args = \"caller\" cannot append the caller's arguments to a `{program}` \
                 wrapper; start the launcher or program directly, or use args = \"pinned\""
            ),
        );
    }
    let rest = match classify(argv, 0) {
        Invocation::Launch { rest, .. } | Invocation::Direct { rest, .. } => rest,
        Invocation::Connect | Invocation::Unknown => {
            return refuse(
                "caller_args_unsupported_form",
                "args = \"caller\" needs an argv this build can read (a launcher form it \
                 recognises, or a program); use args = \"pinned\""
                    .into(),
            );
        }
    };
    if !rest.is_empty() {
        return refuse(
            "caller_args_argv_arguments",
            "with args = \"caller\" argv ends at the package or program: list required \
             options in base_args, or use args = \"pinned\""
                .into(),
        );
    }
    if base_args.iter().any(|arg| !arg.starts_with('-')) {
        return Err((
            "base_args",
            "base_args_positional",
            "base_args may hold options only (each starting with '-'); a positional would be \
             joined with the caller's"
                .into(),
        ));
    }
    Ok(())
}
