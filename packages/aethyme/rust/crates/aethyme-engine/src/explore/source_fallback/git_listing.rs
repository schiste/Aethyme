//! Line references in results.

use super::*;

/// The files a developer would search, limited to `population`, without secrets or build output named in
/// `.gitignore`. Hidden paths (`.env`, `.git/`) are excluded; see [`visible`].
pub(super) fn git_listing(
    root: &Path,
    deadline: Instant,
    literal: Option<&str>,
    population: Population,
) -> GitListing {
    let Ok(mut child) = Command::new("git")
        .args(["ls-files", "-t"])
        .args(population.arguments())
        .args(["-z", "--"])
        .args(match population {
            Population::Documents | Population::TrackedDocuments => {
                &["*.md", "*.mdx", "*.rst", "*.txt"][..]
            }
            _ => &[],
        })
        .args(literal.map(|path| format!(":(literal,icase){path}")))
        .current_dir(root)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return GitListing::NotARepository;
    };
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return GitListing::NotARepository;
    };
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let read = stdout.take(MAX_LISTING_BYTES + 1).read_to_end(&mut bytes);
        let _ = sender.send((read, bytes));
    });
    let wait = deadline.saturating_duration_since(Instant::now());
    let Ok((read, mut bytes)) = receiver.recv_timeout(wait) else {
        let _ = child.kill();
        let _ = child.wait();
        return GitListing::TimedOut;
    };
    let mut incomplete_reason = None;
    if bytes.len() as u64 > MAX_LISTING_BYTES {
        incomplete_reason = Some("listing_too_large");
        let _ = child.kill();
        bytes.truncate(MAX_LISTING_BYTES as usize);
        match bytes.iter().rposition(|byte| *byte == 0) {
            Some(last) => bytes.truncate(last + 1),
            None => bytes.clear(),
        }
    }
    let status = child.wait();
    if read.is_err()
        || (incomplete_reason.is_none() && !status.is_ok_and(|status| status.success()))
    {
        return GitListing::NotARepository;
    }
    let mut paths = Vec::new();
    for entry in bytes
        .split(|byte| *byte == 0)
        .filter(|entry| !entry.is_empty())
    {
        if entry.len() < 3 || entry[1] != b' ' {
            incomplete_reason.get_or_insert("listing_malformed");
            continue;
        }
        let Ok(path) = std::str::from_utf8(&entry[2..]) else {
            incomplete_reason.get_or_insert("unrepresentable_path");
            continue;
        };
        if !visible(path) {
            continue;
        }
        if entry[0] == b'S' {
            // The index still lists sparse-omitted files even though their
            // content cannot be scanned in this checkout. Preserve the cache
            // and withdraw complete-search claims, including empty queries.
            incomplete_reason.get_or_insert("sparse_checkout");
        }
        paths.push(path.to_string());
    }
    paths.sort();
    paths.dedup();
    GitListing::Listed(paths, incomplete_reason)
}

/// Conventional folders for a team's shared automation. Their scripts and
/// pipelines are code a developer searches for.
const SHARED_TOOLING_DIRS: [&str; 7] = [
    ".github",
    ".gitlab",
    ".circleci",
    ".buildkite",
    ".devcontainer",
    ".husky",
    ".storybook",
];

/// Whether the search may read `path`: no component is hidden, except a
/// shared tooling folder at the repository root.
pub(super) fn visible(path: &str) -> bool {
    !path.is_empty()
        && Path::new(path).components().enumerate().all(|(depth, component)| {
            matches!(component, Component::Normal(name) if {
                let name = name.to_string_lossy();
                !name.starts_with('.')
                    || (depth == 0 && path.contains('/') && SHARED_TOOLING_DIRS.contains(&&*name))
            })
        })
}

/// Filesystem walk for directories that are not Git repositories: hidden
/// entries and symlinks are skipped. Returns false when the deadline hit.
pub(super) fn walk(root: &Path, dir: &Path, deadline: Instant, out: &mut Vec<String>) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return true;
    };
    for entry in entries.flatten() {
        if Instant::now() >= deadline {
            return false;
        }
        let name = entry.file_name();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        let shared_tooling = dir == root
            && file_type.is_dir()
            && SHARED_TOOLING_DIRS.contains(&&*name.to_string_lossy());
        if name.to_string_lossy().starts_with('.') && !shared_tooling {
            continue;
        }
        if file_type.is_dir() {
            if !walk(root, &path, deadline, out) {
                return false;
            }
        } else if file_type.is_file()
            && let Ok(relative) = path.strip_prefix(root)
            && let Some(relative) = relative.to_str()
        {
            out.push(relative.replace(std::path::MAIN_SEPARATOR, "/"));
        }
    }
    true
}
