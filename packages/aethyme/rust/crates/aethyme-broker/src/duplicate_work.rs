//! Live sessions working on the same pull request or branch.
//!
//! Several agents repairing one pull request at once conflict with each other
//! by construction: they edit the same lines toward the same goal. Measured in
//! one repository on 2026-10-01, pull request #1122 had three live sessions
//! ("Resolve merge conflicts and refresh PR #1122 against current…" twice, and
//! "Repair and merge PR1122 first…") and #1149 had two. Their lease overlaps
//! were real Git conflicts, so the broker reported them correctly. It just
//! never said why they kept happening.
//!
//! This names the duplication itself, from local facts only: the session
//! branches, the cached open-PR listing `broker push` records (#441), and PR
//! numbers written in the task text. It warns and never blocks. Two agents on
//! one PR can be intentional, and only they can decide which one stops.

use std::collections::{BTreeMap, BTreeSet};

use crate::{AgentView, Broker, Session, SessionStatus, StatusAdvice, StatusAdviceSeverity};

/// Why two sessions look like the same work, strongest first.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum DuplicateWorkReason {
    /// Both sessions work on one branch.
    SameBranch,
    /// One session's branch is the head of an open PR the other one targets.
    SamePr,
    /// Both tasks name the same PR number. A weaker signal: a task can
    /// mention a PR it does not change.
    TaskMentionsPr,
    /// Both task descriptions explicitly name a common relative file path.
    TaskMentionsPath,
    /// Both descriptions have the same bounded, normalized multiword text.
    SameTask,
}

impl DuplicateWorkReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SameBranch => "same_branch",
            Self::SamePr => "same_pr",
            Self::TaskMentionsPr => "task_mentions_pr",
            Self::TaskMentionsPath => "task_mentions_path",
            Self::SameTask => "same_task",
        }
    }

    fn describe(self, pull_request: Option<i64>) -> String {
        match (self, pull_request) {
            (Self::SameBranch, _) => "works on the same branch".into(),
            (Self::SamePr, Some(pr)) => format!("works on the same pull request #{pr}"),
            (Self::SamePr, None) => "works on the same pull request".into(),
            (Self::TaskMentionsPr, Some(pr)) => format!("has a task that also names PR #{pr}"),
            (Self::TaskMentionsPr, None) => "has a task that names the same PR".into(),
            (Self::TaskMentionsPath, _) => "has a task naming a common file path".into(),
            (Self::SameTask, _) => "has the same normalized task description".into(),
        }
    }
}

/// Another session that appears to do the same work.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DuplicateWork {
    pub session_id: i64,
    /// The other session's derived status: `stale` and `exited` sessions are
    /// reported too, but only live ones make the advice a warning.
    pub status: SessionStatus,
    pub task: Option<String>,
    pub reason: DuplicateWorkReason,
    pub pull_request: Option<i64>,
}

/// Whether a derived status means an agent is still working.
fn is_live(status: SessionStatus) -> bool {
    matches!(status, SessionStatus::Active | SessionStatus::Idle)
}

/// PR numbers written in a task: `PR #1122`, `PR1122`, `pr-1122`,
/// `pull request 1122`, or a bare `#1122`.
pub fn pr_numbers_in_task(task: &str) -> BTreeSet<i64> {
    let lower = task.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let at_word_start = |index: usize| index == 0 || !bytes[index - 1].is_ascii_alphanumeric();
    let skip = |mut index: usize, separators: &[u8]| {
        while index < bytes.len() && separators.contains(&bytes[index]) {
            index += 1;
        }
        index
    };
    let mut found = BTreeSet::new();
    for index in 0..bytes.len() {
        let digits_from = if bytes[index] == b'#' {
            Some(index + 1)
        } else if bytes[index..].starts_with(b"pull request") && at_word_start(index) {
            Some(skip(index + b"pull request".len(), b" #"))
        } else if bytes[index..].starts_with(b"pr") && at_word_start(index) {
            Some(skip(index + 2, b" #-_"))
        } else {
            None
        };
        let Some(start) = digits_from else {
            continue;
        };
        let end = start
            + bytes[start..]
                .iter()
                .take_while(|byte| byte.is_ascii_digit())
                .count();
        if end == start || (end < bytes.len() && bytes[end].is_ascii_alphabetic()) {
            continue;
        }
        if let Some(number) = std::str::from_utf8(&bytes[start..end])
            .ok()
            .and_then(|digits| digits.parse::<i64>().ok())
            .filter(|number| *number > 0)
        {
            found.insert(number);
        }
    }
    found
}

