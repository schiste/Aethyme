//! The directories a pass may act in.

use super::*;

/// Validate one root; a missing directory is silently absent, any other
/// failure is a path-free warning.
fn validated(path: Option<PathBuf>, what: &str, warnings: &mut Vec<String>) -> Option<Root> {
    let path = path?;
    match Root::open(&path) {
        Ok(root) => Some(root),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            warnings.push(format!(
                "the {what} failed validation and is skipped: {error}"
            ));
            None
        }
    }
}

impl Roots {
    pub(super) fn open(
        environment: &Environment,
        layout: &providers::Layout,
        warnings: &mut Vec<String>,
    ) -> Self {
        let state = match super::super::ensure_private_directory(&environment.host_dir) {
            Ok(()) => validated(
                Some(environment.host_dir.clone()),
                "transcript state directory",
                warnings,
            ),
            Err(error) => {
                warnings.push(format!(
                    "cannot create the transcript state directory: {error}"
                ));
                None
            }
        };
        let codex = validated(layout.codex_home.clone(), "Codex home", warnings);
        let codex_archive = match (&codex, layout.codex_archived()) {
            (Some(_), Some(archived)) => match super::super::archive_root::followed(&archived) {
                Ok(root) => root,
                Err(error) => {
                    warnings.push(format!(
                        "the Codex archive directory failed validation and is skipped: {error}"
                    ));
                    None
                }
            },
            _ => None,
        };
        Self {
            codex,
            codex_archive,
            claude: validated(
                layout.claude_projects(),
                "Claude projects directory",
                warnings,
            ),
            state,
        }
    }

    /// The source and destination roots for `transcript`. A Codex source
    /// already inside a followed archive directory is read beneath it.
    pub(super) fn for_transcript(&self, transcript: &Transcript) -> Option<(&Root, &Root)> {
        match transcript.provider {
            Provider::Codex => self.codex.as_ref().map(|codex| {
                let archive = self.codex_archive.as_ref();
                let source = archive
                    .filter(|root| root.contains(&transcript.path))
                    .unwrap_or(codex);
                (source, archive.unwrap_or(codex))
            }),
            Provider::Claude => self.claude.as_ref().zip(self.state.as_ref()),
        }
    }

    pub(super) fn all(&self) -> Vec<&Root> {
        // The archive root first: its paths also lie lexically beneath the
        // Codex home, whose confinement would refuse them.
        [&self.codex_archive, &self.codex, &self.claude, &self.state]
            .into_iter()
            .filter_map(Option::as_ref)
            .collect()
    }
}
