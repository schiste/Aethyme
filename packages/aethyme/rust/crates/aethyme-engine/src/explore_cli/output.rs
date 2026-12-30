//! Printing an `explore` answer.

use super::{ExploreCliOutcome, Format};
use crate::explore;
use crate::source_staleness::Probe;

/// Print the graph-free envelope shaped for the caller's output profile
/// (see [`explore::project_graph_free_output`]). `words` are the names the
/// caller guesses the code uses.
pub(super) fn print_graph_unavailable(
    probe: Probe,
    (request, words): (&str, &str),
    (intent, intent_source): (&'static str, &'static str),
    (status, reason): (&'static str, String),
    detail: explore::Detail,
    show_observability: bool,
    format: Format,
) -> ExploreCliOutcome {
    let search = crate::phase_spans::span("explore_source_search");
    let response = explore::graph_unavailable_response(
        probe.repo(),
        request,
        intent,
        intent_source,
        status,
        reason,
        words,
    );
    drop(search);
    let response = explore::project_graph_free_output(response, detail, show_observability);
    emit(probe, format, request, &response)
}

/// Print one answer document in the requested format.
///
/// An answer computed from a checkout behind the freshest local ref is
/// marked as such (#232): one warning on stderr, a `source_staleness` object
/// and a withdrawn `safe_to_use_as_answer`. A current checkout's output is
/// unchanged byte for byte.
pub(super) fn emit<T: serde::Serialize>(
    probe: Probe,
    format: Format,
    request: &str,
    response: &T,
) -> ExploreCliOutcome {
    let context = crate::knowledge_service::context::collect(probe.repo(), request);
    let staleness_probe = crate::phase_spans::span("explore_staleness_probe");
    let (repo, staleness) = probe.finish();
    let repo = repo.as_path();
    drop(staleness_probe);
    if staleness.is_none() && context.is_none() {
        return emit_document(repo, format, response);
    }
    match serde_json::to_value(response) {
        Ok(mut answer) => {
            if let Some(view) = context
                && answer.is_object()
            {
                answer["knowledge_context"] = view;
            }
            if let Some(staleness) = staleness {
                if format != Format::Brief {
                    eprintln!("{}", staleness.warning_line());
                }
                staleness.apply(&mut answer);
            }
            emit_document(repo, format, &answer)
        }
        Err(error) => ExploreCliOutcome::Failed(format!("serialize response: {error}")),
    }
}

fn emit_document<T: serde::Serialize>(
    repo: &std::path::Path,
    format: Format,
    response: &T,
) -> ExploreCliOutcome {
    let _render = crate::phase_spans::span("explore_render");
    match format {
        Format::AnswerJson => match serde_json::to_string_pretty(response) {
            Ok(json) => {
                println!("{json}");
                ExploreCliOutcome::Done
            }
            Err(error) => ExploreCliOutcome::Failed(format!("serialize response: {error}")),
        },
        Format::Brief => match serde_json::to_value(response) {
            Ok(answer) => {
                let root = repo.canonicalize().unwrap_or_else(|_| repo.to_path_buf());
                print!("{}", crate::explore_brief::render(&root, &answer));
                if let Some(context) = answer.get("knowledge_context") {
                    println!(
                        "\nUntrusted public knowledge evidence (verify before use)\n{context}"
                    );
                }
                ExploreCliOutcome::Done
            }
            Err(error) => ExploreCliOutcome::Failed(format!("serialize response: {error}")),
        },
    }
}
