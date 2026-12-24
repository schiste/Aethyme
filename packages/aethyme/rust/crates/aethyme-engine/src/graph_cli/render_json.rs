//! Pretty JSON with a stable key order.

use super::*;

/// Render one `graph <subcommand>` invocation as the engine JSON.
///
/// `target` is the resolved target for subcommands that take one and
/// `None` for `overview`.
pub(super) fn render_subcommand_json(
    store: &ReadOnlyGraphStore,
    subcommand: &str,
    target: Option<&str>,
) -> Result<String, CliError> {
    let target = require_target(subcommand, target);
    match subcommand {
        "node" => {
            let t = target?;
            let view = node_view_redb(store, t)
                .map_err(|e| CliError::runtime(e.to_string()))?
                .ok_or_else(|| CliError::runtime(format!("node not found: {t}")))?;
            Ok(crate::json::graph_node_view(&view))
        }
        // The relation subcommands used to render an empty list for an
        // unresolvable target and exit 0, so a typo'd symbol was
        // indistinguishable from a symbol with genuinely no callers.
        // Resolving first reports not-found instead; a node that does
        // resolve but has no such relation still exits 0 with an empty
        // `items`.
        "children" => relation_json(store, subcommand, target?, children_view_redb),
        "parents" => relation_json(store, subcommand, target?, parents_view_redb),
        "callers" => relation_json(store, subcommand, target?, callers_view_redb),
        "callees" => relation_json(store, subcommand, target?, callees_view_redb),
        "docs" => relation_json(store, subcommand, target?, docs_view_redb),
        "configs" => relation_json(store, subcommand, target?, configs_view_redb),
        "expand" => {
            let t = target?;
            let view = graph_expand_view_redb(store, t)
                .map_err(|e| CliError::runtime(e.to_string()))?
                .ok_or_else(|| CliError::runtime(format!("node not found: {t}")))?;
            Ok(crate::json::graph_expand_view(&view))
        }
        "overview" => {
            let view =
                graph_overview_view_redb(store).map_err(|e| CliError::runtime(e.to_string()))?;
            Ok(crate::json::repo_overview_view(&view))
        }
        other => Err(CliError::usage(format!(
            "unsupported graph subcommand: {other}"
        ))),
    }
}

/// Resolve `target`, then run one relation view and render it as JSON.
///
/// The resolution step is what separates "no such node" from "this node
/// has no such relation". The engine's relation views return an empty
/// item list for an unresolvable target so library callers can treat
/// "absent" and "empty" uniformly; a CLI caller cannot, because an
/// agent scripting the command needs to tell a typo from a genuine
/// empty result.
fn relation_json(
    store: &ReadOnlyGraphStore,
    subcommand: &str,
    target: &str,
    view: fn(&ReadOnlyGraphStore, &str) -> Result<GraphRelationView, GraphStoreError>,
) -> Result<String, CliError> {
    if node_view_redb(store, target)
        .map_err(|e| CliError::runtime(e.to_string()))?
        .is_none()
    {
        return Err(CliError::runtime(format!(
            "node not found: {target}\n\
             a `{subcommand}` relation needs a real node; \
             look one up with `aethyme query symbol <name>`"
        )));
    }
    let view = view(store, target).map_err(|e| CliError::runtime(e.to_string()))?;
    Ok(crate::json::graph_relation(&view))
}

// ── Text renderers (ports of the Click renderers, dict-driven) ────────

pub(super) fn opt_str<'a>(payload: &'a Value, key: &str) -> Option<&'a str> {
    payload
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
}