/// What one session works on, as far as local facts show.
struct Target {
    branch: String,
    /// The open PR whose head is this session's branch, from the cached
    /// listing `broker push` records. `status` never asks GitHub.
    own_pr: Option<i64>,
    task_prs: BTreeSet<i64>,
    task_paths: BTreeSet<String>,
    task_words: Vec<String>,
}

// Bound text work independently of user-controlled description length. This
// is lexical evidence only: never infer incident ownership or block an edit.
fn task_evidence(task: &str) -> (BTreeSet<String>, Vec<String>) {
    let mut characters = task.chars();
    let bounded: String = characters.by_ref().take(8192).collect();
    let truncated = characters.next().is_some();
    let paths = bounded
        .split_whitespace()
        .filter_map(|word| {
            let path = word.trim_matches(['`', '\'', '"', '(', ')', '[', ']', ',', ';', ':']);
            let path = path.strip_prefix("./").unwrap_or(path);
            if !path.contains('/')
                || path.contains("://")
                || path.starts_with('/')
                || path.contains('\\')
                || path.split('/').any(|part| matches!(part, ".." | "." | ""))
                || !path.rsplit('/').next().is_some_and(|name| {
                    name.split_once('.')
                        .is_some_and(|(stem, extension)| !stem.is_empty() && !extension.is_empty())
                })
            {
                return None;
            }
            Some(path.to_owned())
        })
        .take(64)
        .collect();
    let words = bounded
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect();
    (paths, if truncated { Vec::new() } else { words })
}

/// Compare the same bounded task text used for duplicate-work evidence.
pub(crate) fn matching_task_descriptions(mine: &str, theirs: &str) -> bool {
    let (_, mine) = task_evidence(mine);
    let (_, theirs) = task_evidence(theirs);
    matching_task_words(&mine, &theirs)
}

fn matching_task_words(mine: &[String], theirs: &[String]) -> bool {
    mine.len() >= 4 && mine == theirs
}

fn duplicate_target(session: &Session, prs_by_head: &BTreeMap<String, i64>) -> Target {
    let (task_paths, task_words) = task_evidence(session.task.as_deref().unwrap_or_default());
    Target {
        branch: session.branch.clone(),
        own_pr: prs_by_head.get(&session.branch).copied(),
        task_paths,
        task_words,
        task_prs: session
            .task
            .as_deref()
            .map(pr_numbers_in_task)
            .unwrap_or_default(),
    }
}

impl Broker {
    /// Other sessions that look like the same work as `session`, strongest
    /// reason first. Closed sessions never count.
    ///
    /// Whether two sessions look like the same work depends only on their
    /// branches, tasks and the cached PR listing, never on liveness. So
    /// liveness is derived only for the sessions that match, usually none:
    /// building the whole agents view here was all of `push`'s finalization
    /// (785 ms on average, 15 pushes, 2026-11-12) to report nothing.
    pub fn duplicate_work_for(&mut self, session: &Session) -> Vec<DuplicateWork> {
        let prs_by_head = self.cached_open_prs_by_head();
        let mine = duplicate_target(session, &prs_by_head);
        let agents = self
            .agents_where(crate::clock::epoch_ms(), |other| {
                other.id != session.id
                    && compare(&mine, &duplicate_target(other, &prs_by_head)).is_some()
            })
            .unwrap_or_default();
        duplicates_among(session, &agents, &prs_by_head)
    }

