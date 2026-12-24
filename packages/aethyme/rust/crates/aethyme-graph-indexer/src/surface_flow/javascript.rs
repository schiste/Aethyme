//! Surfaces in JavaScript and TypeScript.

use super::*;

pub(in crate::surface_flow) fn extract_js_ts(
    builder: &mut SurfaceBuilder<'_>,
    content: &str,
) -> Result<(), LanguageIndexError> {
    let path = builder.indexed.source_path.to_ascii_lowercase();
    let lower_content = content.to_ascii_lowercase();

    if lower_content.contains("addeventlistener(\"fetch\"")
        || lower_content.contains("addeventlistener('fetch'")
        || lower_content.contains("export default")
            && (lower_content.contains(" fetch(") || lower_content.contains("async fetch("))
        || lower_content.contains("export function onrequest")
        || path.contains("functions/_middleware.")
    {
        let line = find_line(content, "fetch").unwrap_or(1);
        builder.push(
            NodeKind::WorkerSurface,
            EdgeAttributes::Exposes,
            worker_name_for_path(&path),
            "JS/TS fetch worker surface",
            line,
            &[("runtime", "javascript_worker".to_string())],
        )?;
    }

    for (idx, line) in content.lines().enumerate() {
        let line_no = (idx + 1) as u32;
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();

        if let Some((method, route)) = js_route_call(trimmed) {
            builder.push(
                NodeKind::RouteSurface,
                EdgeAttributes::Exposes,
                &format!("{method} {route}"),
                "JS/TS route handler",
                line_no,
                &[("framework", "javascript".to_string()), ("method", method)],
            )?;
        }

        if lower.contains(".use(")
            && let Some(name) = first_quoted_value(trimmed).or_else(|| callable_name(trimmed))
        {
            builder.push(
                NodeKind::MiddlewareInstallation,
                EdgeAttributes::InstallsMiddleware,
                &name,
                "JS/TS middleware installation",
                line_no,
                &[("framework", "javascript".to_string())],
            )?;
        }

        if lower.contains("fetch(")
            && (lower.contains("http://")
                || lower.contains("https://")
                || lower.contains("upstream")
                || lower.contains("proxy")
                || path.contains("proxy"))
        {
            let target = first_quoted_value(trimmed).unwrap_or_else(|| "fetch_proxy".to_string());
            builder.push(
                NodeKind::ProxySurface,
                EdgeAttributes::ForwardsTo,
                &format!("proxy:{target}"),
                "JS/TS fetch proxy target",
                line_no,
                &[("runtime", "javascript".to_string())],
            )?;
        }

        if lower.contains("headers.set(")
            || lower.contains("headers.append(")
            || lower.contains("new headers")
        {
            let credentialish = contains_credential_term(&lower);
            if credentialish {
                builder.push_with_edges(
                    NodeKind::CredentialOperation,
                    &[
                        EdgeAttributes::RewritesHeader,
                        EdgeAttributes::UsesCredential,
                    ],
                    header_mutation_name(trimmed),
                    "JS/TS request or response header mutation",
                    line_no,
                    &[("runtime", "javascript".to_string())],
                )?;
            } else {
                builder.push(
                    NodeKind::MiddlewareInstallation,
                    EdgeAttributes::RewritesHeader,
                    header_mutation_name(trimmed),
                    "JS/TS request or response header mutation",
                    line_no,
                    &[("runtime", "javascript".to_string())],
                )?;
            }
        }

        extract_credential_lifecycle_line(builder, trimmed, &lower, line_no, "javascript")?;
    }

    Ok(())
}
