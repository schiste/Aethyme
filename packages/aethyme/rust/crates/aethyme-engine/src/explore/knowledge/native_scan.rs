//! Deterministic work ordering on the already filtered Explore listing.
use super::*;
use std::io::Read;

const FILE_LIMIT: u64 = 256 * 1024;
pub(super) const TOTAL_LIMIT: u64 = 4 * 1024 * 1024;

#[derive(Default, serde::Serialize)]
pub(super) struct Scan {
    #[serde(skip)]
    pub frequencies: [usize; 16],
    #[serde(skip)]
    pub indexed: bool,
    pub exact_path: bool,
    pub focused: bool,
    pub unparsed: usize,
    pub eligible: usize,
    pub files_read: usize,
    pub bytes_read: u64,
    pub filtered: usize,
    pub file_limit: usize,
    pub byte_limit: usize,
    pub unreadable: usize,
    pub unvisited: usize,
    pub item_limit: bool,
    pub timed_out: bool,
    pub listing_incomplete: bool,
    pub history_unavailable: bool,
}

pub(super) fn prioritize(paths: &mut Vec<String>, request: &str, operation: &str) -> bool {
    let path = request.trim().split('#').next().unwrap_or_default();
    if operation == "read" && paths.iter().any(|p| p.eq_ignore_ascii_case(path)) {
        paths.retain(|p| p.eq_ignore_ascii_case(path));
        return true;
    }
    let lower = request.to_lowercase();
    let words: Vec<_> = if operation == "search" {
        lexical::terms(&lower)
    } else {
        lower
            .split(|c: char| !c.is_alphanumeric())
            .filter(|s| s.len() > 1)
            .take(16)
            .collect()
    };
    // Stable sort preserves the existing path order for ties.
    paths.sort_by_cached_key(|p| {
        let name = p.to_lowercase();
        let file = name.rsplit('/').next().unwrap_or_default();
        let parts: Vec<_> = file.split(|c: char| !c.is_alphanumeric()).collect();
        let score = words
            .iter()
            .map(|w| {
                if parts.contains(w) {
                    5
                } else if file.contains(*w) {
                    3
                } else {
                    usize::from(name.contains(*w))
                }
            })
            .sum::<usize>();
        let prose = [".md", ".mdx", ".rst"]
            .iter()
            .any(|ext| file.ends_with(ext));
        (
            !p.eq_ignore_ascii_case(path),
            std::cmp::Reverse(
                score
                    + usize::from(prose && !name.contains('/')) * 8
                    + usize::from(operation == "search" && prose) * 3
                    + usize::from(
                        operation == "search"
                            && prose
                            && name
                                .split('/')
                                .any(|p| matches!(p, "docs" | "doc" | "guides" | "specs")),
                    ) * 3,
            ),
            !prose,
            !file.ends_with(".txt"),
            name.matches('/').count(),
        )
    });
    false
}

pub(super) fn eligible(path: &str, excluded: &BTreeSet<String>) -> bool {
    !excluded.contains(path)
        && (!path.contains("generated")
            || (path.ends_with(".md")
                && !path.ends_with(".generated.md")
                && path.rsplit('/').next() != Some("generated.md")
                && !path
                    .rsplit_once('/')
                    .is_some_and(|(dir, _)| dir.contains("generated"))))
        && [
            ".md", ".mdx", ".rst", ".txt", ".toml", ".yaml", ".json", ".rs", ".go", ".ts", ".js",
            ".swift", ".py",
        ]
        .iter()
        .any(|ext| path.ends_with(ext))
}

impl Scan {
    pub fn read(&mut self, base: &Path, path: &str) -> Option<String> {
        let target = base.join(path);
        if target.canonicalize().ok().as_ref() != Some(&target) {
            self.unreadable += 1;
            return None;
        }
        let Some(size) = target
            .metadata()
            .ok()
            .filter(|m| m.is_file())
            .map(|m| m.len())
        else {
            self.unreadable += 1;
            return None;
        };
        // Charge every byte, including invalid UTF-8 and generated content. Never
        // read a prefix of each over-budget file merely to find that it won't fit.
        if size > FILE_LIMIT {
            self.file_limit += 1;
            return None;
        }
        if size > TOTAL_LIMIT - self.bytes_read {
            self.byte_limit += 1;
            return None;
        }
        let Ok(file) = std::fs::File::open(&target) else {
            self.unreadable += 1;
            return None;
        };
        let mut bytes = Vec::with_capacity(size as usize);
        let mut reader = file.take(size);
        let result = reader.read_to_end(&mut bytes);
        self.bytes_read += bytes.len() as u64;
        if result.is_err()
            || bytes.len() as u64 != size
            || reader.get_ref().metadata().map(|m| m.len()).ok() != Some(size)
        {
            self.unreadable += 1;
            return None;
        }
        let Ok(text) = String::from_utf8(bytes) else {
            self.unreadable += 1;
            return None;
        };
        if text.lines().take(3).any(|l| l.contains("DO NOT EDIT")) {
            self.filtered += 1;
            return None;
        }
        self.files_read += 1;
        Some(text)
    }
}
