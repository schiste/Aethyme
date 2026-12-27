//! Removing temporary files Git left behind.

use super::*;

impl crate::Broker {
    /// The pack temp file rule on this repository's object store.
    pub(crate) fn remove_stale_pack_temp_files(&self) -> RuleSummary {
        let mut rule = RuleSummary::default();
        let Ok(common) = self.repo_handle().git_common_dir() else {
            rule.ran = true;
            rule.skip("git_directory_unreadable");
            return rule;
        };
        crate::pack_temp_files::remove_stale(
            &common.join("objects").join("pack"),
            std::time::SystemTime::now(),
            crate::pack_temp_files::MIN_AGE,
            crate::pack_temp_files::FILES_PER_PASS,
        )
    }

    /// The private index file rule: `<common>/aethyme-broker/indexes/*`
    /// older than 24 hours.
    pub(crate) fn remove_stale_index_files(&self) -> RuleSummary {
        let mut rule = RuleSummary::default();
        let Ok(common) = self.repo_handle().git_common_dir() else {
            rule.ran = true;
            rule.skip("git_directory_unreadable");
            return rule;
        };
        crate::index_temp_files::remove_stale(
            &common.join("aethyme-broker").join("indexes"),
            std::time::SystemTime::now(),
            crate::index_temp_files::MIN_AGE,
            crate::index_temp_files::FILES_PER_PASS,
        )
    }
}
