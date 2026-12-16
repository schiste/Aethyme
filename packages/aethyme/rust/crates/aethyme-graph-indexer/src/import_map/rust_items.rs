//! `mod x;` and `include!` references: the file they name, and whether a
//! reference that should find one in this repository did not.

use aethyme_graph_storage::main_graph::{EdgeKind, RawRef};
use ra_ap_syntax::{AstNode, ast};

use super::rust_dirs::inline_of;
use super::rust_extract::PATH_ATTR;
use super::rust_model::{Node, RustModel};
use super::{dirname, join, normalize, note_incomplete, push_ref};

impl RustModel {
    /// `(targets, unresolved-local)` of `mod name;`: unresolved when no file
    /// was found, or a `#[path]` leads outside the crate.
    pub(super) fn resolve_mod(
        &self,
        here: &Node,
        name: &str,
        reference: &RawRef,
    ) -> (Vec<u32>, bool) {
        let found = self
            .children
            .get(here)
            .and_then(|children| children.get(name))
            .copied();
        let path = self.paths.get(&here.0).map_or("", String::as_str);
        let outside = reference
            .names
            .iter()
            .find_map(|entry| entry.strip_prefix(PATH_ATTR))
            .is_some_and(|attr| {
                let base = if here.1.is_empty() {
                    dirname(path).to_string()
                } else {
                    join(&self.module_dir(path, here.0), &inline_of(&reference.names))
                };
                self.outside_crate(path, &join(&base, attr))
            });
        (found.into_iter().collect(), found.is_none() || outside)
    }

    /// `include!("file")`, relative to the including file.
    pub(super) fn resolve_include(
        &self,
        lookup: &dyn Fn(&str) -> Option<u32>,
        from: &str,
        file: &str,
    ) -> (Vec<u32>, bool) {
        let target = normalize(&join(dirname(from), file));
        let found = target.as_deref().and_then(lookup);
        let outside = target
            .as_deref()
            .is_none_or(|target| self.outside_crate(from, target));
        (found.into_iter().collect(), found.is_none() || outside)
    }

    /// Whether `target` is outside the package that holds `from`.
    fn outside_crate(&self, from: &str, target: &str) -> bool {
        let Some(normalized) = normalize(target) else {
            return true;
        };
        self.crate_of(from).is_none_or(|krate| {
            !krate.dir.is_empty() && !normalized.starts_with(&format!("{}/", krate.dir))
        })
    }
}

/// `include!("file.rs")`: a reference to the file, relative to this one. An
/// argument that is not a string literal cannot be followed, so the file is
/// marked incomplete.
pub(super) fn include_ref(call: &ast::MacroCall, context: &[String], refs: &mut Vec<RawRef>) {
    let is_include = call
        .path()
        .and_then(|path| path.segment())
        .and_then(|segment| segment.syntax().first_token())
        .is_some_and(|token| token.text() == "include");
    if !is_include {
        return;
    }
    let literal = call.token_tree().and_then(|tree| {
        let text = tree.syntax().text().to_string();
        let inner = text.trim().strip_prefix('(')?.strip_suffix(')')?.trim();
        let quoted = inner.strip_prefix('"')?.strip_suffix('"')?;
        (!quoted.contains(['"', '\\'])).then(|| quoted.to_string())
    });
    match literal {
        Some(file) => push_ref(
            refs,
            EdgeKind::Import,
            &format!("include {file}"),
            context.to_vec(),
        ),
        None => note_incomplete(),
    }
}
