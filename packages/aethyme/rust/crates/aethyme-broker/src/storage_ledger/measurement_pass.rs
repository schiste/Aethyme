//! Measuring what is due within a time budget, and noting writes.

use super::*;

/// Measure entries round robin until `budget` elapses: dirty (noted by a
/// producer) and never-measured entries first, then unfinished walks.
pub fn measure_some(
    ledger: &mut Ledger,
    budget: Duration,
    dirty: &[(PathBuf, String)],
    beat: &mut dyn FnMut(),
) -> (Vec<String>, Vec<String>) {
    let deadline = Instant::now() + budget;
    let mut measured = Vec::new();
    let mut resumable = Vec::new();
    let count = ledger.items.len();
    if count == 0 {
        return (measured, resumable);
    }
    let mut order: Vec<usize> = (0..count)
        .filter(|index| {
            let item = &ledger.items[*index];
            dirty
                .iter()
                .any(|(root, name)| *root == item.root && *name == item.name)
        })
        .collect();
    order.extend((0..count).filter(|index| ledger.items[*index].measured_at_ms == 0));
    order.extend((0..count).filter(|index| ledger.items[*index].walk.is_some()));
    order.extend((0..count).map(|offset| (ledger.cursor + offset) % count));
    let mut done = std::collections::BTreeSet::new();
    for index in order {
        if Instant::now() >= deadline {
            break;
        }
        if !done.insert(index) {
            continue;
        }
        let item = &mut ledger.items[index];
        let label = format!("{}:{}", root_kind_name(item.root_kind), item.name);
        if measure_item(item, deadline, beat) {
            measured.push(label);
        } else {
            resumable.push(label);
        }
        ledger.cursor = (index + 1) % count;
    }
    (measured, resumable)
}

/// A producer's note that it wrote `relative` under the root of `kind`
/// (cheap: one small file; the worker re-measures it first).
pub fn note_written(host_state: &Path, kind: RootKind, relative: &str) {
    if !check::enabled(host_state) {
        return;
    }
    let directory = host_state.join(DIRTY_DIRECTORY);
    let name = format!(
        "{:x}.json",
        <sha2::Sha256 as sha2::Digest>::digest(format!("{kind:?}:{relative}").as_bytes())
    );
    let written = fs::create_dir_all(&directory).and_then(|()| {
        serde_json::to_vec(&serde_json::json!({"kind": kind, "relative": relative}))
            .map_err(io::Error::other)
            .and_then(|bytes| write_atomically(&directory.join(name), &bytes))
    });
    crate::warn_unrecorded("note a storage write", written);
}

/// Take the producers' notes: `(root path, top-level entry name)` to
/// re-measure first.
pub(crate) fn take_dirty(host_state: &Path, roots: &[Root]) -> Vec<(PathBuf, String)> {
    let directory = host_state.join(DIRTY_DIRECTORY);
    let mut dirty = Vec::new();
    for name in read_names(&directory) {
        let path = directory.join(&name);
        let note: Option<serde_json::Value> = fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok());
        crate::warn_unrecorded("consume a storage write note", fs::remove_file(&path));
        let Some(note) = note else {
            continue;
        };
        let kind: Option<RootKind> = note
            .get("kind")
            .cloned()
            .and_then(|kind| serde_json::from_value(kind).ok());
        let top = note
            .get("relative")
            .and_then(serde_json::Value::as_str)
            .and_then(|relative| relative.split('/').next())
            .map(str::to_string);
        if let (Some(kind), Some(top)) = (kind, top) {
            for root in roots.iter().filter(|root| root.kind == kind) {
                dirty.push((root.path.clone(), top.clone()));
            }
        }
    }
    dirty
}

/// A gate cache entry's size from the ledger when measured within `fresh`,
/// for `gc plan`; read once per process.
pub(crate) fn fresh_gate_cache_size(path: &Path, fresh: Duration) -> Option<(u64, i64)> {
    static LEDGER: std::sync::OnceLock<Option<Ledger>> = std::sync::OnceLock::new();
    let ledger = LEDGER
        .get_or_init(|| {
            let host_state = crate::host_state::default_host_state_dir()?;
            check::enabled(&host_state).then(|| Ledger::load(&host_state))
        })
        .as_ref()?;
    let now = now_ms();
    for item in ledger
        .items
        .iter()
        .filter(|item| item.class == Class::GateCache && item.measured)
    {
        if now.saturating_sub(item.measured_at_ms)
            > u64::try_from(fresh.as_millis()).unwrap_or(u64::MAX)
        {
            continue;
        }
        let base = item.path();
        if let Ok(relative) = path.strip_prefix(&base)
            && let Some(child) = item
                .children
                .iter()
                .find(|child| Path::new(&child.name) == relative)
        {
            return Some((
                child.bytes,
                i64::try_from(item.measured_at_ms).unwrap_or(i64::MAX),
            ));
        }
    }
    None
}