    /// One `session.duplicate-work` advice row per pair of sessions that look
    /// like the same work. A warning when both are live, info when one of
    /// them has gone quiet.
    pub(crate) fn duplicate_work_advice(&self, agents: &[AgentView]) -> Vec<StatusAdvice> {
        let prs_by_head = self.cached_open_prs_by_head();
        // Parse each nonclosed task once, not once per compared pair.
        let targets = observed_targets(agents, &prs_by_head);
        let mut advice = Vec::new();
        for (agent, mine) in &targets {
            for duplicate in duplicates_with_targets(
                &agent.session,
                mine,
                targets
                    .iter()
                    .filter(|(other, _)| other.session.id > agent.session.id)
                    .map(|(other, target)| (*other, target)),
            ) {
                let both_live = is_live(agent.derived_status) && is_live(duplicate.status);
                advice.push(StatusAdvice {
                    id: "session.duplicate-work",
                    severity: if both_live {
                        StatusAdviceSeverity::Warning
                    } else {
                        StatusAdviceSeverity::Info
                    },
                    reason: "sessions share a branch, PR, explicit task path or normalized task",
                    summary: format!(
                        "session {} ({}) and session {} ({}): session {} {}; their changes will \
                         keep conflicting until one of them stops or they divide the work",
                        agent.session.id,
                        agent.derived_status.as_str(),
                        duplicate.session_id,
                        duplicate.status.as_str(),
                        duplicate.session_id,
                        duplicate.reason.describe(duplicate.pull_request),
                    ),
                    session_id: Some(agent.session.id),
                    queue_entry_id: None,
                    evidence: [
                        (agent.session.id, agent.session.task.as_deref()),
                        (duplicate.session_id, duplicate.task.as_deref()),
                    ]
                    .into_iter()
                    .map(|(id, task)| format!("session {id}: {}", task.unwrap_or("(no task)")))
                    .collect(),
                    commands: vec![
                        format!(
                            "aethyme broker advanced note send --session {} --to-session {} \
                             --message \"<who continues, who stops>\"",
                            agent.session.id, duplicate.session_id
                        ),
                        "aethyme broker finish --session <the session that should stop>"
                            .to_string(),
                    ],
                });
            }
        }
        advice
    }
}

/// A `start` request, as far as reuse planning needs it.
pub struct StartReuseRequest<'a> {
    pub task: &'a str,
    /// A pull request named with `--pr`, when the caller gave one.
    pub pull_request: Option<i64>,
    pub agent_identity: Option<&'a str>,
    pub tab_name: Option<&'a str>,
    pub caller: &'a crate::session_holder::Caller,
    /// The process table the holder checks use. `None` when it could not be
    /// taken: a session with a recorded holder is then never reused.
    pub table: Option<&'a crate::session_holder::ProcessTable>,
}

/// An existing idle or parked session that a new start could reuse.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct StartReuseCandidate {
    pub session_id: i64,
    pub worktree_path: String,
    pub status: SessionStatus,
    /// The session's checkout is parked: reuse restores it.
    pub parked: bool,
    pub reason: DuplicateWorkReason,
    pub pull_request: Option<i64>,
    /// How the caller relates to it: `holder` (the caller is its recorded
    /// holder), `tab` (same tab name) or `agent_identity` (the shared
    /// identity string only: never ownership). `None` when unrelated.
    pub owner: Option<&'static str>,
    /// The match is strong enough to reuse on: the same normalized task, or
    /// the pull request the caller named explicitly. A PR number merely
    /// written in a task, or a shared file path, is not.
    pub strong: bool,
    /// The recorded holder is proven gone (process and start time).
    pub holder_gone: bool,
}

impl StartReuseCandidate {
    /// Whether a plain `start` may continue this session on its own: the
    /// caller owns it by tab, its holder is proven gone, it is stale or
    /// parked (not merely idle: a live agent may be waiting), and the match
    /// is strong.
    pub(crate) fn reusable(&self) -> bool {
        self.strong
            && self.holder_gone
            && self.owner == Some("tab")
            && (self.parked || self.status == SessionStatus::Stale)
    }

    /// Why this session is the one to continue, in words.
    pub fn describe(&self) -> String {
        let why = match (self.reason, self.pull_request) {
            (DuplicateWorkReason::SameTask, _) => "its task is the same".to_string(),
            (_, Some(pr)) => format!("it works on PR #{pr}"),
            (reason, None) => reason.describe(None),
        };
        let owner = match self.owner {
            Some("holder") => "held by this agent",
            Some("tab") => "from this tab",
            Some(_) => "of the same agent identity",
            None => "owned by someone else",
        };
        format!(
            "{why}, it is {}{}, and it is {owner}",
            self.status.as_str(),
            if self.parked {
                " with a parked checkout"
            } else {
                ""
            }
        )
    }
}

