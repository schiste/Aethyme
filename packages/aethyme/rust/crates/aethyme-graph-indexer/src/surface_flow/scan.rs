//! Which files are scanned, and scanning one.

use super::*;

pub fn should_scan(indexed: &IndexedFile) -> bool {
    let path = indexed.source_path.to_ascii_lowercase();
    matches!(
        indexed.language.as_ref(),
        "python" | "javascript" | "typescript" | "json" | "yaml" | "toml" | "dockerfile"
    ) || is_test_path(&path)
        || is_deployment_config_path(&path)
        || path.ends_with("settings.py")
        || path.ends_with("urls.py")
        || path.contains("middleware")
        || path.contains("worker")
        || path.contains("proxy")
}

pub fn index_file(
    ctx: &IndexerContext,
    indexed: &IndexedFile,
    content: &str,
) -> Result<LanguageIndexResult, LanguageIndexError> {
    let mut builder = SurfaceBuilder::new(ctx, indexed);
    let lower_path = indexed.source_path.to_ascii_lowercase();

    if indexed.language.as_ref() == "python" {
        extract_python_django(&mut builder, content)?;
    }
    if matches!(indexed.language.as_ref(), "javascript" | "typescript") {
        extract_js_ts(&mut builder, content)?;
    }
    if is_deployment_config_path(&lower_path)
        || matches!(
            indexed.language.as_ref(),
            "json" | "yaml" | "toml" | "dockerfile"
        )
    {
        extract_config_iac(&mut builder, content)?;
    }
    if is_test_path(&lower_path) {
        extract_behavior_tests(&mut builder, content)?;
    }

    Ok(builder.finish())
}
