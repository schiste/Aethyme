//! A submit or a gate refused the work: add the records governing the changed
//! paths or that gate, on stderr. The verdict, its output and the exit code
//! are settled and printed before anything here runs.
use super::*;
use std::cell::RefCell;
use std::io::Write;

thread_local! {
    /// The session being checked by this command and its failed gates.
    static CHECKED: RefCell<Option<(i64, Vec<String>)>> = const { RefCell::new(None) };
}

/// A command is checking this session's work.
pub(crate) fn checking(session: i64) {
    CHECKED.set(Some((session, Vec::new())));
}

/// Gates that judged the work and failed it. A host fault is not a verdict.
pub(crate) fn failed<'a>(outcomes: impl IntoIterator<Item = &'a crate::GateRunOutcome>) {
    let failed = outcomes
        .into_iter()
        .filter(|outcome| outcome.status == crate::GateStatus::Fail && !outcome.is_host_fault())
        .map(|outcome| outcome.gate.clone());
    CHECKED.with_borrow_mut(|checked| {
        if let Some((_, gates)) = checked {
            gates.extend(failed);
        }
    });
}

/// Called once per command, with its final exit code.
pub(crate) fn explain(code: u8) {
    let Some((session, gates)) = CHECKED.take() else {
        return;
    };
    let refused = matches!(
        code,
        crate::exit_status::REFUSED | crate::exit_status::VERIFICATION_FAILED
    );
    if !refused && gates.is_empty() {
        return;
    }
    if let Some(text) = records(session, &gates) {
        // The last line stays the refusal's, for a caller that reads only that.
        let note = "This is context only. The refusal above stands.";
        let written = writeln!(std::io::stderr(), "{text}\n{note}").is_ok();
        settle(written);
    }
}

fn records(session: i64, gates: &[String]) -> Option<String> {
    let _span = crate::phase_telemetry::span("knowledge_refusal");
    let broker = Broker::open_snapshot(&std::env::current_dir().ok()?).ok()?;
    let main = broker.main_root();
    if !paths::on(main) || !paths::confirm(main) {
        return None;
    }
    let session = broker.store_ref().session(session).ok()?;
    let worktree = Path::new(&session.worktree_path);
    let index = paths::index(main, session.id, worktree)?;
    if session.status.is_closed() || index["governs"].as_object()?.is_empty() {
        return None;
    }
    let base = session
        .diff_base
        .as_deref()
        .or(session.adoption_base.as_deref());
    let changed = base.and_then(|base| {
        let repo = crate::GitRepo::discover(worktree).ok()?;
        repo.changed_files(base).ok()
    });
    let records = paths::governing(&index, &changed.unwrap_or_default(), gates);
    if records.is_empty() {
        return None;
    }
    let moment = Moment {
        name: "refusal",
        main,
        session: &session,
        agent: &agent::from_environment(),
        current_only: true,
    };
    tell(&moment, Ask::Records(&records))
}
