use super::SessionOperationContext;
use std::io::{self, Write};
use std::path::Path;

pub(super) fn persist(context: &SessionOperationContext, result: &serde_json::Value) -> bool {
    let _span = crate::phase_telemetry::span("knowledge_review_packet");
    let Ok(broker) = crate::Broker::open_snapshot(&context.main_root) else {
        return false;
    };
    let Some(path) = broker.session_scratch_dir(context.session_id) else {
        return false;
    };
    write_packet(&path, result).is_ok()
}
fn write_packet(root: &Path, value: &serde_json::Value) -> io::Result<()> {
    if root.is_symlink() || !root.is_dir() {
        return Err(io::Error::other("invalid session scratch"));
    }
    let path = root.join("knowledge-review.json");
    if path.is_symlink() {
        return Err(io::Error::other("invalid review destination"));
    }
    let bytes = serde_json::to_vec(value)?;
    if bytes.len() > 65536 {
        return Err(io::Error::other("oversized review packet"));
    }
    let mut pending = tempfile::NamedTempFile::new_in(root)?;
    pending.write_all(&bytes)?;
    pending.persist(path)?;
    Ok(())
}
#[test]
fn replace_complete_packet_and_refuse_oversized_results() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("knowledge-review.json");
    for revision in ["r1", "r2"] {
        let v = serde_json::json!({"revision":revision});
        write_packet(tmp.path(), &v).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), v.to_string().as_bytes());
    }
    assert!(write_packet(tmp.path(), &serde_json::json!("x".repeat(65537))).is_err());
    assert_eq!(
        std::fs::read_to_string(path).unwrap(),
        r#"{"revision":"r2"}"#
    );
}
#[cfg(unix)]
#[test]
fn never_follow_a_redirected_destination() {
    let tmp = tempfile::tempdir().unwrap();
    let other = tmp.path().join("unrelated");
    std::os::unix::fs::symlink(&other, tmp.path().join("knowledge-review.json")).unwrap();
    assert!(write_packet(tmp.path(), &serde_json::json!({})).is_err());
    assert!(!other.exists());
}
