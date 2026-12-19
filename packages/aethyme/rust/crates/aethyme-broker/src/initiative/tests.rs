use super::*;
use media::content;
use std::fs;

#[test]
fn shared_recording_is_lazy_and_verified() {
    let scratch = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let mut item = Initiative {
        owner_session: 7,
        revision: 1,
        objective: "Migrate".into(),
        scope: vec!["export".into()],
        milestones: vec![],
        status: Status::Active,
        visibility: Visibility::Restricted,
        retention: Retention::Protected,
        artifacts: vec![],
        closure: None,
    };
    for (kind, bytes) in [
        (MediaKind::Diagram, "dots"),
        (MediaKind::Trace, "times"),
        (MediaKind::Screenshot, "pixels"),
        (MediaKind::Recording, "audio"),
        (MediaKind::Recording, "audio"),
    ] {
        let (sha256, bytes) =
            content::put(scratch.path(), dir.path(), bytes.as_bytes(), 12).unwrap();
        item.artifacts.push(Artifact {
            kind,
            sha256,
            bytes,
            visibility: item.visibility,
            retention: item.retention,
            summary: "review".into(),
        });
    }
    assert!(item.summary(Visibility::Public).is_none());
    let report = item.summary(Visibility::Restricted).unwrap();
    assert_eq!(report.logical_bytes - report.unique_bytes, 5);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 4);
    let recording = &item.artifacts[3];
    assert_eq!(content::read(dir.path(), recording, 10).unwrap(), b"audio");
    assert!(content::read(dir.path(), recording, 4).is_err());
    let path = dir.path().join(&recording.sha256);
    fs::write(&path, "other").unwrap();
    assert!(content::read(dir.path(), recording, 10).is_err());
    fs::remove_file(path).unwrap();
    assert_eq!(
        content::read(dir.path(), recording, 10).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    assert!(item.summary(Visibility::Private).is_some());
    assert!(content::put(scratch.path(), dir.path(), "large".as_bytes(), 3).is_err());
}
