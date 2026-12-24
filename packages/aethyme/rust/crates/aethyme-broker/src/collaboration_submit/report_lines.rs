//! The outcome line, with host paths kept out of it.

use super::*;

impl SubmitCaptureReport {
    pub fn acknowledged(&self) -> bool {
        self.status == CaptureStatus::Acknowledged
    }

    pub(super) fn outcome_line(&self) -> String {
        let head = format!("collaboration capture ({})", self.policy);
        match (&self.receipt, &self.code) {
            (Some(receipt), _) => format!(
                "{head}: retained_local ({}), contribution {}",
                receipt.durability, receipt.contribution
            ),
            (None, Some(code)) => format!(
                "{head}: {} [{code}] {}{}",
                serde_json::to_value(self.status)
                    .ok()
                    .and_then(|value| value.as_str().map(str::to_string))
                    .unwrap_or_default(),
                self.detail.as_deref().unwrap_or(""),
                self.next_action
                    .as_deref()
                    .map(|next| format!(" — next: {next}"))
                    .unwrap_or_default()
            ),
            (None, None) => head,
        }
    }
}

/// Host paths a detail may mention, most specific first, each with the
/// placeholder that replaces it. Both the given and the canonical spelling
/// are listed (`/var` and `/private/var` on macOS).
pub(super) fn known_paths(
    main_root: &Path,
    worktree: Option<&Path>,
) -> Vec<(PathBuf, &'static str)> {
    let mut known: Vec<(PathBuf, &'static str)> = Vec::new();
    let mut add = |path: PathBuf, label: &'static str| {
        if let Ok(canonical) = path.canonicalize() {
            known.push((canonical, label));
        }
        known.push((path, label));
    };
    if let Some(worktree) = worktree {
        add(worktree.to_path_buf(), "<session worktree>");
    }
    add(main_root.to_path_buf(), "<repository>");
    let (states, caches) = crate::host_state::host_directory_candidates();
    for state in states {
        add(state, "<host state>");
    }
    for cache in caches {
        add(cache, "<host cache>");
    }
    if let Some(home) = std::env::var_os("HOME").filter(|home| !home.is_empty()) {
        add(PathBuf::from(home), "<home>");
    }
    add(std::env::temp_dir(), "<temp>");
    // Longest first, so a nested root is replaced before its parent.
    known.sort_by_key(|(path, _)| std::cmp::Reverse(path.as_os_str().len()));
    known
}

/// `detail` with every known root replaced by its placeholder, then any
/// remaining absolute path (a word starting with `/`, and the words that
/// continue it after a space) replaced by `<path>`.
pub(super) fn path_free(detail: &str, known: &[(PathBuf, &str)]) -> String {
    let mut text = detail.to_string();
    for (path, label) in known {
        let path = path.to_string_lossy();
        if path.len() > 1 {
            text = text.replace(path.as_ref(), label);
        }
    }
    let mut out = Vec::new();
    let mut in_path = false;
    for word in text.split(' ') {
        let bare = word.trim_start_matches(['"', '\'', '(', '`']);
        if bare.starts_with('/') && bare.len() > 1 {
            out.push("<path>".to_string());
            in_path = true;
        } else if in_path && word.contains('/') {
            // The rest of a path containing a space ("Application Support/...").
        } else {
            out.push(word.to_string());
            in_path = false;
        }
    }
    out.join(" ")
}
