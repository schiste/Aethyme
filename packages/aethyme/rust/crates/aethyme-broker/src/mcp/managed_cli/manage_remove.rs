use super::*;

pub(super) fn manage_remove(args: &[String]) -> u8 {
    let started = Instant::now();
    let parsed = match parse(args, &[], &[], 1) {
        Ok(parsed) => parsed,
        Err(message) => {
            return report_error(json_requested(args), "usage", &message, exit_status::USAGE);
        }
    };
    let Some(name) = parsed.positionals.first().cloned() else {
        return report_error(
            parsed.json,
            "usage",
            "manage remove needs an entry name",
            exit_status::USAGE,
        );
    };
    let host = match host_or_error(parsed.json) {
        Ok(host) => host,
        Err(code) => return code,
    };
    let result = edit_host_file(&host, &name, |document| {
        let servers = servers_mut(document)?;
        let table =
            find_server(servers, &name).ok_or_else(|| format!("no host entry named {name:?}"))?;
        let mut removed = false;
        for key in ["managed", "match_packages", "match_executables", "repair"] {
            removed |= table.remove(key).is_some();
        }
        if removed {
            Ok(())
        } else {
            Err(format!("{name:?} is not managed"))
        }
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
            "action": "remove",
            "name": name,
            "host_file": host_file(&host),
            "entries": entries_json(&set),
            "interception": refreshed,
            "phases_ms": {"total": elapsed_ms(started)},
        }));
        return exit_status::SUCCESS;
    }
    println!("{name} is no longer managed; the entry itself is kept.");
    print_refresh_text(&refreshed);
    exit_status::SUCCESS
}
