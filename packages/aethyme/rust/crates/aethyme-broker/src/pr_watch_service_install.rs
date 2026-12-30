//! Install exact reviewed service files without loading or replacing a service.

use crate::pr_watch_service::{Plan, script_contents};
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read, Seek, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};

mod claims;
mod files;
mod install;
pub(crate) mod lifecycle;
mod missing_program;
mod publish;
mod rebind;
mod replace;
mod update_refresh;

pub(crate) use claims::claim_installer;
pub(crate) use claims::claim_service_directory;
use files::directory;
use files::ensure_directories;
pub(crate) use files::existing;
use files::private_file;
pub(crate) use install::install;
pub(crate) use install::install_exact_files;
pub(crate) use install::install_exact_files_claimed;
pub(crate) use missing_program::missing_program;
use publish::publish;
#[cfg(test)]
use publish::publish_with_hook;
#[cfg(target_os = "macos")]
pub(crate) use update_refresh::refresh_for_update;

const MAX_FILE_BYTES: u64 = 64 * 1024;

const SCRATCH: &str = ".install.pending";

fn invalid(message: &str) -> io::Error {
    io::Error::other(message)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    pub(crate) fn fixture() -> (tempfile::TempDir, Plan) {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("private home");
        let repo = root.path().join("repo '& < >");
        fs::create_dir(&home).unwrap();
        fs::create_dir(&repo).unwrap();
        let binary = root.path().join("synthetic broker");
        fs::write(&binary, b"fixture executable").unwrap();
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
        // SAFETY: geteuid takes no pointers and only observes this process uid.
        let uid = unsafe { libc::geteuid() };
        let plan = Plan::new(
            &repo,
            "12345678-1234-4123-8123-123456789abc",
            &home,
            &binary,
            &binary,
            300,
            uid,
        )
        .unwrap();
        (root, plan)
    }

    #[test]
    fn confirmation_and_recomputed_identity_precede_any_filesystem_write() {
        let (_root, mut plan) = fixture();
        assert!(install(&plan, "wrong").is_err());
        assert!(!plan.directory.exists());
        plan.unit.push_str("forged unit");
        assert!(install(&plan, &plan.digest).is_err());
        assert!(!plan.directory.exists());
    }

    #[test]
    fn install_is_idempotent_and_never_executes_the_fixture_binary() {
        let (_root, plan) = fixture();
        let created = install(&plan, &plan.digest).unwrap();
        assert_eq!(created.len(), 4);
        assert_eq!(fs::read_to_string(&plan.unit_path).unwrap(), plan.unit);
        assert!(plan.unit.contains("<key>RunAtLoad</key><false/>"));
        for (name, content) in script_contents() {
            let path = plan.directory.join(name);
            assert_eq!(fs::read_to_string(&path).unwrap(), content);
            assert_eq!(path.metadata().unwrap().mode() & 0o777, 0o600);
        }
        assert!(install(&plan, &plan.digest).unwrap().is_empty());
        assert!(!plan.directory.join(SCRATCH).exists());
        assert_eq!(plan.directory.read_dir().unwrap().count(), 4);
    }

    #[test]
    fn differing_unit_and_helper_files_are_preserved() {
        let (_root, plan) = fixture();
        install(&plan, &plan.digest).unwrap();
        fs::write(&plan.unit_path, b"operator unit").unwrap();
        assert!(install(&plan, &plan.digest).is_err());
        assert_eq!(fs::read(&plan.unit_path).unwrap(), b"operator unit");
        let helper = plan.directory.join("aethyme-pr-monitor.py");
        fs::write(&helper, b"operator helper").unwrap();
        assert!(install(&plan, &plan.digest).is_err());
        assert_eq!(fs::read(helper).unwrap(), b"operator helper");
    }

    #[test]
    fn linked_parent_directory_is_refused_without_touching_its_target() {
        let (root, plan) = fixture();
        let elsewhere = root.path().join("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        symlink(&elsewhere, plan.home.join("Library")).unwrap();
        assert!(install(&plan, &plan.digest).is_err());
        assert_eq!(elsewhere.read_dir().unwrap().count(), 0);
    }

    #[test]
    fn exact_two_link_publication_is_recovered_and_unknown_links_are_refused() {
        let (_root, plan) = fixture();
        let root = ensure_directories(
            &plan.home,
            plan.directory.strip_prefix(&plan.home).unwrap(),
            plan.uid,
            true,
        )
        .unwrap();
        let scratch = root.join(SCRATCH);
        let target = root.join("fixture");
        let error = publish_with_hook(&target, b"expected", &root, plan.uid, || {
            Err(invalid("simulated interruption after durable link"))
        })
        .unwrap_err();
        assert!(error.to_string().contains("simulated interruption"));
        assert_eq!(target.metadata().unwrap().nlink(), 2);
        assert_eq!(fs::read(&scratch).unwrap(), b"expected");
        assert!(!publish(&target, b"expected", &root, plan.uid).unwrap());
        assert!(!scratch.exists());
        assert_eq!(target.metadata().unwrap().nlink(), 1);
        fs::hard_link(&target, root.join("foreign-link")).unwrap();
        assert!(publish(&target, b"expected", &root, plan.uid).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"expected");
    }

    #[test]
    fn scratch_links_and_active_installers_are_refused_without_truncation() {
        let (_root, plan) = fixture();
        install(&plan, &plan.digest).unwrap();
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .open(plan.directory.join(".install.lock"))
            .unwrap();
        let claim = crate::file_lock::ExclusiveFileLock::try_acquire(lock)
            .unwrap()
            .unwrap();
        assert_eq!(
            install(&plan, &plan.digest).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        drop(claim);
        let sentinel = plan.directory.join("sentinel");
        fs::write(&sentinel, b"untouched").unwrap();
        fs::set_permissions(&sentinel, fs::Permissions::from_mode(0o600)).unwrap();
        let scratch = plan.directory.join(SCRATCH);
        symlink(&sentinel, &scratch).unwrap();
        assert!(
            publish(
                &plan.directory.join("missing"),
                b"replacement",
                &plan.directory,
                plan.uid
            )
            .is_err()
        );
        assert_eq!(fs::read(&sentinel).unwrap(), b"untouched");
        fs::remove_file(scratch).unwrap();
        fs::hard_link(&sentinel, plan.directory.join(SCRATCH)).unwrap();
        assert!(
            publish(
                &plan.directory.join("missing"),
                b"replacement",
                &plan.directory,
                plan.uid
            )
            .is_err()
        );
        assert_eq!(fs::read(sentinel).unwrap(), b"untouched");
    }
}
