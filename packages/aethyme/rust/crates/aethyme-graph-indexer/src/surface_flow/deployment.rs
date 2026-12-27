//! Surfaces in deployment configuration.

use super::*;

pub(in crate::surface_flow) fn extract_config_iac(
    builder: &mut SurfaceBuilder<'_>,
    content: &str,
) -> Result<(), LanguageIndexError> {
    let path = builder.indexed.source_path.to_ascii_lowercase();
    for (idx, line) in content.lines().enumerate() {
        let line_no = (idx + 1) as u32;
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();

        if looks_like_proxy_config_line(&lower) {
            let name = first_quoted_value(trimmed)
                .or_else(|| config_value_after_separator(trimmed))
                .unwrap_or_else(|| format!("proxy:{}", compact_name(trimmed)));
            builder.push(
                NodeKind::ProxySurface,
                EdgeAttributes::ForwardsTo,
                &name,
                "Deployment proxy or route configuration",
                line_no,
                &[("config_path", path.clone())],
            )?;
        }

        if looks_like_env_auth_setting(trimmed) {
            let key = trimmed
                .split(['=', ':'])
                .next()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .unwrap_or("auth_setting");
            builder.push(
                NodeKind::CredentialOperation,
                EdgeAttributes::UsesCredential,
                &format!("env:{key}"),
                "Environment-driven auth or credential setting",
                line_no,
                &[("config_path", path.clone())],
            )?;
        }
    }
    Ok(())
}

pub(in crate::surface_flow) fn is_deployment_config_path(path: &str) -> bool {
    let file = path.rsplit('/').next().unwrap_or(path);
    file == "vercel.json"
        || file == "wrangler.json"
        || file == "wrangler.jsonc"
        || file == "netlify.toml"
        || file == "render.yaml"
        || file == "render.yml"
        || path.contains("/deploy/")
        || path.contains("/deployment/")
        || path.contains("/infra/")
        || path.contains("/k8s/")
        || path.contains("/helm/")
}

fn looks_like_proxy_config_line(lower: &str) -> bool {
    (lower.contains("route") || lower.contains("routes") || lower.contains("rewrite"))
        && (lower.contains('/') || lower.contains("http"))
        || lower.contains("proxy")
        || lower.contains("target")
        || lower.contains("destination")
        || lower.contains("upstream")
        || lower.starts_with("to =")
        || lower.starts_with("to:")
        || lower.starts_with("from =")
        || lower.starts_with("from:")
}

fn looks_like_env_auth_setting(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.starts_with('#') || trimmed.starts_with("//") {
        return false;
    }
    let key = trimmed
        .split(['=', ':'])
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    !key.is_empty()
        && (key.contains("auth")
            || key.contains("token")
            || key.contains("jwt")
            || key.contains("oidc")
            || key.contains("secret")
            || key.contains("credential"))
}
