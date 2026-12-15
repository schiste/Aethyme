//! Unified-patch parsing for `graph impact --diff`: the changed file list plus
//! per-file changed line ranges. Pure (no I/O); the symbol mapper consumes it.

use super::GraphImpactContractError;
use super::patch_header::{git_header_paths, header_path, prefixes_consistent};
use super::patch_hunk::{hunk_counts, side_range};
use crate::graph_impact::is_safe_repo_relative;
use crate::phase_telemetry;

/// Inclusive, 1-based line range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct LineRange {
    pub start: u32,
    pub end: u32,
}

/// How a patch changes one file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatchChange {
    Modified,
    Added,
    Deleted,
    Renamed,
}

/// One changed file. `path` is the reported path (the new path, or the old
/// path for a deletion). `base_path` is where the file lived in the base
/// revision (`None` for an added file); base units are looked up there.
/// `old_ranges` are base-side line ranges (what overlaps base units);
/// `new_ranges` are the new-side ranges. `whole_file` is set when no line
/// ranges can narrow the change: deletion, rename, or a binary change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchFile {
    pub path: String,
    pub base_path: Option<String>,
    pub change: PatchChange,
    pub old_ranges: Vec<LineRange>,
    pub new_ranges: Vec<LineRange>,
    pub whole_file: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedPatch {
    pub files: Vec<PatchFile>,
    pub hunks: usize,
}

#[derive(Default)]
struct Pending {
    old: Option<String>,
    new: Option<String>,
    saw_old_header: bool,
    /// Whether git used `a/`/`b/` prefixes, when the `diff --git` line shows it.
    prefixed: Option<bool>,
    old_raw: Option<String>,
    added: bool,
    deleted: bool,
    renamed: bool,
    binary: bool,
    old_ranges: Vec<LineRange>,
    new_ranges: Vec<LineRange>,
}

impl Pending {
    fn finish(self, out: &mut ParsedPatch) -> Result<(), GraphImpactContractError> {
        let change = if self.added {
            PatchChange::Added
        } else if self.deleted {
            PatchChange::Deleted
        } else if self.renamed {
            PatchChange::Renamed
        } else {
            PatchChange::Modified
        };
        let path = match change {
            PatchChange::Deleted => self.old.clone().or(self.new.clone()),
            _ => self.new.clone().or(self.old.clone()),
        };
        let Some(path) = path else {
            return Ok(());
        };
        if !is_safe_repo_relative(&path) {
            return Err(GraphImpactContractError::UnsafePath { path });
        }
        let base_path = match change {
            PatchChange::Added => None,
            _ => self.old.clone().or(Some(path.clone())),
        };
        let whole_file = base_path.is_some()
            && (self.binary || matches!(change, PatchChange::Deleted | PatchChange::Renamed));
        out.files.push(PatchFile {
            path,
            base_path,
            change,
            old_ranges: self.old_ranges,
            new_ranges: self.new_ranges,
            whole_file,
        });
        Ok(())
    }
}

/// True when `input` looks like a unified patch rather than a path list.
pub fn looks_like_patch(input: &str) -> bool {
    input
        .lines()
        .any(|line| line.starts_with("diff --git ") || line.starts_with("@@ -"))
}

/// Parse a `git diff` / unified diff. Hunk bodies are consumed by their
/// header counts, so body lines that look like headers (`--- x`) are inert.
/// `\ No newline at end of file` markers and CRLF line endings are ignored.
pub fn parse_patch(input: &str) -> Result<ParsedPatch, GraphImpactContractError> {
    let _span = phase_telemetry::span("graph_impact_patch_parse");
    let mut out = ParsedPatch::default();
    let mut current: Option<Pending> = None;
    let mut lines = input.lines().enumerate().peekable();
    while let Some((number, line)) = lines.next() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            if let Some(done) = current.take() {
                done.finish(&mut out)?;
            }
            let (old, new, prefixed) = git_header_paths(rest);
            current = Some(Pending {
                old,
                new,
                prefixed,
                ..Pending::default()
            });
        } else if let Some(rest) = line.strip_prefix("--- ") {
            if current.as_ref().is_none_or(|file| file.saw_old_header) {
                if let Some(done) = current.take() {
                    done.finish(&mut out)?;
                }
                current = Some(Pending::default());
            }
            let file = current.get_or_insert_with(Pending::default);
            file.saw_old_header = true;
            file.old_raw = Some(rest.to_string());
            file.old = header_path(rest, file.prefixed.unwrap_or(true));
            file.added |= file.old.is_none();
        } else if let Some(rest) = line.strip_prefix("+++ ") {
            if let Some(file) = current.as_mut() {
                let strip = file.prefixed.unwrap_or_else(|| {
                    prefixes_consistent(file.old_raw.as_deref().unwrap_or("/dev/null"), rest)
                });
                if let Some(old_raw) = file.old_raw.as_deref() {
                    file.old = header_path(old_raw, strip);
                }
                file.new = header_path(rest, strip);
                file.deleted |= file.new.is_none();
                if file.new.is_none() {
                    file.new = file.old.clone();
                }
            }
        } else if let Some(file) = current.as_mut() {
            if line.starts_with("new file mode") {
                file.added = true;
            } else if line.starts_with("deleted file mode") {
                file.deleted = true;
            } else if let Some(from) = line.strip_prefix("rename from ") {
                file.old = header_path(from, false);
                file.renamed = true;
            } else if let Some(to) = line.strip_prefix("rename to ") {
                file.new = header_path(to, false);
                file.renamed = true;
            } else if line.starts_with("Binary files ") || line.starts_with("GIT binary patch") {
                file.binary = true;
            } else if line.starts_with("@@ ") {
                let ((old_start, old_count), (new_start, new_count)) = hunk_counts(line)
                    .ok_or(GraphImpactContractError::InvalidPatch { line: number + 1 })?;
                out.hunks += 1;
                file.old_ranges.push(side_range(old_start, old_count));
                file.new_ranges.push(side_range(new_start, new_count));
                let (mut old_left, mut new_left) = (old_count, new_count);
                while old_left > 0 || new_left > 0 {
                    match lines
                        .peek()
                        .map(|(_, body)| body.as_bytes().first().copied())
                    {
                        Some(Some(b'-')) => old_left = old_left.saturating_sub(1),
                        Some(Some(b'+')) => new_left = new_left.saturating_sub(1),
                        Some(Some(b'\\')) => {}
                        Some(Some(b' ') | None) => {
                            old_left = old_left.saturating_sub(1);
                            new_left = new_left.saturating_sub(1);
                        }
                        _ => break,
                    }
                    lines.next();
                }
            }
        }
    }
    if let Some(done) = current.take() {
        done.finish(&mut out)?;
    }
    phase_telemetry::attach(
        "graph_impact_patch",
        serde_json::json!({"files": out.files.len(), "hunks": out.hunks}),
    );
    Ok(out)
}