/// What `broker start` should do about existing sessions.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StartReusePlan {
    /// Exactly one session this caller owns matches strongly: continue it.
    pub reuse: Option<StartReuseCandidate>,
    /// Sessions this caller owns that match, when that is not enough to
    /// reuse (several, or a weak match): printed as a suggestion only.
    pub suggestions: Vec<StartReuseCandidate>,
    pub suggestion_reason: Option<&'static str>,
    /// Idle or parked sessions of anyone that match the new task, PR or
    /// branch: what `session_start_duplicate_candidate` counts.
    pub duplicate_candidates: usize,
}

/// The recorded holder of a session, as it bears on reusing it.
enum HolderRelation {
    /// The caller itself.
    Caller,
    /// No holder was ever recorded.
    Unbound,
    /// The recorded holder is no longer running.
    Gone,
    /// A different agent is running that session.
    Live,
    /// Its holder cannot be judged (no process table, unreadable record).
    Unknown,
}

fn holder_relation(
    store: &crate::BrokerStore,
    session_id: i64,
    request: &StartReuseRequest<'_>,
) -> HolderRelation {
    let Ok(latest) = store.latest_session_holder_event(session_id) else {
        return HolderRelation::Unknown;
    };
    let Some(event) = latest else {
        return HolderRelation::Unbound;
    };
    let Some(holder) = event
        .payload_json
        .as_deref()
        .and_then(|text| serde_json::from_str::<crate::session_holder::AgentProcess>(text).ok())
    else {
        return HolderRelation::Unknown;
    };
    if matches!(request.caller, crate::session_holder::Caller::Agent(agent) if *agent == holder) {
        return HolderRelation::Caller;
    }
    match request.table {
        Some(table) if table.is_alive(&holder) => HolderRelation::Live,
        Some(_) => HolderRelation::Gone,
        None => HolderRelation::Unknown,
    }
}

impl Broker {
    /// Decide whether a `start` without `--new` continues an existing
    /// session. Reuse needs exactly one idle or parked session of this
    /// session of this caller's tab that is stale or parked, whose recorded
    /// holder is proven gone, with the same task (or an explicitly named
    /// PR). Idle sessions, ones the caller itself holds (a subagent or fork
    /// of the same agent shares its holder), unbound ones and anything held
    /// by a live agent are suggestions at most.
    pub fn plan_start_reuse(&mut self, request: &StartReuseRequest<'_>) -> StartReusePlan {
        let _span = crate::phase_telemetry::span("start_reuse_plan");
        let prs_by_head = self.cached_open_prs_by_head();
        let (task_paths, task_words) = task_evidence(request.task);
        let mut task_prs = pr_numbers_in_task(request.task);
        task_prs.extend(request.pull_request);
        let mine = Target {
            branch: String::new(),
            own_pr: None,
            task_prs,
            task_paths,
            task_words,
        };
        let main_root = self.main_root().to_string_lossy().into_owned();
        let agents = self
            .agents_where(crate::clock::epoch_ms(), |other| {
                other.worktree_path != main_root
                    && compare(&mine, &duplicate_target(other, &prs_by_head)).is_some()
            })
            .unwrap_or_default();
        let mut plan = StartReusePlan::default();
        let mut owned = Vec::new();
        for agent in &agents {
            let session = &agent.session;
            let parked = self.parked_checkout(session.id).is_some();
            let waiting = parked
                || matches!(
                    agent.derived_status,
                    SessionStatus::Idle | SessionStatus::Stale
                );
            if agent.derived_status.is_closed() || !waiting {
                continue;
            }
            let Some((reason, pull_request)) =
                compare(&mine, &duplicate_target(session, &prs_by_head))
            else {
                continue;
            };
            plan.duplicate_candidates += 1;
            let relation = holder_relation(self.store_ref(), session.id, request);
            let tab_match = request
                .tab_name
                .is_some_and(|tab| session.tab_name.as_deref() == Some(tab));
            let owner = if matches!(relation, HolderRelation::Caller) {
                Some("holder")
            } else if tab_match {
                Some("tab")
            } else if request
                .agent_identity
                .is_some_and(|identity| session.agent_identity.as_deref() == Some(identity))
            {
                Some("agent_identity")
            } else {
                None
            };
            // A session another live agent runs, or whose holder cannot be
            // judged, is never touched by a plain start, not even to suggest.
            let free = matches!(
                relation,
                HolderRelation::Caller | HolderRelation::Unbound | HolderRelation::Gone
            );
            if owner.is_none() || !free {
                continue;
            }
            let theirs = duplicate_target(session, &prs_by_head);
            let explicit_pr = request
                .pull_request
                .is_some_and(|pr| theirs.own_pr == Some(pr) || theirs.task_prs.contains(&pr));
            owned.push(StartReuseCandidate {
                session_id: session.id,
                worktree_path: session.worktree_path.clone(),
                status: agent.derived_status,
                parked,
                reason,
                pull_request,
                owner,
                strong: reason == DuplicateWorkReason::SameTask || explicit_pr,
                holder_gone: matches!(relation, HolderRelation::Gone),
            });
        }
        if owned.len() == 1 && owned[0].reusable() {
            plan.reuse = owned.pop();
        } else if !owned.is_empty() {
            plan.suggestion_reason = Some(if owned.len() > 1 {
                "more than one of your sessions matches"
            } else {
                "it cannot be continued automatically: only a stale or parked session \
                 whose holder is gone, from this tab, with the same task or an explicit \
                 PR, is"
            });
            plan.suggestions = owned;
        }
        plan
    }
}

