//! Setup and repair commands: what they write, byte for byte, and that a
//! refusal writes nothing. Each command runs in a child with its own `HOME`.

use std::path::{Path, PathBuf};

use super::child_tests::{Host, Run};

/// Run `args` and require a refusal with this exit code and message.
pub(super) fn refused(host: &Host, args: &[&str], code: i32, message: &str) -> Run {
    let run = host.run(args);
    assert_eq!(run.code, Some(code), "{args:?}: {}", run.stderr);
    assert!(run.stderr.contains(message), "{args:?}: {}", run.stderr);
    assert_eq!(run.stdout, "", "{args:?}");
    run
}

/// Run `args` and require success.
pub(super) fn succeeded(host: &Host, args: &[&str]) -> Run {
    let run = host.run(args);
    assert_eq!(run.code, Some(0), "{args:?}: {}{}", run.stdout, run.stderr);
    run
}

pub(super) fn read(path: &Path) -> Vec<u8> {
    std::fs::read(path).unwrap()
}

/// The files of the repair backup directory.
pub(super) fn backups(host: &Host) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(host.state.join("mcp/repair-backups"))
        .map(|entries| entries.map(|entry| entry.unwrap().path()).collect())
        .unwrap_or_default();
    found.sort();
    found
}
