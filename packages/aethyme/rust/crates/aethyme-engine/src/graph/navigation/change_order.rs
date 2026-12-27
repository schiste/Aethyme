//! Symbols in the scope of a change.

use super::*;

pub(super) fn change_task_order(map: &RepositoryMap, anchors: &[Anchor]) -> Vec<String> {
    let mut order = navigation_order(anchors);
    if let Some(primary) = anchors.first() {
        for item in change_neighbor_displays(map, primary).into_iter().take(6) {
            if !order.contains(&item) {
                order.push(item);
            }
        }
    }
    order
}

pub(super) fn change_task_order_redb(
    store: &ReadOnlyGraphStore,
    anchors: &[Anchor],
) -> Result<Vec<String>, GraphStoreError> {
    let mut order = navigation_order(anchors);
    if let Some(primary) = anchors.first() {
        for item in change_neighbor_displays_redb(store, primary)?
            .into_iter()
            .take(6)
        {
            if !order.contains(&item) {
                order.push(item);
            }
        }
    }
    Ok(order)
}

pub(super) fn change_task_anchor_displays(anchors: &[Anchor]) -> Vec<String> {
    let mut displays = Vec::new();
    for anchor in anchors {
        let display = anchor.file.clone().unwrap_or_else(|| anchor.id.clone());
        if !displays.contains(&display) {
            displays.push(display);
            if displays.len() == 2 {
                break;
            }
        }
    }
    displays
}
