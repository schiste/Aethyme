use super::*;
use aethyme_producers::native;
use std::io::Read;
use std::process::{Command, Stdio};

pub(super) fn collect(root: &Path, catalog: &mut Catalog, deadline: Instant) {
    let _span = span("knowledge_native");
    let (paths, incomplete) = super::super::source_fallback::knowledge_paths(root, deadline);
    catalog.incomplete = incomplete;
    let Ok(base) = root.canonicalize() else {
        catalog.incomplete = true;
        return;
    };
    let mut remaining = 4 * 1024 * 1024;
    for path in paths {
        if Instant::now() >= deadline || catalog.facts.len() >= 4096 || remaining == 0 {
            catalog.incomplete = true;
            break;
        }
        if catalog.excluded.contains(&path)
            || path.contains("generated")
            || ![
                ".md", ".mdx", ".rst", ".txt", ".toml", ".yaml", ".json", ".rs", ".go", ".ts",
                ".js", ".swift", ".py",
            ]
            .iter()
            .any(|e| path.ends_with(e))
        {
            catalog.skipped += 1;
            continue;
        }
        let file = base.join(&path);
        if file.canonicalize().ok().as_ref() != Some(&file) || !file.is_file() {
            catalog.skipped += 1;
            continue;
        }
        let mut text = String::new();
        let budget = remaining.min(256 * 1024);
        let Ok(size) =
            std::fs::File::open(file).and_then(|f| f.take(budget + 1).read_to_string(&mut text))
        else {
            catalog.skipped += 1;
            continue;
        };
        if size as u64 > budget || text.lines().take(3).any(|l| l.contains("DO NOT EDIT")) {
            catalog.skipped += 1;
            continue;
        }
        remaining -= size as u64;
        for item in native::discover(&path, &text) {
            if catalog.facts.len() >= 4096 {
                catalog.incomplete = true;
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
    history(root, catalog, deadline);
}

fn history(root: &Path, catalog: &mut Catalog, deadline: Instant) {
    let _span = span("knowledge_history");
    let Some(bytes) = log(root, deadline) else {
        catalog.incomplete = true;
        return;
    };
    let Ok(text) = std::str::from_utf8(&bytes) else {
        catalog.incomplete = true;
        return;
    };
    let mut chunks = text.split('\0');
    while let (Some(hash), Some(body)) = (chunks.next(), chunks.next()) {
        let hash = hash.trim();
        if !matches!(hash.len(), 40 | 64) || !hash.bytes().all(|c| c.is_ascii_hexdigit()) {
            catalog.incomplete = true;
            break;
        }
        catalog.commits += 1;
        for item in native::history::extract(hash, body) {
            if catalog.facts.len() >= 4096 {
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
