//! The toolchain versions repositories pin.

use super::*;

/// Whether `text` names `version` itself, not a longer number around it.
pub fn names(text: &str, version: &str) -> bool {
    let digit = |byte: Option<&u8>| byte.is_some_and(u8::is_ascii_digit);
    text.match_indices(version).any(|(at, _)| {
        let (before, after) = (
            &text.as_bytes()[..at],
            &text.as_bytes()[at + version.len()..],
        );
        // A dot joins only with a digit beyond it; one that ends a sentence
        // does not.
        let joined_before = digit(before.last())
            || (before.last() == Some(&b'.') && digit(before.iter().rev().nth(1)));
        let joined_after =
            digit(after.first()) || (after.first() == Some(&b'.') && digit(after.get(1)));
        !joined_before && !joined_after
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
        // Where a link leads is not known here, so neither is what it pins.
        if std::fs::symlink_metadata(path).is_ok_and(|found| found.is_symlink()) {
            return Err(format!("{} is a link", path.display()));
        }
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
