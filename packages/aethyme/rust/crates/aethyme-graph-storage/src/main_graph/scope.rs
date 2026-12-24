//! Configuration files that govern a whole directory.

use super::{FileClass, ImportQuery, Lang, ScopeWide};

/// Kind and ecosystem of a configuration file that governs a directory.
pub fn scope_wide_kind(path: &str) -> Option<(&'static str, &'static str)> {
    let name = path.rsplit('/').next().unwrap_or(path);
    const JS: &str = "javascript";
    const PY: &str = "python";
    match name {
        "package.json" => return Some(("package_manifest", JS)),
        "package-lock.json"
        | "npm-shrinkwrap.json"
        | "pnpm-lock.yaml"
        | "yarn.lock"
        | "bun.lock" => return Some(("lockfile", JS)),
        "uv.lock" | "poetry.lock" | "Pipfile.lock" => return Some(("lockfile", PY)),
        "pyproject.toml" | "setup.cfg" | "pytest.ini" | "tox.ini" | "conftest.py" => {
            return Some(("python_test_config", PY));
        }
        "setup.py" => return Some(("python_dependencies", PY)),
        _ => {}
    }
    if name.starts_with("requirements") && name.ends_with(".txt") {
        return Some(("python_dependencies", PY));
    }
    if (name.starts_with("tsconfig") || name.starts_with("jsconfig")) && name.ends_with(".json") {
        return Some(("ts_config", JS));
    }
    if name.starts_with(".babelrc") || name.starts_with(".mocharc") {
        return Some(("build_or_test_config", JS));
    }
    const TOOLS: [&str; 13] = [
        "vite",
        "vitest",
        "jest",
        "babel",
        "webpack",
        "rollup",
        "rspack",
        "playwright",
        "cypress",
        "karma",
        "esbuild",
        "tsup",
        "mocha",
    ];
    let (tool, rest) = name.split_once('.')?;
    if !TOOLS.contains(&tool) {
        return None;
    }
    // `vitest.config.ts`, `vitest.admin.config.mjs`, `vitest.workspace.ts`.
    let stem = rest.rsplit_once('.').map_or(rest, |(stem, _)| stem);
    let configuration = stem == "config"
        || stem == "workspace"
        || stem.ends_with(".config")
        || stem.ends_with(".workspace");
    configuration.then_some(("build_or_test_config", JS))
}

impl<'a> ImportQuery<'a> {
    /// The directory a configuration file governs, with how many tests of its
    /// ecosystem live there. `None` for any other file.
    pub fn scope_wide(&self, path: &str) -> Option<ScopeWide> {
        let (kind, ecosystem) = scope_wide_kind(path)?;
        let scope = path.rsplit_once('/').map_or("", |(directory, _)| directory);
        let prefix = format!("{scope}/");
        let wanted = if ecosystem == "python" {
            Lang::Python
        } else {
            // TypeScript and JavaScript tests are governed alike.
            Lang::JavaScript
        };
        let tests_in_scope = self
            .map
            .files
            .iter()
            .filter(|file| file.class == FileClass::Test)
            .filter(|file| {
                (file.lang == wanted
                    || (wanted == Lang::JavaScript && file.lang == Lang::TypeScript))
                    && (scope.is_empty() || file.path.starts_with(&prefix))
            })
            .count();
        Some(ScopeWide {
            file: path.to_string(),
            scope: if scope.is_empty() {
                ".".into()
            } else {
                scope.into()
            },
            kind: kind.into(),
            ecosystem: ecosystem.into(),
            tests_in_scope,
        })
    }
}
