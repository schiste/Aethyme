//! Whether a session's work is already represented on the default branch.

use super::*;

impl Broker {
    /// The local default branch and its tip, resolved offline from
    /// `origin/HEAD`, which is written at clone time. Guessing a branch name
    /// would be worse than refusing: it would silently reconcile the wrong ref.
    /// Look for the default-branch commit that carried a session's work.
    ///
    /// Read-only. The answer is computed from content against fixed historical
    /// commits, so it is stable: re-running after the branch advances gives the
    /// same verdict, which is what makes it worth recording.
    pub fn scan_session_representation(
        &mut self,
        session_id: i64,
    ) -> Result<RepresentationScan, BrokerOpError> {
        let session = self.store().session(session_id)?;
        let worktree_path = PathBuf::from(&session.worktree_path);
        let checkout = GitRepo::discover(&worktree_path)?;
        let head = checkout.head_commit()?;
        let (branch, branch_ref, branch_tip) = self.default_branch_tip()?;
        // Landed work reaches the remote first, and the ship lane deliberately
        // leaves the local default branch where it was -- every publication
        // prints "Local main unchanged". Searching only the local ref therefore
        // excludes exactly the commits a squash-merged session is looking for:
        // on this machine that search examined zero commits while twenty-three
        // sat on the remote-tracking ref (#222).
        let (branch_ref, branch_tip) = self
            .remote_tracking_default_branch(&branch, &branch_tip)
            .unwrap_or((branch_ref, branch_tip));

        // Where the head diverged from the branch, as the cleanup audit and
        // plan measure it, so the three cannot disagree about which commits
        // this checkout holds (#408).
        let base = crate::landing_base(&checkout, &head, &branch_tip)?;

        let content = crate::session_content(&checkout, &base, &head)?;
        let search = crate::find_landing(
            &checkout,
            &content,
            &branch_tip,
            crate::representation::DEFAULT_SEARCH_CAP,
        )?;
        let representing = search.landing().map(|landing| landing.commit.clone());
        let digest = crate::representation_plan_digest(session_id, &head, representing.as_deref());

        Ok(RepresentationScan {
            session_id,
            session_head: head.clone(),
            base,
            branch,
            branch_ref,
            branch_tip,
            changed_paths: content.paths.keys().cloned().collect(),
            search,
            existing: self.store().session_representation(session_id, &head)?,
            digest,
        })
    }

    /// Persist a scan's verdict, bound to the digest of the plan that was shown.
    ///
    /// The digest covers the session, the exact head, and the representing
    /// commit, so a confirmation cannot be replayed against a session that has
    /// since committed more work.
    pub fn record_session_representation(
        &mut self,
        session_id: i64,
        confirm: &str,
    ) -> Result<RepresentationScan, BrokerOpError> {
        let scan = self.scan_session_representation(session_id)?;
        if confirm != scan.digest {
            return Err(BrokerOpError::RepresentationUnavailable {
                reason: format!(
                    "confirmation {confirm} does not match plan digest {}; re-run the scan and confirm the digest it prints",
                    scan.digest
                ),
            });
        }
        if !scan.search.represented() {
            return Err(BrokerOpError::RepresentationUnavailable {
                reason: format!(
                    "session {session_id} is not represented on {}; nothing to record",
                    scan.branch
                ),
            });
        }

        let (representing, evidence) = match &scan.search.outcome {
            crate::LandingOutcome::Landed(landing) => (
                Some(landing.commit.clone()),
                format!(
                    "{} path(s) match {} — {}",
                    landing.paths,
                    &landing.commit[..12.min(landing.commit.len())],
                    landing.subject
                ),
            ),
            _ => (
                None,
                format!("{} already holds the session's net content", scan.branch),
            ),
        };

        self.persist_representation(
            &scan,
            crate::types::RepresentationDiscovery::HistoryWalk,
            None,
            representing,
            evidence,
        )?;
        self.scan_session_representation(session_id)
    }

    pub(in super::super) fn persist_representation(
        &mut self,
        scan: &RepresentationScan,
        discovery: crate::types::RepresentationDiscovery,
        pr_number: Option<i64>,
        representing_commit: Option<String>,
        evidence: String,
    ) -> Result<(), BrokerOpError> {
        let paths_json = serde_json::to_string(&scan.changed_paths).map_err(|source| {
            BrokerOpError::RepresentationUnavailable {
                reason: format!("cannot encode the session's changed paths: {source}"),
            }
        })?;
        self.store()
            .record_session_representation(&crate::types::NewSessionRepresentation {
                session_id: scan.session_id,
                session_head: scan.session_head.clone(),
                representing_commit,
                representing_ref: scan.branch_ref.clone(),
                discovery,
                pr_number,
                paths_json,
                evidence,
            })?;
        Ok(())
    }

    /// Record representation observed at merge time, for the session whose
    /// branch a just-merged pull request carried.
    ///
    /// This is an observation, not a reviewed apply, so it takes no digest --
    /// but it still re-proves the landing from content. That guard is what
    /// makes a wrong session link harmless: a session that merges someone
    /// else's pull request finds none of its own work on the branch and records
    /// nothing. Any failure is swallowed, because the merge itself succeeded
    /// and `representation scan` remains the explicit lane.
    pub(crate) fn note_merge_time_representation(
        &mut self,
        session_id: i64,
        pr_number: Option<i64>,
    ) -> Option<String> {
        let scan = self.scan_session_representation(session_id).ok()?;
        if scan.recorded() {
            return None;
        }
        let landing = scan.search.landing()?;
        let commit = landing.commit.clone();
        let evidence = format!(
            "merged pull request landed {} path(s) as {} — {}",
            landing.paths,
            &commit[..12.min(commit.len())],
            landing.subject
        );
        self.persist_representation(
            &scan,
            crate::types::RepresentationDiscovery::MergeTime,
            pr_number,
            Some(commit.clone()),
            evidence,
        )
        .ok()?;
        Some(commit)
    }
}
