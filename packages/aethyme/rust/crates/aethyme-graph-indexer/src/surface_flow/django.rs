//! Django surfaces in Python.

use super::*;

pub(in crate::surface_flow) fn extract_python_django(
    builder: &mut SurfaceBuilder<'_>,
    content: &str,
) -> Result<(), LanguageIndexError> {
    let path = builder.indexed.source_path.to_ascii_lowercase();
    let mut in_middleware = false;
    let mut in_drf_auth = false;
    let mut in_drf_permission = false;

    for (idx, line) in content.lines().enumerate() {
        let line_no = (idx + 1) as u32;
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();

        if path.ends_with("urls.py")
            && (lower.contains("path(") || lower.contains("re_path(") || lower.contains("url("))
            && let Some(pattern) = first_quoted_value(trimmed)
        {
            builder.push(
                NodeKind::RouteSurface,
                EdgeAttributes::Exposes,
                &format!("route:{pattern}"),
                "Django URL route",
                line_no,
                &[("framework", "django".to_string()), ("pattern", pattern)],
            )?;
        }

        if lower.contains("middleware") && lower.contains('[') {
            in_middleware = true;
        }
        if lower.contains("default_authentication_classes") && lower.contains('[') {
            in_drf_auth = true;
        }
        if lower.contains("default_permission_classes") && lower.contains('[') {
            in_drf_permission = true;
        }

        if in_middleware {
            for value in quoted_values(trimmed) {
                if value.to_ascii_lowercase().contains("middleware") {
                    builder.push(
                        NodeKind::MiddlewareInstallation,
                        EdgeAttributes::InstallsMiddleware,
                        &value,
                        "Django middleware installation",
                        line_no,
                        &[("framework", "django".to_string())],
                    )?;
                }
            }
            if lower.contains(']') {
                in_middleware = false;
            }
        }

        if in_drf_auth || in_drf_permission {
            for value in quoted_values(trimmed) {
                if value.starts_with("DEFAULT_") {
                    continue;
                }
                let (detail, edge, role) = if in_drf_auth {
                    (
                        "DRF authentication class",
                        EdgeAttributes::ValidatesCredential,
                        "drf_authentication_class",
                    )
                } else {
                    (
                        "DRF permission class",
                        EdgeAttributes::Authorizes,
                        "drf_permission_class",
                    )
                };
                builder.push(
                    NodeKind::MiddlewareInstallation,
                    edge,
                    &value,
                    detail,
                    line_no,
                    &[
                        ("framework", "django_rest_framework".to_string()),
                        ("role", role.to_string()),
                    ],
                )?;
            }
            if lower.contains(']') {
                in_drf_auth = false;
                in_drf_permission = false;
            }
        }

        if trimmed.starts_with('@') && is_auth_decorator(&lower) {
            let decorator = trimmed
                .trim_start_matches('@')
                .split(['(', ' '])
                .next()
                .unwrap_or(trimmed);
            builder.push(
                NodeKind::CredentialOperation,
                EdgeAttributes::Authorizes,
                &format!("decorator:{decorator}"),
                "Python auth decorator",
                line_no,
                &[("framework", "python".to_string())],
            )?;
        }

        extract_credential_lifecycle_line(builder, trimmed, &lower, line_no, "python")?;
    }

    Ok(())
}
