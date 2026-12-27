//! Behaviour tests.

use super::*;

pub(in crate::surface_flow) fn extract_behavior_tests(
    builder: &mut SurfaceBuilder<'_>,
    content: &str,
) -> Result<(), LanguageIndexError> {
    let lower_content = content.to_ascii_lowercase();
    if !contains_credential_term(&lower_content)
        && !lower_content.contains("auth")
        && !lower_content.contains("route")
        && !lower_content.contains("login")
    {
        return Ok(());
    }

    let mut emitted = false;
    for (idx, line) in content.lines().enumerate() {
        let line_no = (idx + 1) as u32;
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("def test_")
            || lower.starts_with("async def test_")
            || lower.starts_with("it(")
            || lower.starts_with("test(")
            || lower.starts_with("describe(")
        {
            builder.push_with_edges(
                NodeKind::BehaviorTestSurface,
                &[
                    EdgeAttributes::TestedBy,
                    EdgeAttributes::ValidatesCredential,
                ],
                &test_name(trimmed),
                "Route/auth behavior test",
                line_no,
                &[("test_path", builder.indexed.source_path.to_string())],
            )?;
            emitted = true;
        }
    }

    if !emitted {
        builder.push_with_edges(
            NodeKind::BehaviorTestSurface,
            &[
                EdgeAttributes::TestedBy,
                EdgeAttributes::ValidatesCredential,
            ],
            "auth behavior coverage",
            "Route/auth behavior test",
            1,
            &[("test_path", builder.indexed.source_path.to_string())],
        )?;
    }
    Ok(())
}

pub(in crate::surface_flow) fn is_test_path(path: &str) -> bool {
    path.contains("/test")
        || path.contains("/tests")
        || path.contains(".test.")
        || path.contains(".spec.")
        || path.ends_with("_test.py")
        || path.starts_with("test_")
}

fn test_name(line: &str) -> String {
    if let Some(value) = first_quoted_value(line) {
        return compact_name(&value);
    }
    line.split(['(', ':'])
        .next()
        .map(|value| {
            compact_name(
                value
                    .trim_start_matches("async ")
                    .trim_start_matches("def ")
                    .trim(),
            )
        })
        .unwrap_or_else(|| "auth behavior test".to_string())
}
