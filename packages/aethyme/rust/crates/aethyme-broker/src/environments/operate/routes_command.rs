//! The routes command.

use crate::environments::cli::{Failure, Options, Output, environment_failure};
use crate::environments::logs::environments_directory;
use crate::environments::store::EnvironmentStore;
use crate::exit_status;
use serde_json::json;

pub(in crate::environments) fn run_routes(_: &Options) -> Result<Output, Failure> {
    let root = environments_directory()
        .ok_or_else(|| environment_failure("host state directory is unavailable".into()))?;
    let routes = match EnvironmentStore::open_default_read_only()
        .map_err(|error| environment_failure(error.to_string()))?
    {
        Some(store) => super::super::routes::route_table(&store, &root)
            .map_err(|error| environment_failure(error.to_string()))?,
        None => Vec::new(),
    };
    let port = super::super::proxy::proxy_port();
    let mut text = format!("proxy: http://127.0.0.1:{port} (Host header selects the route)\n");
    if routes.is_empty() {
        text.push_str("no routes\n");
    }
    for route in &routes {
        text.push_str(&format!(
            "  {:<48} {} {} {}\n",
            route.host,
            route.env_id,
            route.state,
            route
                .upstream
                .map(|p| format!("-> 127.0.0.1:{p}"))
                .or_else(|| route
                    .static_dir
                    .as_ref()
                    .map(|d| format!("static {}", d.display())))
                .unwrap_or_else(|| "(wakes on request)".into())
        ));
    }
    Ok((
        json!({
            "schema": super::super::cli::ROUTES_SCHEMA,
            "proxy": format!("http://127.0.0.1:{port}"),
            "token_file": root.join(super::super::proxy::TOKEN_FILE),
            "etag": super::super::routes::etag(&routes),
            "routes": routes,
        }),
        text,
        exit_status::SUCCESS,
    ))
}
