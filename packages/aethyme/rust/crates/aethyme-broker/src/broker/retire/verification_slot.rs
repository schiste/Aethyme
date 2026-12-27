//! Moving a verification slot into the trash.

use super::*;

impl Broker {
    /// [`Self::trash_verification_slot`] for slots released while the
    /// broker's store is lent to the gates: the gates pass their store in.
    /// The repository handle is opened only when a slot is trashed.
    pub(crate) fn verification_slot_trasher(
        &self,
        session_id: i64,
    ) -> impl Fn(&crate::BrokerStore, &Path) -> bool + use<> {
        self.verification_slot_trasher_with_temporary_root(
            session_id,
            std::env::temp_dir().join("aethyme-run"),
        )
    }

    /// [`Self::verification_slot_trasher`] with the temporary-directory slot
    /// fallback named explicitly (tests place slots there).
    pub(super) fn verification_slot_trasher_with_temporary_root(
        &self,
        session_id: i64,
        temporary_root: PathBuf,
    ) -> impl Fn(&crate::BrokerStore, &Path) -> bool + use<> {
        let main_root = self.main_root.clone();
        let common_dir = self
            .main_git_common_dir()
            .map_err(|error| error.to_string());
        move |store: &crate::BrokerStore, slot: &Path| match GitRepo::discover(&main_root) {
            Ok(repo) => trash_verification_slot_in(
                &repo,
                common_dir.clone(),
                store,
                slot,
                session_id,
                &temporary_root,
            ),
            Err(_) => {
                crate::phase_telemetry::add(
                    "verification_slot_trash_fell_back_to_git",
                    std::time::Duration::ZERO,
                );
                false
            }
        }
    }

    /// [`Self::trash_verification_slot`] with the temporary-directory slot
    /// fallback named explicitly (tests place slots there).
    pub(super) fn trash_verification_slot_with_temporary_root(
        &self,
        slot: &Path,
        session_id: i64,
        temporary_root: &Path,
    ) -> bool {
        trash_verification_slot_in(
            &self.repo,
            self.main_git_common_dir()
                .map_err(|error| error.to_string()),
            self.store_ref(),
            slot,
            session_id,
            temporary_root,
        )
    }
}
