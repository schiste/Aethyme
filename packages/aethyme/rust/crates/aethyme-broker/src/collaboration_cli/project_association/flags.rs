//! Parsing flags and locating the repository.

use super::*;

pub(super) fn parse_peer_flags(rest: &[&str]) -> Result<(PathBuf, bool), Failure> {
    let mut peer = None;
    let mut write = false;
    let mut index = 0;
    while index < rest.len() {
        match rest[index] {
            "--peer-repo" => {
                if peer.is_some() {
                    return Err(Failure::usage("duplicate --peer-repo"));
                }
                peer = Some(PathBuf::from(
                    *rest
                        .get(index + 1)
                        .ok_or_else(|| Failure::usage("--peer-repo needs a path"))?,
                ));
                index += 2;
            }
            "--write" => {
                if write {
                    return Err(Failure::usage("duplicate --write"));
                }
                write = true;
                index += 1;
            }
            flag if flag.starts_with("--") => {
                return Err(Failure::usage(format!("unknown flag {flag}")));
            }
            _ => return Err(Failure::usage("unexpected project association argument")),
        }
    }
    let peer =
        peer.ok_or_else(|| Failure::usage("project association requires --peer-repo <path>"))?;
    Ok((peer, write))
}

pub(super) fn parse_confirm_flags(rest: &[&str]) -> Result<(PathBuf, RecordId), Failure> {
    let mut peer = None;
    let mut confirmed = None;
    let mut index = 0;
    while index < rest.len() {
        match rest[index] {
            "--peer-repo" => {
                if peer.is_some() {
                    return Err(Failure::usage("duplicate --peer-repo"));
                }
                peer = Some(PathBuf::from(
                    *rest
                        .get(index + 1)
                        .ok_or_else(|| Failure::usage("--peer-repo needs a path"))?,
                ));
                index += 2;
            }
            "--confirm" => {
                if confirmed.is_some() {
                    return Err(Failure::usage("duplicate --confirm"));
                }
                let value = *rest
                    .get(index + 1)
                    .ok_or_else(|| Failure::usage("--confirm needs an association RecordId"))?;
                confirmed = Some(
                    RecordId::parse(value).map_err(|error| Failure::usage(error.to_string()))?,
                );
                index += 2;
            }
            flag if flag.starts_with("--") => {
                return Err(Failure::usage(format!("unknown flag {flag}")));
            }
            _ => return Err(Failure::usage("unexpected project association argument")),
        }
    }
    Ok((
        peer.ok_or_else(|| {
            Failure::usage("project association confirm requires --peer-repo <path>")
        })?,
        confirmed.ok_or_else(|| {
            Failure::usage("project association confirm requires --confirm <record-id>")
        })?,
    ))
}

pub(crate) fn repository_roots(path: &Path) -> Result<(PathBuf, PathBuf), Failure> {
    let repository = crate::git::GitRepo::discover(path).map_err(|error| {
        Failure::refused(
            "not_a_repository",
            format!("{}: {error}", path.display()),
            "pass the root of an independently enrolled Git repository",
        )
    })?;
    let worktree = repository.root().to_path_buf();
    let main_root = repository.main_root().map_err(|error| {
        Failure::refused(
            "not_a_repository",
            format!("{}: {error}", path.display()),
            "pass the root of an independently enrolled Git repository",
        )
    })?;
    Ok((worktree, main_root))
}

pub(super) fn now_ms() -> Result<i64, Failure> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| Failure::domain("clock", error.to_string()))?
        .as_millis()
        .try_into()
        .map_err(|_| {
            Failure::domain(
                "clock",
                "system timestamp exceeds SQLite integer range".into(),
            )
        })
}
