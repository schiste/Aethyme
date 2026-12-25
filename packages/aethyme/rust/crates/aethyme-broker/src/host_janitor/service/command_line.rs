//! The `service` command.

use super::*;

/// `aethyme storage janitor service ...`
pub fn cli(args: &[String]) -> u8 {
    let json_output = args.iter().any(|arg| arg == "--json");
    let confirmation = args
        .iter()
        .position(|arg| arg == "--confirm")
        .and_then(|index| args.get(index + 1))
        .map(String::as_str);
    let result = (|| -> io::Result<Value> {
        let home = home()?;
        let uid = uid();
        match args.first().map(String::as_str) {
            Some("plan") => {
                let plan = current_plan()?;
                Ok(json!({
                    "schema": PLAN_SCHEMA,
                    "action": "plan",
                    "plan": plan,
                    "legacy_service": legacy_service_in(&home, uid, label_state),
                    "next_action": format!("aethyme storage janitor service install --confirm {}", plan.digest),
                }))
            }
            Some("status") => status(&home, uid),
            Some("install") => {
                install(confirmation.ok_or_else(|| invalid("install needs --confirm <digest>"))?)
            }
            Some(action @ ("activate" | "deactivate" | "uninstall")) => control(
                &home,
                uid,
                action,
                confirmation.ok_or_else(|| invalid("this action needs --confirm <digest>"))?,
            ),
            Some("refresh") => refresh(&home, uid),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "usage: aethyme storage janitor service plan|status|install|activate|deactivate|uninstall|refresh",
            )),
        }
    })();
    match result {
        Ok(value) => {
            if json_output {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&value).unwrap_or_default()
                );
            } else {
                print_human(&value);
            }
            crate::exit_status::SUCCESS
        }
        Err(error) if error.kind() == io::ErrorKind::InvalidInput => {
            eprintln!("Error: {error}");
            crate::exit_status::USAGE
        }
        Err(error) => {
            eprintln!("Error: {error}");
            crate::exit_status::REFUSED
        }
    }
}

fn print_human(value: &Value) {
    let field = |name: &str| value.get(name).and_then(Value::as_str);
    if let Some(action) = field("action") {
        println!("janitor service {action}");
    }
    for name in ["scheduler_state", "operation_result"] {
        if let Some(state) = field(name) {
            println!("  {name}: {state}");
        }
    }
    let plan = value.get("plan").or_else(|| value.get("installed"));
    if let Some(digest) = plan
        .and_then(|plan| plan.get("plan_digest").or_else(|| plan.get("digest")))
        .and_then(Value::as_str)
    {
        println!("  plan digest: {digest}");
    }
    if let Some(legacy) = value
        .get("legacy_service")
        .and_then(|legacy| legacy.get("advice"))
    {
        println!("Warning: {}", legacy.as_str().unwrap_or_default());
    }
    if let Some(next) = field("next_action") {
        println!("next: {next}");
    }
}