/// Sessions in `agents` that look like the same work as `session`.
fn duplicates_among(
    session: &Session,
    agents: &[AgentView],
    prs_by_head: &BTreeMap<String, i64>,
) -> Vec<DuplicateWork> {
    let mine = duplicate_target(session, prs_by_head);
    let targets = observed_targets(agents, prs_by_head);
    duplicates_with_targets(
        session,
        &mine,
        targets.iter().map(|(other, target)| (*other, target)),
    )
}

fn observed_targets<'a>(
    agents: &'a [AgentView],
    prs_by_head: &BTreeMap<String, i64>,
) -> Vec<(&'a AgentView, Target)> {
    agents
        .iter()
        .filter(|agent| !agent.derived_status.is_closed())
        .map(|agent| (agent, duplicate_target(&agent.session, prs_by_head)))
        .collect()
}

fn duplicates_with_targets<'a>(
    session: &Session,
    mine: &Target,
    targets: impl Iterator<Item = (&'a AgentView, &'a Target)>,
) -> Vec<DuplicateWork> {
    let mut found = targets
        .filter(|(other, _)| other.session.id != session.id)
        .filter_map(|(other, theirs)| {
            let (reason, pull_request) = compare(mine, theirs)?;
            Some(DuplicateWork {
                session_id: other.session.id,
                status: other.derived_status,
                task: other.session.task.clone(),
                reason,
                pull_request,
            })
        })
        .collect::<Vec<_>>();
    found.sort_by_key(|duplicate| {
        (
            duplicate.reason,
            !is_live(duplicate.status),
            duplicate.session_id,
        )
    });
    found
}

