//! Finding the entries of a root and classing them again.

use super::*;

/// Add top-level entries that appeared under the roots, drop those that
/// disappeared, and classify known entries again: an entry first seen by a
/// binary that did not know its name (an older one) was recorded as
/// unclassified, which is never measured, so it is measured afresh as what
/// it is.
pub fn discover(ledger: &mut Ledger) {
    reclassify(ledger);
    let mut seen = Vec::new();
    for root in &ledger.roots {
        let Some(device) = device_of(&root.path) else {
            continue;
        };
        for name in read_names(&root.path) {
            if name.starts_with(".aethyme-storage-evicting-") {
                continue;
            }
            seen.push((root.path.clone(), name.clone()));
            let known = ledger
                .items
                .iter()
                .any(|item| item.root == root.path && item.name == name);
            if !known {
                ledger.items.push(Item {
                    root: root.path.clone(),
                    root_kind: root.kind,
                    class: classify(root.kind, &name),
                    name,
                    device,
                    bytes: 0,
                    measured: false,
                    entries: 0,
                    oldest_ms: 0,
                    newest_ms: 0,
                    measured_at_ms: 0,
                    children: Vec::new(),
                    walk: None,
                    foreign_bytes: 0,
                });
            }
        }
    }
    ledger.items.retain(|item| {
        seen.iter()
            .any(|(root, name)| *root == item.root && *name == item.name)
    });
}

/// Give every known item the class [`classify`] gives its name now; an item
/// whose class changed is reset to unmeasured (counter
/// `storage_ledger_reclassified`). Returns how many changed.
pub fn reclassify(ledger: &mut Ledger) -> usize {
    let mut changed = 0;
    for item in &mut ledger.items {
        let class = classify(item.root_kind, &item.name);
        if class == item.class {
            continue;
        }
        crate::phase_telemetry::add("storage_ledger_reclassified", Duration::ZERO);
        changed += 1;
        item.class = class;
        item.bytes = 0;
        item.measured = false;
        item.entries = 0;
        item.oldest_ms = 0;
        item.newest_ms = 0;
        item.measured_at_ms = 0;
        item.children.clear();
        item.walk = None;
    }
    changed
}
