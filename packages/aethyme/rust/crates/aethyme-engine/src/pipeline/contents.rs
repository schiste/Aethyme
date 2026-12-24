//! The primary areas of a pack.

use super::*;

fn is_likely_text(path: &Path) -> bool {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    !matches!(
        ext,
        "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "bmp"
            | "ico"
            | "svg"
            | "woff"
            | "woff2"
            | "ttf"
            | "eot"
            | "zip"
            | "tar"
            | "gz"
            | "bz2"
            | "xz"
            | "exe"
            | "dll"
            | "so"
            | "dylib"
            | "pdf"
            | "doc"
            | "docx"
            | "mp3"
            | "mp4"
            | "wav"
            | "avi"
            | "bin"
            | "dat"
            | "o"
            | "a"
            | "class"
    )
}

pub(super) fn read_file_contents(
    root: &Path,
    anchors: &[Anchor],
    in_scope: &ScopeBoundary,
    snippets: &[Snippet],
    budget: &Budget,
) -> Vec<FileContent> {
    let mut seen = HashSet::new();
    let mut candidates: Vec<(String, &str)> = Vec::new();

    // Priority 1: anchor files
    for anchor in anchors {
        if let Some(file) = &anchor.file
            && seen.insert(file.clone())
        {
            candidates.push((file.clone(), "anchor_target"));
        }
        if anchor.kind == AnchorKind::File && seen.insert(anchor.id.clone()) {
            candidates.push((anchor.id.clone(), "anchor_target"));
        }
    }

    // Priority 2: in-scope files
    for item in &in_scope.files {
        if seen.insert(item.value.clone()) {
            candidates.push((item.value.clone(), "in_scope"));
        }
    }

    // Priority 3: snippet files not already included
    for snippet in snippets {
        if seen.insert(snippet.file.clone()) {
            candidates.push((snippet.file.clone(), "snippet"));
        }
    }

    let mut contents = Vec::new();
    let mut cumulative_bytes: usize = 0;

    for (path, reason) in &candidates {
        if contents.len() >= budget.max_content_files {
            break;
        }
        let absolute = root.join(path);
        if !is_likely_text(&absolute) {
            continue;
        }
        let text = match fs::read_to_string(&absolute) {
            Ok(t) => t,
            Err(_) => continue,
        };
        let total_lines = text.lines().count();
        if total_lines == 0 {
            continue;
        }

        let (truncated, end_line) = if total_lines <= budget.max_lines_per_file {
            (text, total_lines)
        } else {
            let cut: String = text
                .lines()
                .take(budget.max_lines_per_file)
                .collect::<Vec<_>>()
                .join("\n");
            (cut + "\n(truncated)", budget.max_lines_per_file)
        };

        if cumulative_bytes + truncated.len() > budget.content_budget {
            break;
        }
        cumulative_bytes += truncated.len();

        contents.push(FileContent {
            path: path.clone(),
            content: truncated,
            start_line: 1,
            end_line,
            total_lines,
            reason: reason.to_string(),
        });
    }

    contents
}
