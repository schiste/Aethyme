//! Describing and naming gate owner locks.

use super::*;

pub(super) const OWNER_LOCK_POLL: Duration = Duration::from_millis(250);

/// Hold one owner lock of `main_root` with the holder line this binary
/// writes for `worker` running in `checkout`, until the returned guard drops.
#[cfg(test)]
pub(crate) fn hold_gate_owner_lock_for_tests(
    main_root: &Path,
    gate_name: &str,
    worker: &str,
    checkout: Option<&Path>,
) -> Box<dyn std::any::Any> {
    struct Quiet;
    impl GateProgressSink for Quiet {
        fn report(&self, _line: &str) {}
    }
    Box::new(
        GateOwnerLocks::acquire(
            &running_dir(main_root).join("owners"),
            gate_name,
            &[],
            &gate_owner_holder_record(worker, 1, checkout),
            Duration::from_secs(60),
            &Quiet,
            (main_root, None),
        )
        .expect("take a test owner lock"),
    )
}

/// Who an owner lock file says holds it: `session 812 for 3m10s`.
pub(super) fn describe_owner_lock_holder(path: &Path) -> String {
    describe_owner_lock_holder_text(&std::fs::read_to_string(path).unwrap_or_default())
}

pub(super) fn describe_owner_lock_holder_text(text: &str) -> String {
    let text = text.trim();
    if text.is_empty() {
        return "another gate run".into();
    }
    let mut fields = text.split_whitespace();
    let worker = fields.next().unwrap_or_default();
    let since_ms = fields
        .find_map(|field| field.strip_prefix("since="))
        .and_then(|value| value.parse::<i64>().ok());
    let who = match worker
        .strip_prefix('s')
        .and_then(|id| id.parse::<i64>().ok())
    {
        Some(session) => format!("session {session}"),
        None => match worker.strip_prefix('p') {
            Some(pid) => format!("process {pid}"),
            None => worker.to_string(),
        },
    };
    match since_ms {
        Some(since) => format!(
            "{who} for {}",
            crate::submit_progress::duration_label(crate::clock::epoch_ms() - since)
        ),
        None => who,
    }
}

pub(super) fn gate_owner_lock_paths(
    owner_dir: &Path,
    gate_name: &str,
    owner_paths: &[String],
) -> Vec<PathBuf> {
    gate_owner_scope(owner_paths)
        .into_iter()
        .map(|scope| {
            let name = format!(
                "{}-{}-{:016x}.lock",
                lock_segment(gate_name),
                lock_segment(&scope),
                stable_hash(gate_name, &scope)
            );
            owner_dir.join(name)
        })
        .collect()
}
