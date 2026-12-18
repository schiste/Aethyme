//! Old toolchains: exact-version Rust toolchains (`~/.rustup/toolchains`) and
//! Volta Node images (`~/.volta/tools/image/node`) nothing names or runs.
//!
//! Both are downloads their managers can fetch again, so a wrong removal costs
//! a download, not data; what is not a download is kept. A version goes only
//! when every one of these was read and cleared it: the managers' own
//! defaults, the pins and scripts of every repository recorded on this host,
//! and the files running processes have open. Evidence that cannot be read
//! keeps everything.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use super::rules::{self, Candidate, Discovery, Removal, RuleId};
use super::scratch::Cwds;

/// What could need a toolchain, each part as read or why it was not.
pub struct Evidence {
    /// Every text that names versions, joined.
    pub pins: Result<String, String>,
    /// Executables, libraries and working directories of running processes.
    pub open: Cwds,
}

/// Lines that name a toolchain, by the files they are read from.
const PIN_SEARCHES: &[(&str, &[&str])] = &[
    (
        "[0-9]+\\.[0-9]+|nightly-",
        &[
            "*rust-toolchain",
            "*rust-toolchain.toml",
            "*.nvmrc",
            "*.node-version",
            "*.tool-versions",
            "*mise.toml",
        ],
    ),
    ("\"node\"[[:space:]]*:", &["*package.json"]),
    (
        "cargo \\+|rustup |RUSTUP_TOOLCHAIN|volta ",
        &["*.sh", "*.yml", "*.yaml", "*Makefile", "*justfile"],
    ),
];

/// Whether `text` names `version` itself, not a longer number around it.
pub fn names(text: &str, version: &str) -> bool {
    let joins = |byte: Option<&u8>| byte.is_some_and(|b| b.is_ascii_digit() || *b == b'.');
    text.match_indices(version).any(|(at, _)| {
        let bytes = text.as_bytes();
        !joins(at.checked_sub(1).and_then(|before| bytes.get(before)))
            && !joins(bytes.get(at + version.len()))
    })
}

/// Read the pins: rustup's and Volta's own settings, then one bounded
/// `git grep` per search in each repository. `recorded` also lists
/// repositories that are gone; one on a volume that is not mounted could pin
/// anything, so it makes the answer unknown.
pub fn pins(
    home: &Path,
    repositories: &[PathBuf],
    recorded: &[PathBuf],
    git: &Path,
    deadline: Instant,
) -> Result<String, String> {
    use crate::bounded_output::{LimitedOutput, output_limited_in_owned_group};
    let _span = crate::phase_telemetry::span("host_janitor_toolchain_pins");
    for path in recorded {
        let mut parts = path.components().skip(1);
        if parts
            .next()
            .is_some_and(|part| part.as_os_str() == "Volumes")
            && let Some(volume) = parts.next()
            && !Path::new("/Volumes").join(volume).exists()
        {
            return Err(format!(
                "volume {} is not mounted",
                volume.as_os_str().to_string_lossy()
            ));
        }
    }
    let mut text = String::new();
    let user = home.join(".volta/tools/user");
    let mut settings = vec![
        home.join(".rustup/settings.toml"),
        user.join("platform.json"),
    ];
    let mut folders = vec![user.join("packages")];
    while let Some(folder) = folders.pop() {
        let entries = match std::fs::read_dir(&folder) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(format!("{}: {error}", folder.display())),
        };
        for entry in entries {
            let entry = entry.map_err(|error| format!("{}: {error}", folder.display()))?;
            // Package scopes (`@openai/`) are one level of folders.
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                folders.push(entry.path());
            } else {
                settings.push(entry.path());
            }
        }
    }
    for path in settings {
        match std::fs::read_to_string(&path) {
            Ok(found) => text.push_str(&found),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("{}: {error}", path.display())),
        }
        text.push('\n');
    }
    for repository in repositories {
        for (pattern, paths) in PIN_SEARCHES {
            let left = deadline.saturating_duration_since(Instant::now());
            let mut command = Command::new(git);
            command
                .current_dir(repository)
                .args(["grep", "-hI", "--no-color", "-E", "-e", pattern, "--"])
                .args(*paths);
            let found = output_limited_in_owned_group(
                &mut command,
                left.min(Duration::from_secs(20)),
                4 * 1024 * 1024,
            );
            match found {
                // 1 is "no line matched".
                Ok(LimitedOutput::Completed(output))
                    if matches!(output.status.code(), Some(0 | 1)) =>
                {
                    text.push_str(&String::from_utf8_lossy(&output.stdout));
                }
                _ => return Err(format!("pins unreadable in {}", repository.display())),
            }
            text.push('\n');
        }
    }
    Ok(text)
}

