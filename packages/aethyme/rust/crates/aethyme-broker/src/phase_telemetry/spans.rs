//! Opening timed spans.

use super::*;

/// Time the enclosing scope as `name`. Free when no command is recording.
pub(crate) fn span(name: &'static str) -> Span {
    let started = Instant::now();
    let open = ACTIVE.with(|active| {
        let recorder = active.borrow().clone()?;
        let (id, thread_id, parent_span_id, bucket) = {
            let mut accumulated = recorder.0.lock().ok()?;
            let id = accumulated.next_open;
            accumulated.next_open += 1;
            let latency_enabled = accumulated.latency_enabled;
            let thread_id = accumulated
                .latency_enabled
                .then(|| accumulated.thread_key(std::thread::current().id()));
            let bucket = if latency_enabled {
                crate::latency_attribution::Bucket::for_operation(name)
            } else {
                crate::latency_attribution::Bucket::BrokerService
            };
            let parent_span_id = thread_id
                .and_then(|thread_id| accumulated.parent_for_thread(thread_id))
                .or(recorder.1);
            accumulated.open.insert(
                id,
                OpenSpanState {
                    name,
                    started,
                    thread_id,
                    parent_span_id,
                    bucket,
                },
            );
            (id, thread_id, parent_span_id, bucket)
        };
        Some((recorder, id, thread_id, parent_span_id, bucket))
    });
    let span_id = open.as_ref().map(|(_, id, _, _, _)| *id);
    let thread_id = open.as_ref().and_then(|(_, _, thread_id, _, _)| *thread_id);
    let parent_span_id = open.as_ref().and_then(|(_, _, _, parent, _)| *parent);
    let bucket = open.as_ref().map_or(
        crate::latency_attribution::Bucket::BrokerService,
        |(_, _, _, _, bucket)| *bucket,
    );
    Span {
        name,
        started,
        open: open.map(|(recorder, id, _, _, _)| (recorder, id)),
        git_subcommand: None,
        git_call: None,
        span_id,
        thread_id,
        parent_span_id,
        bucket,
    }
}

/// The span name for a child process: Git is by far the most frequent child
/// and the one whose cost depends on the repository, so it is told apart.
pub(crate) fn subprocess_span(command: &std::process::Command) -> Span {
    let program = command.get_program().to_string_lossy();
    let git = std::path::Path::new(command.get_program())
        .file_stem()
        .is_some_and(|stem| stem == "git");
    let mut span = span(if git {
        "subprocess_git"
    } else {
        "subprocess_other"
    });
    let args = git.then(|| {
        command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
    });
    let git_subcommand = args.as_ref().map(|args| {
        let words = args.iter().map(String::as_str).collect::<Vec<_>>();
        let name = crate::git::git_subcommand_key(&words);
        if span.open.is_some() {
            span.git_call = Some(git_calls::key(&words, name));
        }
        name
    });
    span.git_subcommand = git_subcommand;
    if span.thread_id.is_some() {
        let args = args.unwrap_or_else(|| {
            command
                .get_args()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect()
        });
        span.bucket =
            crate::latency_attribution::child_process_bucket(&program, git_subcommand, &args);
    }
    if span.thread_id.is_some()
        && let Some((recorder, id)) = &span.open
        && let Ok(mut accumulated) = recorder.0.lock()
        && let Some(open) = accumulated.open.get_mut(id)
    {
        open.bucket = span.bucket;
    }
    span
}

/// Direct probes which do not pass through the bounded-output runner.
pub(crate) fn measured_output(
    command: &mut std::process::Command,
) -> std::io::Result<std::process::Output> {
    let _span = subprocess_span(command);
    command.output()
}
