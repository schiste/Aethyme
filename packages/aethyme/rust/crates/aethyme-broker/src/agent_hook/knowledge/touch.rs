//! First touch: an agent edits or claims a path that a record governs. The
//! session comes from the path, so an agent in the main checkout and a
//! subagent are told too.
use super::*;
use std::collections::BTreeMap;
use std::path::PathBuf;

/// For an edit, before it happens. Paths are absolute.
pub(crate) fn edit(broker: &Broker, event: &Value, targets: &[PathBuf]) -> Option<String> {
    if targets.is_empty() || event["cancelled"] == true || !paths::on(broker.main_root()) {
        return None;
    }
    let _span = crate::phase_telemetry::span("knowledge_touch");
    let agent = agent::from_event(event);
    let texts = by_session(broker, targets)
        .into_iter()
        .filter_map(|(session, paths)| touched(broker, session, &agent, &paths))
        .collect::<Vec<_>>();
    (!texts.is_empty()).then(|| texts.join("\n"))
}

/// For a claim, after it was granted. Paths are relative to the repository.
pub(crate) fn claim(broker: &Broker, session: i64, claimed: &[String]) -> Option<String> {
    if claimed.is_empty() || !paths::on(broker.main_root()) {
        return None;
    }
    let _span = crate::phase_telemetry::span("knowledge_touch");
    touched(broker, session, &agent::from_environment(), claimed)
}

/// Each path under the deepest open session checkout holding it.
fn by_session(broker: &Broker, targets: &[PathBuf]) -> BTreeMap<i64, Vec<String>> {
    let checkouts = broker
        .store_ref()
        .open_session_worktree_paths()
        .unwrap_or_default();
    let mut found = BTreeMap::<i64, Vec<String>>::new();
    for target in targets {
        // A new file has no canonical form yet, but its folder usually has.
        let real = target.parent().and_then(|parent| {
            let parent = parent.canonicalize().ok()?;
            Some(parent.join(target.file_name()?))
        });
        let owner = [real, Some(target.clone())]
            .into_iter()
            .flatten()
            .find_map(|path| {
                checkouts
                    .iter()
                    .filter_map(|(id, root)| Some((root.len(), *id, path.strip_prefix(root).ok()?)))
                    .max_by_key(|(depth, ..)| *depth)
                    .map(|(_, id, relative)| (id, relative.to_string_lossy().into_owned()))
            });
        if let Some((id, relative)) = owner {
            found.entry(id).or_default().push(relative);
        }
    }
    found
}

fn touched(broker: &Broker, id: i64, agent: &str, paths: &[String]) -> Option<String> {
    let main = broker.main_root();
    let session = broker.store_ref().session(id).ok()?;
    let index = paths::index(main, id, Path::new(&session.worktree_path))?;
    let records = paths::governing(&index, paths, &[]);
    if records.is_empty() {
        crate::phase_telemetry::add("knowledge_touch_ungoverned", std::time::Duration::ZERO);
        return None;
    }
    if session.status.is_closed() || !paths::confirm(main) {
        return None;
    }
    let moment = Moment {
        name: "touch",
        main,
        session: &session,
        agent,
        current_only: false,
    };
    tell(&moment, Ask::Records(&records))
}
