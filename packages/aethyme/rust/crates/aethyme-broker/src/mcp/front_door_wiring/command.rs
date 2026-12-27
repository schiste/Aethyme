use super::*;

/// `aethyme mcp repair --front-door ...`.
pub fn run_command(args: &[String]) -> u8 {
    let started = Instant::now();
    let json = args.iter().any(|arg| arg == "--json");
    let fail = |code: &str, message: &str, exit: u8| {
        if json {
            println!(
                "{}",
                json!({"schema": super::super::cli::ERROR_SCHEMA, "code": code, "message": message})
            );
        } else {
            eprintln!("aethyme mcp repair: {message}");
        }
        exit
    };
    let usage = crate::exit_status::USAGE;
    let mut servers: Vec<String> = Vec::new();
    let (mut apply, mut check, mut repo_entry, mut replace, mut literal) =
        (false, false, false, false, false);
    let mut port = DEFAULT_PORT;
    let (mut agent, mut codex, mut claude, mut settings): (
        Option<String>,
        Option<PathBuf>,
        Option<PathBuf>,
        Option<PathBuf>,
    ) = (None, None, None, None);
    let mut iterator = args.iter();
    while let Some(arg) = iterator.next() {
        let mut value = |name: &str| {
            iterator
                .next()
                .cloned()
                .ok_or(format!("{name} takes a value"))
        };
        let parsed: Result<(), String> = match arg.as_str() {
            "--front-door" | "--json" => Ok(()),
            "--apply" => {
                apply = true;
                Ok(())
            }
            "--check" => {
                check = true;
                Ok(())
            }
            "--repo-entry" => {
                repo_entry = true;
                Ok(())
            }
            "--replace-plugin-playwright" => {
                replace = true;
                Ok(())
            }
            "--literal-token" => {
                literal = true;
                Ok(())
            }
            "--server" => value("--server").map(|name| servers.push(name)),
            "--agent" => value("--agent").map(|name| agent = Some(name)),
            "--codex-config" => {
                value("--codex-config").map(|path| codex = Some(PathBuf::from(path)))
            }
            "--claude-config" => {
                value("--claude-config").map(|path| claude = Some(PathBuf::from(path)))
            }
            "--claude-settings" => {
                value("--claude-settings").map(|path| settings = Some(PathBuf::from(path)))
            }
            "--port" => value("--port").and_then(|text| {
                text.parse::<u16>()
                    .ok()
                    .filter(|port| *port != 0)
                    .map(|number| port = number)
                    .ok_or_else(|| "--port takes a number from 1 to 65535".to_string())
            }),
            other => Err(format!("unexpected argument {other:?}")),
        };
        if let Err(message) = parsed {
            return fail("usage", &message, usage);
        }
    }
    if apply && check {
        return fail("usage", "use --check or --apply, not both", usage);
    }
    if agent
        .as_deref()
        .is_some_and(|agent| agent != "codex" && agent != "claude")
    {
        return fail("usage", "--agent takes codex or claude", usage);
    }
    if servers.is_empty() && !replace {
        return fail(
            "usage",
            "name at least one --server <entry> (opt in one server at a time) or --replace-plugin-playwright",
            usage,
        );
    }
    if servers.iter().any(|name| !valid_entry_name(name)) {
        return fail(
            "usage",
            "an entry name may use letters, digits, '-', '_' and '.' only",
            usage,
        );
    }
    let Some(host) = super::super::host_directory() else {
        return fail(
            "no_host_state",
            "the host state directory cannot be resolved",
            crate::exit_status::ENVIRONMENT,
        );
    };
    let store = TokenStore::new(&host);
    let literal_token = if literal {
        // A check shows the shape with a placeholder; only --apply creates
        // or reads the real token.
        if apply {
            match store.load_or_create() {
                Ok(token) => Some(token),
                Err(error) => {
                    return fail(
                        "token_unusable",
                        &format!("the front-door token is unusable: {error}"),
                        crate::exit_status::REFUSED,
                    );
                }
            }
        } else {
            Some("<token>".to_string())
        }
    } else {
        None
    };
    let wiring = Wiring {
        servers,
        repo_entry,
        replace_plugin_playwright: replace,
        port,
        literal_token,
    };
    let cwd = std::env::current_dir().ok();
    let locations = Locations::discover(cwd.as_deref(), codex, claude);
    let claude_settings = settings.or_else(|| {
        locations
            .home
            .as_ref()
            .map(|home| home.join(".claude/settings.json"))
    });
    let files = Files {
        locations,
        claude_settings,
    };
    let mut report = run(
        &wiring,
        &files,
        agent.as_deref(),
        apply,
        &host.join(repair::BACKUP_DIRECTORY),
    );
    report.token_file = Some(store.path().to_path_buf());
    record(
        &host,
        &report,
        u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
    );
    let failed = report.files.iter().any(|file| {
        matches!(
            file.state,
            "contended" | "write_failed" | "parse_error" | "refused_loose_permissions"
        )
    });
    if json {
        println!("{}", serde_json::to_string(&report).unwrap_or_default());
    } else {
        print_text(&report, &wiring);
    }
    if failed {
        crate::exit_status::FAILED
    } else {
        crate::exit_status::SUCCESS
    }
}
