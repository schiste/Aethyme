use super::*;
use aethyme_producers::native;
use std::io::Read;
use std::process::{Command, Stdio};

pub(super) fn collect(
    root: &Path,
    catalog: &mut Catalog,
    request: &str,
    operation: &str,
    deadline: Instant,
) {
    let _span = span("knowledge_native");
    let (mut paths, incomplete) = super::super::source_fallback::knowledge_paths(root, deadline);
    let mut scan = native_scan::Scan {
        listing_incomplete: incomplete,
        ..Default::default()
    };
    let original = paths.len();
    paths.retain(|p| native_scan::eligible(p, &catalog.excluded));
    scan.filtered = original - paths.len();
    scan.exact_path = native_scan::prioritize(&mut paths, request, operation);
    scan.eligible = paths.len();
    let Ok(base) = root.canonicalize() else {
        scan.unvisited = paths.len();
        catalog.skipped = scan.unvisited + scan.filtered;
        catalog.scan = scan;
        catalog.incomplete = true;
        return;
    };
    for (index, path) in paths.iter().enumerate() {
        scan.timed_out = Instant::now() >= deadline;
        scan.item_limit |= catalog.facts.len() >= 4096;
        if scan.timed_out || scan.item_limit {
            scan.unvisited = paths.len() - index;
            break;
        }
        let Some(text) = scan.read(&base, path) else {
            continue;
        };
        for item in native::discover(path, &text) {
            if catalog.facts.len() >= 4096 {
                scan.item_limit = true;
                break;
            }
            catalog.facts.push(Fact {
                state: if item.historical {
                    "archived"
                } else {
                    "unknown"
                },
                item,
                revision: "working_tree".into(),
                language: "und".into(),
                origin: "native",
                authoritative: false,
                aliases: BTreeSet::new(),
            });
        }
    }
    let omitted = scan.file_limit + scan.byte_limit + scan.unreadable + scan.unvisited;
    catalog.skipped = scan.filtered + omitted;
    catalog.incomplete = incomplete || omitted > 0 || scan.item_limit;
    catalog.scan = scan;
    if !catalog.scan.exact_path {
        history(root, catalog, deadline);
    }
}

fn history(root: &Path, catalog: &mut Catalog, deadline: Instant) {
    let _span = span("knowledge_history");
    let Some(bytes) = log(root, deadline) else {
        catalog.scan.history_unavailable = true;
        catalog.scan.timed_out |= Instant::now() >= deadline;
        catalog.incomplete = true;
        return;
    };
    let Ok(text) = std::str::from_utf8(&bytes) else {
        catalog.scan.history_unavailable = true;
        catalog.incomplete = true;
        return;
    };
    let mut chunks = text.split('\0');
    while let (Some(hash), Some(body)) = (chunks.next(), chunks.next()) {
        let hash = hash.trim();
        if !matches!(hash.len(), 40 | 64) || !hash.bytes().all(|c| c.is_ascii_hexdigit()) {
            catalog.scan.history_unavailable = true;
            catalog.incomplete = true;
            break;
        }
        catalog.commits += 1;
        for item in native::history::extract(hash, body) {
            if catalog.facts.len() >= 4096 {
                catalog.scan.item_limit = true;
                catalog.incomplete = true;
                return;
            }
            catalog.facts.push(Fact {
                item,
                revision: hash.into(),
                language: "und".into(),
                origin: "commit",
                state: "archived",
                authoritative: false,
                aliases: BTreeSet::new(),
            });
        }
    }
}

fn log(root: &Path, deadline: Instant) -> Option<Vec<u8>> {
    if Instant::now() >= deadline {
        return None;
    }
    let mut child = Command::new("git")
        .current_dir(root)
        .args([
            "--no-pager",
            "log",
            "--no-show-signature",
            "-32",
            "--format=%H%x00%B%x00",
        ])
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env("GIT_NO_LAZY_FETCH", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let stdout = child.stdout.take()?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let result = stdout.take(524289).read_to_end(&mut buf);
        let _ = tx.send(result.map(|_| buf));
    });
    let bytes = rx
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .ok()
        .and_then(Result::ok)
        .filter(|b| b.len() <= 524288);
    if bytes.is_none() {
        let _ = child.kill();
    }
    child.wait().ok()?.success().then_some(bytes).flatten()
}
