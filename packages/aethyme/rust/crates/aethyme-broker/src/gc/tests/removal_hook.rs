//! A hook that disturbs a removal at its first unlink.

use super::*;
use std::cell::RefCell;

pub(super) enum ArtifactSweepTestMutation {
    InterruptAfterFirstUnlink {
        path: PathBuf,
        attempts: usize,
    },
    RewriteFileBeforeRemoval {
        path: PathBuf,
        file: PathBuf,
        contents: String,
        fired: bool,
    },
    #[cfg(unix)]
    ReplaceDirectoryWithSymlink {
        trigger_path: PathBuf,
        replaced_path: PathBuf,
        moved_to: PathBuf,
        referent: PathBuf,
        fired: bool,
    },
    RunBeforeRemoval {
        path: PathBuf,
        action: Option<Box<dyn FnOnce()>>,
    },
}

std::thread_local! {
    // Observe the real launch boundary without bypassing test suppression
    // or spawning detached processes in the test runner.
    pub(in crate::gc) static ARTIFACT_WORKER_ADMISSION_ATTEMPTS: RefCell<Vec<bool>> =
        const { RefCell::new(Vec::new()) };
    pub(super) static ARTIFACT_SWEEP_TEST_MUTATION_INTERRUPT: RefCell<Option<ArtifactSweepTestMutation>> =
        const { RefCell::new(None) };
    // Host deleter lock directory for this test thread; `None` keeps
    // worker tests off any real host state directory.
    pub(in crate::gc) static HOST_DELETER_DIRECTORY: RefCell<Option<PathBuf>> =
        const { RefCell::new(None) };
}

pub(super) struct ArtifactSweepTestMutationInterrupt {
    pub(super) previous: Option<ArtifactSweepTestMutation>,
}

impl ArtifactSweepTestMutationInterrupt {
    pub(super) fn after_first_unlink(path: &Path) -> Self {
        let previous = ARTIFACT_SWEEP_TEST_MUTATION_INTERRUPT.with(|state| {
            state.replace(Some(ArtifactSweepTestMutation::InterruptAfterFirstUnlink {
                path: path.to_path_buf(),
                attempts: 0,
            }))
        });
        Self { previous }
    }

    pub(super) fn rewrite_file_before_removal(path: &Path, file: &Path, contents: &str) -> Self {
        let previous = ARTIFACT_SWEEP_TEST_MUTATION_INTERRUPT.with(|state| {
            state.replace(Some(ArtifactSweepTestMutation::RewriteFileBeforeRemoval {
                path: path.to_path_buf(),
                file: file.to_path_buf(),
                contents: contents.to_owned(),
                fired: false,
            }))
        });
        Self { previous }
    }

    #[cfg(unix)]
    pub(super) fn replace_directory_with_symlink(
        trigger_path: &Path,
        replaced_path: &Path,
        moved_to: &Path,
        referent: &Path,
    ) -> Self {
        let previous = ARTIFACT_SWEEP_TEST_MUTATION_INTERRUPT.with(|state| {
            state.replace(Some(
                ArtifactSweepTestMutation::ReplaceDirectoryWithSymlink {
                    trigger_path: trigger_path.to_path_buf(),
                    replaced_path: replaced_path.to_path_buf(),
                    moved_to: moved_to.to_path_buf(),
                    referent: referent.to_path_buf(),
                    fired: false,
                },
            ))
        });
        Self { previous }
    }
}

impl Drop for ArtifactSweepTestMutationInterrupt {
    fn drop(&mut self) {
        let previous = self.previous.take();
        ARTIFACT_SWEEP_TEST_MUTATION_INTERRUPT.with(|state| {
            state.replace(previous);
        });
    }
}

pub(in crate::gc) fn before_gc_artifact_removal_mutation(path: &Path) -> std::io::Result<()> {
    ARTIFACT_SWEEP_TEST_MUTATION_INTERRUPT.with(|state| {
        let mut state = state.borrow_mut();
        let Some(mutation) = state.as_mut() else {
            return Ok(());
        };
        match mutation {
            ArtifactSweepTestMutation::InterruptAfterFirstUnlink {
                path: target,
                attempts,
            } if target.as_path() == path => {
                *attempts += 1;
                if *attempts >= 2 {
                    Err(std::io::Error::new(
                        std::io::ErrorKind::Interrupted,
                        "test hook stopped after the first cache unlink",
                    ))
                } else {
                    Ok(())
                }
            }
            ArtifactSweepTestMutation::RewriteFileBeforeRemoval {
                path: target,
                file,
                contents,
                fired,
            } if target.as_path() == path && !*fired => {
                *fired = true;
                std::fs::write(file, contents.as_bytes())
            }
            #[cfg(unix)]
            ArtifactSweepTestMutation::ReplaceDirectoryWithSymlink {
                trigger_path: target,
                replaced_path,
                moved_to,
                referent,
                fired,
            } if target.as_path() == path && !*fired => {
                *fired = true;
                std::fs::rename(replaced_path.as_path(), moved_to.as_path())?;
                std::os::unix::fs::symlink(referent.as_path(), replaced_path.as_path())
            }
            ArtifactSweepTestMutation::RunBeforeRemoval {
                path: target,
                action,
            } if target.as_path() == path => {
                if let Some(action) = action.take() {
                    action();
                }
                Ok(())
            }
            _ => Ok(()),
        }
    })
}
