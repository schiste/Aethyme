use super::{
    pyjson, render_status_markdown, RenderedStatusArtifact, Value, STATUS_JSON_PATH,
    STATUS_MARKDOWN_PATH,
};

#[cfg(test)]
std::thread_local! {
    pub(super) static FRESHNESS_CHECKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Both files must describe the snapshot returned to the caller, even if a
/// concurrent command appends telemetry while we publish it.
pub(super) fn render(status: &Value) -> Result<Vec<RenderedStatusArtifact>, String> {
    Ok(vec![
        RenderedStatusArtifact {
            path: STATUS_JSON_PATH,
            bytes: format!("{}\n", pyjson::dumps_indent2(status)).into_bytes(),
        },
        RenderedStatusArtifact {
            path: STATUS_MARKDOWN_PATH,
            bytes: render_status_markdown(status)?.into_bytes(),
        },
    ])
}
