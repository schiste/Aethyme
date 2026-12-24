//! Gathering the changes of a push.

use super::*;

/// Read the map and the Git facts about the push side by side. The reads are
/// independent: decoding `imports.bin`; the tracking ref, then the merge base
/// and the agent's own diff; how far the map trails; the diff from the map's
/// commit to HEAD; and the Git readers the overlay will need, which are
/// started now so their start-up overlaps the rest. Each thread carries the
/// command's span recorder (the recorder is per thread); none of them sets a
/// Git deadline, as the worker itself does not.
pub(super) fn gather(
    locator: main_graph::Locator,
    main_root: &Path,
    head: &str,
) -> Result<Gathered, String> {
    let main_graph::Locator { repo, root, .. } = locator;
    let graph = MainGraph::resolve_root(&root)
        .map_err(|error| format!("cannot read the main import map: {error}"))?
        .ok_or_else(|| "no main import map has been built yet".to_string())?;
    let graph_commit = graph.meta.commit.clone();
    let recorder = phase_telemetry::active();
    let (graph_ref, commit, repo_ref, recorder_ref) =
        (&graph, graph_commit.as_str(), &repo, &recorder);
    // The readers are spawned here, one after the other and before any other
    // thread starts a process. A child spawned while another thread is between
    // `pipe()` and setting close-on-exec (not atomic on macOS) inherits that
    // pipe's write end, and a long-lived reader holding it open makes the
    // other child's output never end: measured as a 30 s hang in 2 of 450
    // replays under load 40-50 when the readers started on their own thread.
    let readers = if graph_commit == head {
        None
    } else {
        let _span = phase_telemetry::span("push_related_readers_spawn");
        OverlayReaders::spawn(main_root).ok()
    };
    let (map, tracking, own, behind, raw) = std::thread::scope(|scope| {
        let decode = scope.spawn(move || {
            let _installed = recorder_ref.clone().map(phase_telemetry::install);
            graph_ref.import_map()
        });
        let chain = scope.spawn(move || {
            let _installed = recorder_ref.clone().map(phase_telemetry::install);
            let tracking = main_graph::tracking(repo_ref);
            let behind = tracking.as_ref().map(|(_, tracked)| {
                let tracked = tracked.clone();
                scope.spawn(move || {
                    let _installed = recorder_ref.clone().map(phase_telemetry::install);
                    main_graph::commits_behind(repo_ref, commit, &tracked)
                })
            });
            let base_ref = tracking
                .as_ref()
                .map_or_else(|| commit.to_string(), |(_, tracked)| tracked.clone());
            let base = {
                let _span = phase_telemetry::span("push_related_merge_base");
                merge_base(main_root, &base_ref, head).unwrap_or_else(|| commit.to_string())
            };
            let own = {
                let _span = phase_telemetry::span("push_related_overlay_diff");
                diff_name_status(main_root, &base, head)
            };
            let behind = behind.and_then(|handle| handle.join().ok()).flatten();
            (tracking, own, behind)
        });
        let raw = scope.spawn(move || {
            let _installed = recorder_ref.clone().map(phase_telemetry::install);
            if commit == head {
                return Ok(Vec::new());
            }
            let _span = phase_telemetry::span("push_related_overlay_raw");
            diff_raw(main_root, commit, head)
        });
        let panicked = |name: &str| format!("the {name} worker panicked");
        let map = decode.join().map_err(|_| panicked("map"))?;
        let (tracking, own, behind) = chain.join().map_err(|_| panicked("diff"))?;
        let raw = raw.join().map_err(|_| panicked("overlay diff"))?;
        Ok::<_, String>((map, tracking, own, behind, raw))
    })?;
    let map = map.map_err(|error| format!("cannot read the main import map: {error}"))?;
    MainGraph::touch_last_used(&root);
    let (tracking_ref, tracking_commit) = match tracking {
        Some((name, commit)) => (Some(name), Some(commit)),
        None => (None, None),
    };
    Ok(Gathered {
        loaded: LoadedMainGraph {
            graph,
            map,
            tracking_ref,
            tracking_commit,
            commits_behind: behind,
            repo,
            root,
        },
        changed: own?,
        raw: raw?,
        readers,
    })
}
