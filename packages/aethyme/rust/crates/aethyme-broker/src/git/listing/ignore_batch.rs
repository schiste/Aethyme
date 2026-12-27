//! One checked, bounded request per batch. Only positive answers can select
//! a shared output. Never pass --no-index, even for an existing directory.
use super::*;
use std::collections::BTreeSet;

impl GitRepo {
    pub(crate) fn ignored_candidates(&self, paths: &[String]) -> Option<BTreeSet<String>> {
        use std::io::{Seek as _, Write as _};
        let _scope = crate::phase_telemetry::git_caller("prepare_ignore");
        let mut ignored = BTreeSet::new();
        for batch in paths.chunks(128) {
            let mut input = tempfile::tempfile().ok()?;
            for path in batch {
                if path.is_empty() || path.len() > 4096 || path.as_bytes().contains(&0) {
                    return None;
                }
                input.write_all(path.as_bytes()).ok()?;
                input.write_all(&[0]).ok()?;
            }
            input.rewind().ok()?;
            let mut cmd = git_command();
            cmd.current_dir(&self.root)
                .env("GIT_OPTIONAL_LOCKS", "0")
                .args(["check-ignore", "--stdin", "-z"]);
            prepare_git_child_io(&mut cmd);
            let budget = git_timeout().min(Duration::from_secs(5));
            let crate::bounded_output::LimitedOutput::Completed(out) =
                crate::bounded_output::output_with_input_limited(
                    &mut cmd,
                    input,
                    budget,
                    1024 * 1024,
                )
                .ok()?
            else {
                return None;
            };
            ignored.extend(checked(batch, out.status.code(), &out.stdout)?);
        }
        Some(ignored)
    }
}

fn checked(batch: &[String], code: Option<i32>, bytes: &[u8]) -> Option<BTreeSet<String>> {
    if code == Some(1) && bytes.is_empty() {
        return Some(BTreeSet::new());
    }
    if code != Some(0) {
        return None;
    }
    let mut result = BTreeSet::new();
    for field in bytes.strip_suffix(&[0])?.split(|b| *b == 0) {
        let path = std::str::from_utf8(field).ok()?;
        if path.is_empty() || !batch.iter().any(|v| v == path) || !result.insert(path.to_owned()) {
            return None;
        }
    }
    Some(result)
}

#[test]
fn refuse_partial_or_unrequested_ignore_answers() {
    let batch = ["a\nb".to_string(), "tracked".to_string()];
    assert_eq!(checked(&batch, Some(0), b"a\nb\0").unwrap().len(), 1);
    assert!(checked(&batch, Some(1), b"").unwrap().is_empty());
    for bytes in [b"tracked".as_slice(), b"other\0", b"tracked\0tracked\0"] {
        assert!(checked(&batch, Some(0), bytes).is_none());
    }
    assert!(checked(&batch, Some(128), b"tracked\0").is_none());
}
