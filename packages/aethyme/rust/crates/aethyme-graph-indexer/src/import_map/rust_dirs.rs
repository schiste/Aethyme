//! Where the files of a Rust module live: the directory a module's children
//! are looked up in, and the file a `mod x;` names.

use super::rust_extract::INLINE;
use super::rust_model::RustModel;
use super::{dirname, file_name, join, normalize};

/// The inline modules of a reference's context, as `a/b`.
pub(super) fn inline_of(names: &[String]) -> String {
    let parts: Vec<&str> = names
        .iter()
        .filter_map(|name| name.strip_prefix(INLINE))
        .collect();
    parts.join("/")
}

impl RustModel {
    /// Whether `path` is a crate root by convention: `lib.rs`, `main.rs`,
    /// `build.rs`, `src/bin/*.rs`, or a file directly in a package's `tests`,
    /// `examples` or `benches` directory.
    pub(super) fn is_root_like(&self, path: &str) -> bool {
        if matches!(file_name(path), "lib.rs" | "main.rs" | "build.rs") {
            return true;
        }
        let directory = dirname(path);
        let (parent, leaf) = directory.rsplit_once('/').unwrap_or(("", directory));
        let package = if leaf == "bin" {
            dirname(parent)
        } else {
            parent
        };
        matches!(leaf, "tests" | "examples" | "benches" | "bin")
            && self.crates.iter().any(|krate| krate.dir == package)
    }

    /// The directory the children of the module whose file is `path` live
    /// in: next to a `mod.rs`-style file, inside `<stem>/` for any other.
    pub(super) fn module_dir(&self, path: &str, index: u32) -> String {
        if self.owners.contains(&index)
            || self.root_paths.contains(path)
            || file_name(path) == "mod.rs"
            || self.is_root_like(path)
        {
            return dirname(path).to_string();
        }
        path.strip_suffix(".rs").unwrap_or(path).to_string()
    }

    /// The file `mod name;` names, declared in `path` inside the inline
    /// modules `inline`, honoring a `#[path]` attribute.
    pub(super) fn mod_file(
        &self,
        lookup: &dyn Fn(&str) -> Option<u32>,
        (path, index): (&str, u32),
        inline: &str,
        name: &str,
        attr: Option<&str>,
    ) -> Option<u32> {
        let nested = join(&self.module_dir(path, index), inline);
        if let Some(attr) = attr {
            let base = if inline.is_empty() {
                dirname(path).to_string()
            } else {
                nested
            };
            return lookup(&normalize(&join(&base, attr))?);
        }
        lookup(&join(&nested, &format!("{name}.rs")))
            .or_else(|| lookup(&join(&nested, &format!("{name}/mod.rs"))))
    }
}
