//! `--with-graph` enrollment.

use super::*;

pub(super) fn graph_repository(repo: &Path, explicit: Option<&str>) -> Result<String, String> {
    if let Some(repository) = explicit {
        return validate_graph_repository(repository);
    }
    let git = aethyme_broker::GitRepo::discover(repo).map_err(|error| error.to_string())?;
    let target = git.resolve_remote_target("origin", None).map_err(|error| {
        format!(
            "cannot derive graph repository identity from origin: {error}; pass --graph-repository <owner/name>"
        )
    })?;
    validate_graph_repository(&target.display_slug)
}

fn validate_graph_repository(value: &str) -> Result<String, String> {
    let value = value.trim().trim_end_matches(".git");
    let valid = value.split('/').count() >= 2
        && !value.starts_with('/')
        && !value.ends_with('/')
        && !value.contains(':')
        && !value.chars().any(char::is_whitespace);
    if !valid {
        return Err(format!(
            "invalid graph repository {value:?}; expected a credential-free owner/name slug"
        ));
    }
    Ok(value.to_string())
}

pub(super) fn enroll_graph(repo: &Path, repository: &str) -> Result<(), String> {
    use toml_edit::{DocumentMut, Item, Table, value};

    use aethyme_broker::config_source;
    let config_path =
        config_source::config_path_or_default(&repo.join(config_source::CONFIG_DIR), "config")
            .map_err(|error| error.to_string())?;
    if config_source::ConfigFormat::from_path(&config_path)
        == Some(config_source::ConfigFormat::Yaml)
    {
        // Comment-preserving YAML edits are not reliable, so YAML is never
        // rewritten (#1223): print the exact patch and refuse.
        return Err(format!(
            "manual_yaml_edit_required: {} is YAML, which aethyme does not rewrite. \
             Add this, commit it, and rerun:\n\ngraph:\n  authority: committed_fragments\n  \
             repository: {repository}\n",
            config_path.display()
        ));
    }
    let text = std::fs::read_to_string(&config_path)
        .map_err(|error| format!("read {}: {error}", config_path.display()))?;
    let mut document = text
        .parse::<DocumentMut>()
        .map_err(|error| format!("parse {}: {error}", config_path.display()))?;
    if document.get("graph").is_none() {
        document["graph"] = Item::Table(Table::new());
    }
    let graph = document["graph"]
        .as_table_mut()
        .ok_or("[graph] in .aethyme/config.toml must be a TOML table")?;
    graph["authority"] = value("committed_fragments");
    graph["repository"] = value(repository);
    std::fs::write(&config_path, document.to_string())
        .map_err(|error| format!("write {}: {error}", config_path.display()))?;

    let version_path = repo.join(".aethyme/engine-version");
    std::fs::write(&version_path, format!("{}\n", env!("CARGO_PKG_VERSION")))
        .map_err(|error| format!("write {}: {error}", version_path.display()))?;
    println!("enabled   graph authority for {repository}");
    println!("deferred  graph generation until enrollment is reviewed and committed");
    println!(
        "Next graph step: commit the deployment, then run `aethyme graph refresh plan --repo . --diff`."
    );
    Ok(())
}
