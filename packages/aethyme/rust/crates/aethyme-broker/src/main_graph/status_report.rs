//! `main-graph status`.

use super::*;

pub fn status(start: &Path) -> Result<StatusReport, String> {
    let locator = locate(start)?;
    let decision = plan(&locator, crate::clock::epoch_ms(), false);
    let state = load_state(&locator.root);
    let loaded = load_main_graph(start)?;
    Ok(match loaded {
        Some(loaded) => StatusReport {
            built: true,
            graph_root: locator.root,
            label: Some(label(&loaded)),
            commits_behind: loaded.commits_behind,
            meta: Some(loaded.graph.meta),
            decision,
            state,
        },
        None => StatusReport {
            built: false,
            graph_root: locator.root,
            label: None,
            meta: None,
            commits_behind: None,
            decision,
            state,
        },
    })
}