/// Why `theirs` looks like the same work as `mine`, if it does.
fn compare(mine: &Target, theirs: &Target) -> Option<(DuplicateWorkReason, Option<i64>)> {
    if mine.branch == theirs.branch {
        return Some((
            DuplicateWorkReason::SameBranch,
            mine.own_pr.or(theirs.own_pr),
        ));
    }
    let shared_pr = |own: Option<i64>, other_own: Option<i64>, other_task: &BTreeSet<i64>| {
        own.filter(|pr| other_own == Some(*pr) || other_task.contains(pr))
    };
    if let Some(pr) = shared_pr(mine.own_pr, theirs.own_pr, &theirs.task_prs)
        .or_else(|| shared_pr(theirs.own_pr, mine.own_pr, &mine.task_prs))
    {
        return Some((DuplicateWorkReason::SamePr, Some(pr)));
    }
    if let Some(pr) = mine.task_prs.intersection(&theirs.task_prs).next() {
        return Some((DuplicateWorkReason::TaskMentionsPr, Some(*pr)));
    }
    if !mine.task_paths.is_disjoint(&theirs.task_paths) {
        return Some((DuplicateWorkReason::TaskMentionsPath, None));
    }
    if matching_task_words(&mine.task_words, &theirs.task_words) {
        return Some((DuplicateWorkReason::SameTask, None));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn numbers(task: &str) -> Vec<i64> {
        pr_numbers_in_task(task).into_iter().collect()
    }

    #[test]
    fn pr_numbers_are_read_from_the_usual_spellings() {
        assert_eq!(
            numbers("Resolve merge conflicts and refresh PR #1122"),
            vec![1122]
        );
        assert_eq!(numbers("Repair and merge PR1122 first"), vec![1122]);
        assert_eq!(numbers("repair-pr-1121-and-1122-contract"), vec![1121]);
        assert_eq!(numbers("follow up on pull request 1149"), vec![1149]);
        assert_eq!(numbers("fix #430 and #431"), vec![430, 431]);
    }

    #[test]
    fn words_that_start_with_pr_are_not_pull_requests() {
        assert!(numbers("prepare the v0.8.12 release").is_empty());
        assert!(numbers("improve 12 probes").is_empty());
        assert!(numbers("#12abc is not a number").is_empty());
    }

    fn target(branch: &str, own_pr: Option<i64>, task: &str) -> Target {
        let (task_paths, task_words) = task_evidence(task);
        Target {
            task_paths,
            task_words,
            branch: branch.into(),
            own_pr,
            task_prs: pr_numbers_in_task(task),
        }
    }

    #[test]
    fn the_strongest_shared_target_wins() {
        let a = target("agent/a", None, "repair PR #1122");
        let b = target("agent/a", None, "something else");
        assert_eq!(
            compare(&a, &b),
            Some((DuplicateWorkReason::SameBranch, None))
        );

        let owner = target("agent/owner", Some(1122), "implement the feature");
        let repairer = target("agent/repair", None, "refresh PR #1122 against main");
        assert_eq!(
            compare(&repairer, &owner),
            Some((DuplicateWorkReason::SamePr, Some(1122)))
        );
        assert_eq!(
            compare(&owner, &repairer),
            Some((DuplicateWorkReason::SamePr, Some(1122)))
        );

        let x = target("agent/x", None, "Resolve conflicts in PR #1122");
        let y = target("agent/y", None, "Repair and merge PR1122 first");
        assert_eq!(
            compare(&x, &y),
            Some((DuplicateWorkReason::TaskMentionsPr, Some(1122)))
        );
    }

    #[test]
    fn task_paths_and_exact_normalized_text_work_without_a_graph_or_pr() {
        let a = target("agent/a", None, "repair `config/decoupling/inventory.json`");
        let b = target(
            "agent/b",
            None,
            "Regenerate ./config/decoupling/inventory.json",
        );
        assert_eq!(
            compare(&a, &b),
            Some((DuplicateWorkReason::TaskMentionsPath, None))
        );
        let c = target("agent/c", None, "Repair broken default branch gates!");
        let d = target("agent/d", None, "repair BROKEN default branch gates");
        assert_eq!(compare(&c, &d), Some((DuplicateWorkReason::SameTask, None)));
        assert_eq!(
            compare(
                &target("a", None, "fix tests"),
                &target("b", None, "Fix tests")
            ),
            None
        );
        assert_eq!(
            compare(&a, &target("b", None, "repair config/other/inventory.json")),
            None
        );
        assert_eq!(
            compare(
                &a,
                &target(
                    "b",
                    None,
                    "see https://host/config/decoupling/inventory.json"
                )
            ),
            None
        );
        assert!(
            task_evidence("../secret.txt /absolute/file.rs")
                .0
                .is_empty()
        );
        let long = format!("{} hidden/source.rs", "x ".repeat(8192));
        assert!(task_evidence(&long).0.is_empty());
    }

    #[test]
    fn unrelated_sessions_are_not_duplicates() {
        let a = target("agent/a", Some(10), "PR #11");
        let b = target("agent/b", Some(12), "PR #13");
        assert_eq!(compare(&a, &b), None);
    }
}
