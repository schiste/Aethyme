//! Autofix (fix side of the quality domain) — port of
//! `src/autofixers/`.
//!
//! Layering matches the Python package: `safety` decides what may be
//! touched and how risky it is, `patch` turns proposed content into
//! diffs and applies them, the fixers propose the content, and
//! `github` wraps the whole thing in a branch/commit/push/PR flow.
//!
//! Frozen (decision D3): the Python-parity layer (`difflib`, `pystr`)
//! is retired. Diffs come from `similar` as standard unified diffs;
//! string and path handling is plain std. Behavior quirks inherited
//! from the Python port (first-occurrence `replace` against a
//! progressively-rewritten buffer, risk patterns matched against
//! absolute paths) remain; the crate takes fixes, not features.

pub mod command;
pub mod fixers;
pub mod github;
pub mod patch;
pub mod safety;

use std::path::Path;

use fixers::FixProposal;

/// Which fixers a run selects — the `--fix-type` choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FixSelection {
    All,
    Docs,
    Links,
    Selectors,
    I18n,
    Format,
}

impl FixSelection {
    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "all" => FixSelection::All,
            "docs" => FixSelection::Docs,
            "links" => FixSelection::Links,
            "selectors" => FixSelection::Selectors,
            "i18n" => FixSelection::I18n,
            "format" => FixSelection::Format,
            _ => return None,
        })
    }

    fn includes(self, group: FixSelection) -> bool {
        self == FixSelection::All || self == group
    }
}

/// One scanning pass, in the order `cli.py` runs them: docs, links,
/// selectors, i18n, format. Order matters — it is patch order, hence
/// diff order.
///
/// Proposal paths include `repo_path`. To pass them directly to
/// [`patch::PatchGenerator::add_patch`], canonicalize the checkout once and
/// use that absolute path for both this function and [`patch::PatchGenerator::new`].
pub fn collect_group(
    repo_path: &Path,
    selection: FixSelection,
    group: FixSelection,
) -> Option<Vec<FixProposal>> {
    if !selection.includes(group) {
        return None;
    }
    Some(match group {
        FixSelection::Docs => fixers::DocsRegenerator::new(repo_path).create_folder_docs(),
        FixSelection::Links => {
            fixers::process_directory(&fixers::LinkFixer::new(repo_path), repo_path)
        }
        FixSelection::Selectors => {
            fixers::process_directory(&fixers::SelectorInserter::new(repo_path), repo_path)
        }
        FixSelection::I18n => {
            fixers::process_directory(&fixers::I18nScaffolder::new(repo_path), repo_path)
        }
        FixSelection::Format => {
            fixers::process_directory(&fixers::FormatFixer::new(repo_path), repo_path)
        }
        _ => Vec::new(),
    })
}
