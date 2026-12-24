use super::*;

pub(super) fn manage_add(args: &[String]) -> u8 {
    let started = Instant::now();
    let parsed = match parse(
        args,
        &[],
        &["--package", "--executable", "--repair", "--args"],
        1,
    ) {
        Ok(parsed) => parsed,
        Err(message) => {
            return report_error(json_requested(args), "usage", &message, exit_status::USAGE);
        }
    };
    let Some(name) = parsed.positionals.first().cloned() else {
        return report_error(
            parsed.json,
            "usage",
            "manage add needs an entry name",
            exit_status::USAGE,
        );
    };
    let packages = parsed.all("--package");
    let executables = parsed.all("--executable");
    if packages.is_empty() && executables.is_empty() {
        return report_error(
            parsed.json,
            "usage",
            "manage add needs at least one --package or --executable",
            exit_status::USAGE,
        );
    }
    let args_mode = match parsed.one("--args").as_deref().map(ArgsMode::parse) {
        None => None,
        Some(Some(mode)) => Some(mode),
        Some(None) => {
            return report_error(
                parsed.json,
                "usage",
                "--args takes caller or pinned",
                exit_status::USAGE,
            );
        }
    };
    let repair = match parsed.one("--repair").as_deref().map(RepairMode::parse) {
        None => None,
        Some(Some(mode)) => Some(mode),
        Some(None) => {
            return report_error(
                parsed.json,
                "usage",
                "--repair takes auto or report",
                exit_status::USAGE,
            );
        }
    };
    let host = match host_or_error(parsed.json) {
        Ok(host) => host,
        Err(code) => return code,
    };
    let mut created: Option<Vec<String>> = None;
    let result = edit_host_file(&host, &name, |document| {
        if find_server(servers_mut(document)?, &name).is_none() {
            let mut table = Table::new();
            // Comments at the end of the file stay where they were: above
            // the appended table rather than after it.
            let trailing = document.trailing().clone();
            document.set_trailing("");
            table.decor_mut().set_prefix(trailing);
            table.insert("name", value(name.as_str()));
            let argv = match packages.first() {
                Some(package) => vec!["npx".to_string(), "-y".to_string(), package.clone()],
                None => vec![executables[0].clone()],
            };
            table.insert("argv", string_array(&argv));
            servers_mut(document)?.push(table);
            created = Some(argv);
        }
        let servers = servers_mut(document)?;
        let table = find_server(servers, &name).ok_or("the entry could not be added")?;
        table.insert("managed", value(true));
        if packages.is_empty() {
            table.remove("match_packages");
        } else {
            table.insert("match_packages", string_array(&packages));
        }
        if executables.is_empty() {
            table.remove("match_executables");
        } else {
            table.insert("match_executables", string_array(&executables));
        }
        if let Some(mode) = repair {
            table.insert("repair", value(mode.as_str()));
        }
        if let Some(mode) = args_mode {
            table.insert("args", value(mode.as_str()));
        }
        Ok(())
    });
    if let Err(message) = result {
        return report_error(
            parsed.json,
            "manage_refused",
            &message,
            exit_status::REFUSED,
        );
    }
    let (set, refreshed) = refresh_interception(&host);
    if parsed.json {
        print_json(&json!({
            "schema": MANAGE_SCHEMA,
            "action": "add",
            "name": name,
            "created": created.is_some(),
            "host_file": host_file(&host),
            "entries": entries_json(&set),
            "interception": refreshed,
            "phases_ms": {"total": elapsed_ms(started)},
        }));
        return exit_status::SUCCESS;
    }
    println!("{name} is managed ({}).", host_file(&host).display());
    if let Some(argv) = &created {
        println!(
            "  new entry: argv = {}; edit argv in the host file if the server starts differently",
            argv.join(" ")
        );
    }
    print_refresh_text(&refreshed);
    exit_status::SUCCESS
}
