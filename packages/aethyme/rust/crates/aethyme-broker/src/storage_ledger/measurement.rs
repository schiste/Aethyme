//! Measuring one entry and its children.

use super::*;

/// Measure (or count) one item until `deadline`; `true` when it finished.
pub fn measure_item(item: &mut Item, deadline: Instant, beat: &mut dyn FnMut()) -> bool {
    let path = item.path();
    // A symbolic link entry is never walked, removed or counted into.
    let Ok(top) = fs::symlink_metadata(&path) else {
        return true;
    };
    if top.file_type().is_symlink() {
        item.measured = false;
        item.measured_at_ms = now_ms();
        return true;
    }
    if let Policy::ReportOnly(_) = entry_policy(item.class, &item.name) {
        // Counted from its directory entries only, never walked.
        item.entries = fs::read_dir(&path)
            .map(|entries| {
                entries
                    .take(usize::try_from(COUNT_LIMIT).unwrap_or(usize::MAX))
                    .count() as u64
            })
            .unwrap_or(1);
        item.measured = false;
        item.measured_at_ms = now_ms();
        return true;
    }
    let root_device = device(&top);
    let child_level = !matches!(
        entry_policy(item.class, &item.name),
        Policy::ExpireEntry { .. }
    );
    let mut walk = item.walk.take().unwrap_or_else(|| {
        if child_level {
            Walk {
                children_left: child_names(item.class, &path).into_iter().rev().collect(),
                ..Walk::default()
            }
        } else {
            Walk {
                current: Some(String::new()),
                pending: vec![path.clone()],
                ..Walk::default()
            }
        }
    });
    loop {
        if walk.current.is_none() {
            let Some(next) = walk.children_left.pop() else {
                break;
            };
            let target = next.strip_prefix(FOREIGN_CHILD).unwrap_or(&next);
            walk.pending = vec![path.join(target)];
            walk.usage = Usage::default();
            walk.current = Some(next);
        }
        if !walk_until(
            &mut walk.pending,
            &mut walk.usage,
            root_device,
            deadline,
            BEAT_EVERY,
            beat,
        ) {
            item.walk = Some(walk);
            return false;
        }
        let name = walk.current.take().unwrap_or_default();
        if name.starts_with(FOREIGN_CHILD) {
            walk.foreign_bytes = walk.foreign_bytes.saturating_add(walk.usage.bytes);
        } else if child_level {
            let child_path = path.join(&name);
            walk.done
                .push(child_record(item.class, &child_path, name, &walk.usage));
        } else {
            item.bytes = walk.usage.bytes;
            item.entries = walk.usage.entries;
            item.oldest_ms = walk.usage.oldest_ms;
            item.newest_ms = walk.usage.newest_ms;
        }
        if Instant::now() >= deadline && !walk.children_left.is_empty() {
            item.walk = Some(walk);
            return false;
        }
    }
    if child_level {
        item.children = walk.done;
        item.foreign_bytes = walk.foreign_bytes;
        set_child_totals(item);
    }
    item.measured = true;
    item.measured_at_ms = now_ms();
    true
}

/// One child's record once its walk finished with `usage`.
fn child_record(class: Class, child_path: &Path, name: String, usage: &Usage) -> Child {
    let ctime = fs::symlink_metadata(child_path).map_or(0, |metadata| ctime_ms(&metadata));
    let meta = if class == Class::RecoveryArchives {
        archive_meta(child_path)
    } else {
        ArchiveMeta::default()
    };
    let kept = class == Class::RecoveryArchives && keep_marker(child_path).exists();
    Child {
        name,
        bytes: usage.bytes,
        newest_ms: usage.newest_ms,
        ctime_ms: ctime,
        created_ms: meta.created_ms,
        min_retention_ms: meta.min_retention_ms,
        session_id: meta.session_id,
        kept,
    }
}

/// An item evicted child by child: its totals from its children, plus the
/// foreign entries beside them (recovery archives).
pub(crate) fn set_child_totals(item: &mut Item) {
    item.bytes = item
        .children
        .iter()
        .map(|child| child.bytes)
        .sum::<u64>()
        .saturating_add(item.foreign_bytes);
    item.entries = item.children.len() as u64;
    item.newest_ms = item
        .children
        .iter()
        .map(|child| child.newest_ms)
        .max()
        .unwrap_or(0);
    item.oldest_ms = item
        .children
        .iter()
        .map(|child| child.newest_ms)
        .filter(|ms| *ms > 0)
        .min()
        .unwrap_or(0);
}

/// Measure one child of `item` now, whole (no deadline): what a full walk
/// of the item would record for it. `None` when it is missing or is a link.
pub(crate) fn measure_child(item: &Item, name: &str, beat: &mut dyn FnMut()) -> Option<Child> {
    let child_path = item.path().join(name);
    let top = fs::symlink_metadata(item.path()).ok()?;
    let child = fs::symlink_metadata(&child_path).ok()?;
    if child.file_type().is_symlink() || !child.is_dir() {
        return None;
    }
    let mut pending = vec![child_path.clone()];
    let mut usage = Usage::default();
    // A far deadline: the walk always finishes.
    let deadline = Instant::now() + DAY;
    walk_until(
        &mut pending,
        &mut usage,
        device(&top),
        deadline,
        BEAT_EVERY,
        beat,
    );
    Some(child_record(
        item.class,
        &child_path,
        name.to_string(),
        &usage,
    ))
}