/// Propose the toolchains nothing needs. `evidence` is read only when there
/// is something old enough to judge.
pub fn discover(
    home: &Path,
    cutoff_ms: u64,
    deadline: Instant,
    evidence: &mut dyn FnMut() -> Evidence,
    out: &mut Discovery,
) {
    let _span = crate::phase_telemetry::span("host_janitor_toolchains");
    let exact = |version: &str| {
        version.split('.').count() == 3
            && version
                .split('.')
                .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
    };
    let mut old: Vec<(RuleId, PathBuf, PathBuf, String)> = Vec::new();
    for (rule, root) in [
        (RuleId::RustToolchain, home.join(".rustup/toolchains")),
        (RuleId::NodeImage, home.join(".volta/tools/image/node")),
    ] {
        // `child_directories` leaves out links: `rustup toolchain link`
        // builds are the owner's, not downloads.
        for (name, path) in rules::child_directories(&root) {
            let version = if rule == RuleId::NodeImage {
                Some(name.clone()).filter(|name| exact(name))
            } else if let Some(dated) = name.strip_prefix("nightly-") {
                // `nightly-2026-01-31-<host>`; plain `nightly-<host>` follows
                // its channel and stays.
                dated
                    .get(..10)
                    .filter(|date| date.bytes().filter(u8::is_ascii_digit).count() == 8)
                    .map(|date| format!("nightly-{date}"))
            } else {
                name.split_once('-')
                    .map(|(version, _)| version.to_string())
                    .filter(|version| exact(version))
            };
            let Some(version) = version else {
                out.skip(rule, &path, "not_an_exact_version");
                continue;
            };
            // Globally installed packages live in the image; a new download
            // of Node would not bring them back.
            let global = rules::child_directories(&path.join("lib/node_modules"))
                .into_iter()
                .any(|(name, _)| !matches!(name.as_str(), "npm" | "corepack"));
            if rule == RuleId::NodeImage && global {
                out.skip(rule, &path, "holds_global_packages");
            } else if rules::shallow_recency(&path).is_none_or(|newest| newest >= cutoff_ms) {
                out.skip(rule, &path, "installed_recently");
            } else {
                old.push((rule, root.clone(), path, version));
            }
        }
    }
    if old.is_empty() {
        return;
    }
    let evidence = evidence();
    for (rule, root, path, version) in old {
        let reason = match (&evidence.pins, &evidence.open) {
            (Err(why), _) => Some(format!("pins_unknown: {why}")),
            (_, Cwds::Unknown(why)) => Some(format!("processes_unknown: {why}")),
            (Ok(pins), _) if names(pins, &version) => Some("named_by_a_pin".into()),
            (_, Cwds::Known(open)) if open.iter().any(|file| file.starts_with(&path)) => {
                Some("in_use".into())
            }
            _ => None,
        };
        if let Some(reason) = reason {
            out.skip(rule, &path, reason);
            continue;
        }
        match rules::walk(&path, u64::MAX, deadline, rules::WALK_ENTRY_LIMIT, &|_| {
            None
        }) {
            Ok(walked) => out.candidates.push(Candidate {
                rule,
                root,
                path,
                bytes: walked.total_bytes,
                files: walked.total_files,
                cutoff_ms,
                removal: Removal::Entry,
            }),
            Err(stop) => {
                out.deadline_hit |= stop == rules::WalkStop::Deadline;
                out.skip(rule, &path, stop.reason());
            }
        }
    }
}
