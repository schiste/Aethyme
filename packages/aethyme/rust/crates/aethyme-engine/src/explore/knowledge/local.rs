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
    let (mut paths, incomplete) = {
        let _listing = span("knowledge_listing");
        super::super::source_fallback::knowledge_paths(
            root,
            deadline,
            (operation == "read").then_some(request),
        )
    };
    let mut scan = native_scan::Scan {
        listing_incomplete: incomplete,
        ..Default::default()
    };
    let original = paths.len();
    paths.retain(|p| native_scan::eligible(p, &catalog.excluded));
    scan.filtered = original - paths.len();
    scan.exact_path = {
        let _order = span("knowledge_order");
        native_scan::prioritize(&mut paths, request, operation)
    };
    scan.eligible = paths.len();
    let Ok(base) = root.canonicalize() else {
        scan.unvisited = paths.len();
        catalog.skipped = scan.unvisited + scan.filtered;
        catalog.scan = scan;
        catalog.incomplete = true;
        return;
    };
    let discovery = span("knowledge_discover");
    let search = operation == "search";
    let query = request.trim().to_lowercase();
    let words = lexical::terms(&query);
    let mut candidates = window::Window::default();
    let probe_until = if search {
        deadline
            .checked_sub(Duration::from_millis(350))
            .unwrap_or(deadline)
    } else {
        deadline
    };
    for (index, path) in paths.iter().enumerate() {
        scan.timed_out = Instant::now() >= probe_until;
        scan.item_limit |= catalog.facts.len() >= 4096;
        scan.focused = candidates.focused(scan.files_read);
        // A near-empty allowance otherwise incurs a metadata probe per
        // remaining path. Report the unvisited tail separately.
        let exhausted =
            search && scan.byte_limit > 0 && native_scan::TOTAL_LIMIT - scan.bytes_read < 4096;
        if scan.timed_out || scan.item_limit || scan.focused || exhausted {
            scan.unvisited = paths.len() - index;
            break;
        }
        let Some(text) = scan.read(&base, path) else {
            continue;
        };
        if search {
            candidates.offer(index, path, text, &query, &words);
        } else {
            parse(catalog, &mut scan, path, &text);
        }
    }
    drop(discovery);
    if search {
        let _sections = span("knowledge_sections");
        scan.frequencies = candidates.frequencies;
        let mut parsed = 0;
        for (index, text) in candidates.finish() {
            if Instant::now() >= deadline {
                scan.timed_out = true;
                break;
            }
            if catalog.facts.len() >= 4096 {
                scan.item_limit = true;
                break;
            }
            parse(catalog, &mut scan, &paths[index], &text);
            parsed += 1;
        }
        scan.unparsed = scan.files_read - parsed;
    }
    let omitted =
        scan.unparsed + scan.file_limit + scan.byte_limit + scan.unreadable + scan.unvisited;
    catalog.skipped = scan.filtered + omitted;
    catalog.incomplete = incomplete || omitted > 0 || scan.item_limit || scan.timed_out;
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

pub(super) fn parse(catalog: &mut Catalog, scan: &mut native_scan::Scan, path: &str, text: &str) {
    for item in native::discover(path, text) {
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
