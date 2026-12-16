//! What a `Cargo.toml` says that module resolution reads: the package and
//! library names, crate roots, workspace members and dependencies (renames
//! and path dependencies). [`parse_cargo`] is the one reader: the resolver
//! uses its result and [`super::manifest_signature`] compares it, so the two
//! cannot disagree about what counts as a resolution change.

use std::collections::BTreeMap;

use super::{dirname, join, normalize};

/// One dependency as a member declares it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Dep {
    /// `package = "x"`: the crate the key renames.
    pub package: Option<String>,
    /// `workspace = true`: the workspace's entry for the key applies.
    pub workspace: bool,
    /// `path = "../x"`, as a repository path.
    pub path: Option<String>,
}

/// One package of the workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CrateInfo {
    pub dir: String,
    /// The name `use` spells: the `[lib] name` or the package name, with `-`
    /// as `_`.
    pub name: String,
    /// Crate root files, the library first (it may not exist).
    pub roots: Vec<String>,
    /// Dependencies by the name `use` spells (`-` as `_`).
    pub deps: BTreeMap<String, Dep>,
}

/// Everything resolution reads from one manifest.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Manifest {
    pub package: Option<CrateInfo>,
    pub members: Vec<String>,
    pub exclude: Vec<String>,
    /// `[workspace.dependencies]`, by key.
    pub workspace_deps: BTreeMap<String, Dep>,
}

pub(super) fn parse_cargo(path: &str, bytes: &[u8]) -> Result<Manifest, String> {
    let text = std::str::from_utf8(bytes).map_err(|error| error.to_string())?;
    let table: toml::Table = text
        .parse()
        .map_err(|error: toml::de::Error| error.to_string())?;
    let dir = dirname(path).to_string();
    let strings = |value: Option<&toml::Value>| -> Vec<String> {
        value
            .and_then(toml::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|item| item.as_str().map(str::to_string))
            .collect()
    };
    let sub = |table: &toml::Table, key: &str| {
        table
            .get(key)
            .and_then(toml::Value::as_table)
            .cloned()
            .unwrap_or_default()
    };
    let text_of = |table: &toml::Table, key: &str| {
        table
            .get(key)
            .and_then(toml::Value::as_str)
            .map(str::to_string)
    };
    let mut manifest = Manifest::default();
    let workspace = sub(&table, "workspace");
    manifest.members = strings(workspace.get("members"));
    manifest.exclude = strings(workspace.get("exclude"));
    manifest.workspace_deps = deps_of(&sub(&workspace, "dependencies"), &dir);
    let lib = sub(&table, "lib");
    let package = text_of(&sub(&table, "package"), "name");
    let Some(name) = text_of(&lib, "name").or(package) else {
        return Ok(manifest);
    };
    let mut roots = vec![join(
        &dir,
        &text_of(&lib, "path").unwrap_or_else(|| "src/lib.rs".into()),
    )];
    roots.push(join(&dir, "src/main.rs"));
    for bin in table
        .get("bin")
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(path) = bin.as_table().and_then(|bin| text_of(bin, "path")) {
            roots.push(join(&dir, &path));
        }
    }
    let mut sections = vec![table.clone()];
    sections.extend(
        sub(&table, "target")
            .into_iter()
            .filter_map(|(_, value)| value.as_table().cloned()),
    );
    let mut deps = BTreeMap::new();
    for section in sections {
        for kind in ["dependencies", "dev-dependencies", "build-dependencies"] {
            deps.extend(deps_of(&sub(&section, kind), &dir));
        }
    }
    manifest.package = Some(CrateInfo {
        dir,
        name: name.replace('-', "_"),
        roots,
        deps,
    });
    Ok(manifest)
}

/// The entries of one dependency table.
fn deps_of(table: &toml::Table, dir: &str) -> BTreeMap<String, Dep> {
    let mut deps = BTreeMap::new();
    for (key, value) in table {
        let mut dep = Dep::default();
        if let Some(detail) = value.as_table() {
            dep.package = detail
                .get("package")
                .and_then(toml::Value::as_str)
                .map(|package| package.replace('-', "_"));
            dep.workspace = detail.get("workspace").and_then(toml::Value::as_bool) == Some(true);
            dep.path = detail
                .get("path")
                .and_then(toml::Value::as_str)
                .and_then(|path| normalize(&join(dir, path)));
        }
        deps.insert(key.replace('-', "_"), dep);
    }
    deps
}
