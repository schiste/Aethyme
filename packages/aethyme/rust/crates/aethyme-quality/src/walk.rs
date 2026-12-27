//! Shared repository walk with the scorecard ignore rules.
//!
//! Replicates CPython 3.13+ `pathlib.Path.rglob("*")` semantics, which
//! every Python detector relied on for both file discovery and —
//! critically for byte parity — **finding order**. The `'**/*'`
//! selector chain in `glob._GlobberBase` composes a recursive
//! directory selector (LIFO stack) with a `'*'` wildcard selector, so
//! the visit order is a hybrid (verified against `glob.py` source and
//! probed empirically on Python 3.14/APFS, including the Mediawiki
//! corpus):
//!
//! 1. yield all children of the root (wildcard pre-step), in `readdir`
//!    order;
//! 2. pop a directory `D` from a LIFO stack (root first); scan `D`;
//!    for each subdirectory `E` of `D` in `readdir` order: yield all
//!    of `E`'s children (a second scan), then push `E`;
//! 3. repeat until the stack drains — deepest-last-discovered
//!    directories are stepped first.
//!
//! Additional pathlib semantics carried over:
//! - symlinked dirs are yielded but never stepped and their children
//!   are never yielded (`recurse_symlinks=False` default: the step's
//!   `is_dir(follow_symlinks=False)` gate);
//! - hidden files/dirs ARE yielded (pathlib globs match dotfiles);
//! - unreadable directories are skipped silently (glob suppresses
//!   `OSError`).
//!
//! Rust's `read_dir` and Python's `os.scandir` are both thin `readdir`
//! wrappers, so on a given filesystem the per-directory order matches.

#[cfg(test)]
use std::path::Path;
use std::path::PathBuf;

mod content;
mod skip;
mod traverse;
pub use content::{py_suffix, read_file_safe};
pub(crate) use skip::detector_entries;
pub use skip::{count_files_skip, should_skip_file};
pub use traverse::{any_entry_named, rglob_all};

/// One walked entry. Type flags follow symlinks (Python's
/// `Path.is_file()` / `Path.is_dir()` stat semantics); a broken symlink
/// reports neither.
pub struct WalkEntry {
    pub path: PathBuf,
    pub is_file: bool,
    pub is_dir: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn mk(root: &Path, rel: &str, content: &str) {
        let p = root.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, content).unwrap();
    }

    #[test]
    fn walk_matches_pathlib_hybrid_order() {
        // Structure and expected order cross-checked against Python
        // 3.14 `rglob('*')` on the same tree (Phase 4 probe):
        //   [root children in readdir order], then per the hybrid
        //   algorithm: grandchildren via each root subdir in readdir
        //   order, then LIFO-stepped deeper levels.
        let tmp = std::env::temp_dir().join(format!("aq-walk-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        mk(&tmp, "a/c/cc.py", "");
        mk(&tmp, "a/c/d/dd.py", "");
        mk(&tmp, "b/bb.py", "");
        mk(&tmp, "top.py", "");
        #[cfg(unix)]
        std::os::unix::fs::symlink(tmp.join("b"), tmp.join("blink")).unwrap();

        let entries = rglob_all(&tmp);
        let rels: Vec<String> = entries
            .iter()
            .map(|e| {
                e.path
                    .strip_prefix(&tmp)
                    .unwrap()
                    .to_string_lossy()
                    .to_string()
            })
            .collect();
        // Symlinked dir yielded but not stepped; its children never appear.
        assert!(rels.contains(&"blink".to_string()));
        assert!(!rels.iter().any(|r| r.starts_with("blink/")));
        // Every real entry appears exactly once.
        let mut sorted = rels.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), rels.len(), "duplicate entries in {rels:?}");
        // Hybrid order invariants: root children (depth 1) first...
        let depth1: Vec<&String> = rels.iter().filter(|r| !r.contains('/')).collect();
        let n1 = depth1.len();
        assert!(
            rels[..n1].iter().all(|r| !r.contains('/')),
            "depth-1 entries must lead: {rels:?}"
        );
        // ...then all depth-2 entries (grandchildren yielded during the
        // root step) before any depth-3 entry...
        let first_d3 = rels.iter().position(|r| r.matches('/').count() == 2);
        let last_d2 = rels.iter().rposition(|r| r.matches('/').count() == 1);
        if let (Some(d3), Some(d2)) = (first_d3, last_d2) {
            assert!(d2 < d3, "depth-2 must precede depth-3: {rels:?}");
        }
        // ...and a/c/d/dd.py (depth 4) strictly last.
        assert_eq!(rels.last().map(String::as_str), Some("a/c/d/dd.py"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn skip_rules_match_python() {
        assert!(should_skip_file(Path::new("/r/node_modules/x.py")));
        assert!(should_skip_file(Path::new("/r/.hidden/x.py")));
        assert!(should_skip_file(Path::new("/r/a/.git/x")));
        assert!(!should_skip_file(Path::new("/r/src/x.py")));
        assert!(!should_skip_file(Path::new("/r/.env.example")));
        // The raw predicate still examines every supplied component.
        assert!(should_skip_file(Path::new(
            "/home/u/.claude/wt/repo/src/x.py"
        )));
        // Engine count variant has no hidden rule.
        assert!(!count_files_skip(Path::new(
            "/home/u/.claude/wt/repo/src/x.py"
        )));
        assert!(count_files_skip(Path::new("/r/dist/x.py")));
    }

    #[test]
    fn suffix_matches_python_path_suffix() {
        assert_eq!(py_suffix(Path::new("a/x.py")), ".py");
        assert_eq!(py_suffix(Path::new("a/x.tar.gz")), ".gz");
        assert_eq!(py_suffix(Path::new("a/.gitignore")), "");
        assert_eq!(py_suffix(Path::new("a/foo.")), "");
        assert_eq!(py_suffix(Path::new("a/foo")), "");
    }

    #[test]
    fn read_file_safe_translates_newlines_and_rejects_non_utf8() {
        let tmp = std::env::temp_dir().join(format!("aq-read-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        fs::write(tmp.join("crlf.txt"), b"a\r\nb\rc\n").unwrap();
        assert_eq!(read_file_safe(&tmp.join("crlf.txt")).unwrap(), "a\nb\nc\n");
        fs::write(tmp.join("bin.dat"), [0xff, 0xfe, 0x00]).unwrap();
        assert!(read_file_safe(&tmp.join("bin.dat")).is_none());
        assert!(read_file_safe(&tmp.join("missing")).is_none());
        let _ = fs::remove_dir_all(&tmp);
    }

    #[cfg(unix)]
    #[test]
    fn unreadable_directories_and_broken_links_are_tolerated() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = crate::testsupport::tmpdir("walk-denied");
        mk(&tmp, "locked/inner/x.py", "");
        mk(&tmp, "open/y.py", "");
        std::os::unix::fs::symlink(tmp.join("absent"), tmp.join("dangling")).unwrap();
        let locked = tmp.join("locked");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();

        let entries = rglob_all(&tmp);
        let found = any_entry_named(&tmp, "y.py");
        let hidden = any_entry_named(&tmp, "x.py");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();

        let dangling = entries
            .iter()
            .find(|entry| entry.path.ends_with("dangling"))
            .unwrap();
        assert!(!dangling.is_file && !dangling.is_dir);
        assert!(found && !hidden);
        assert!(entries.iter().all(|entry| !entry.path.ends_with("inner")));
    }

    #[test]
    fn a_path_without_a_file_name_has_no_suffix() {
        assert_eq!(py_suffix(Path::new("..")), "");
        assert_eq!(py_suffix(Path::new("/")), "");
    }
}
