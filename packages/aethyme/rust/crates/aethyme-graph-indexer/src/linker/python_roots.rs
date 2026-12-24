//! Where an absolute Python module name is looked up.

use super::*;

/// Files that make their directory (and its `src`) an import root.
const PROJECT_MARKERS: [&str; 5] = [
    "manage.py",
    "pyproject.toml",
    "setup.py",
    "setup.cfg",
    "pytest.ini",
];

#[derive(Debug)]
pub(in crate::linker) struct PythonRoots {
    files: HashSet<String>,
    /// The repository root, project directories, `src` and `lib`: any file
    /// may import from them.
    projects: BTreeSet<String>,
    /// `conftest.py` directories: only files below may import from them.
    local: HashSet<String>,
}

impl PythonRoots {
    pub(in crate::linker) fn new(source_paths: &[String]) -> Self {
        let files: HashSet<String> = source_paths.iter().cloned().collect();
        let mut projects = BTreeSet::from([String::new()]);
        let mut local = HashSet::new();
        for path in source_paths {
            let directory = parent(path);
            let name = path.rsplit('/').next().unwrap_or(path);
            if PROJECT_MARKERS.contains(&name) {
                projects.insert(directory.to_string());
                projects.insert(join(directory, "src"));
            } else if name == "conftest.py" {
                local.insert(directory.to_string());
            }
            if name.ends_with(".py") {
                let mut above = directory;
                while !above.is_empty() {
                    if matches!(above.rsplit('/').next(), Some("src" | "lib"))
                        && !files.contains(&join(above, "__init__.py"))
                    {
                        projects.insert(above.to_string());
                    }
                    above = parent(above);
                }
            }
        }
        PythonRoots {
            files,
            projects,
            local,
        }
    }

    /// The file `dotted` names for `importer`, or `None` when it names none
    /// or two unrelated roots each have one.
    pub(in crate::linker) fn find(&self, importer: &str, dotted: &str) -> Option<String> {
        let rest = dotted.trim_start_matches('.');
        let level = dotted.len() - rest.len();
        if level > 0 {
            let mut base = parent(importer);
            for _ in 1..level {
                if base.is_empty() {
                    return None;
                }
                base = parent(base);
            }
            return self.module_file(base, rest);
        }
        let ancestors = || {
            std::iter::successors(Some(parent(importer)), |directory| {
                (!directory.is_empty()).then(|| parent(directory))
            })
        };
        // The first directory above the importer that is not a package is
        // what running it, or testing it, puts on `sys.path`.
        let script =
            ancestors().find(|directory| !self.files.contains(&join(directory, "__init__.py")));
        if let Some(found) = script.and_then(|base| self.module_file(base, rest)) {
            return Some(found);
        }
        // Then the roots around the importer, nearest first.
        for directory in ancestors() {
            if (self.projects.contains(directory) || self.local.contains(directory))
                && let Some(found) = self.module_file(directory, rest)
            {
                return Some(found);
            }
            let source = join(directory, "src");
            if self.projects.contains(&source)
                && let Some(found) = self.module_file(&source, rest)
            {
                return Some(found);
            }
        }
        // Then another project's: only a package or a `src`/`lib` tree is
        // importable from outside it.
        let top = rest.split('.').next()?;
        let found: BTreeSet<String> = self
            .projects
            .iter()
            .filter(|root| {
                matches!(root.rsplit('/').next(), Some("src" | "lib"))
                    || self.files.contains(&join(&join(root, top), "__init__.py"))
            })
            .filter_map(|root| self.module_file(root, rest))
            .collect();
        (found.len() == 1)
            .then(|| found.into_iter().next())
            .flatten()
    }

    /// A package wins over a module of the same name, as in Python.
    fn module_file(&self, base: &str, dotted: &str) -> Option<String> {
        let stem = join(base, &dotted.replace('.', "/"));
        let package = join(&stem, "__init__");
        let stems = if dotted.is_empty() {
            vec![package]
        } else {
            vec![package, stem]
        };
        [".py", ".pyi"]
            .into_iter()
            .flat_map(|extension| stems.iter().map(move |stem| format!("{stem}{extension}")))
            .find(|candidate| self.files.contains(candidate))
    }
}
