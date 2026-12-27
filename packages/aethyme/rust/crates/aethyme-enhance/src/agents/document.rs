//! Rendering the agents document and its broker protocol.

use super::*;

/// `_render_agents_document`: the template header, then the repository and
/// edit-workflow sections, then the rest of the template, then override
/// sections, normalized to a single trailing newline.
///
/// The repository and broker sections go right after the header because
/// they are what an agent acts on first; the template's own sections
/// (Explore, commits, the skill pointer) follow.
pub fn render_agents_document(repo: Option<&Path>) -> Result<String, String> {
    let template = templates::AGENTS_MD.trim_end();
    let (header, rest) = match template.find("\n## ") {
        Some(split) => (&template[..split], &template[split + 1..]),
        None => (template, ""),
    };
    let mut sections: Vec<String> = vec![header.trim_end().to_string()];
    let mut overrides = String::new();
    if let Some(repo) = repo {
        let routing = render_repo_routing(repo)?;
        if !routing.is_empty() {
            sections.push(routing);
        }
        let broker = render_broker_protocol_compact(repo);
        if !broker.is_empty() {
            sections.push(broker);
        }
        overrides = render_agents_override_sections(repo);
    }
    if !rest.trim().is_empty() {
        sections.push(rest.trim().to_string());
    }
    if !overrides.is_empty() {
        sections.push(overrides);
    }
    let content = sections.join("\n\n");
    Ok(stamp_generated_policy(&content, env!("CARGO_PKG_VERSION")))
}

/// Agent-facing broker coordination protocol, rendered only when the repo
/// is broker-configured.
fn render_broker_protocol_compact(repo: &Path) -> String {
    let config_dir = repo.join(aethyme_config::CONFIG_DIR);
    if !(aethyme_config::config_exists(&config_dir, "gates")
        || aethyme_config::config_exists(&config_dir, "config"))
    {
        return String::new();
    }
    // The heading keeps "Broker Coordination": `certify`'s agents-protocol
    // check, local-only deploy verification and the upgrade classifier all
    // recognize a broker-configured policy by that phrase.
    // Standing authorizations follow the protocol in both delivery variants:
    // granted by default, stated as "ask the owner" when withheld. Rendered
    // for every broker repository, like the preparation step above it; the
    // paragraph covers only what the repository declares.
    let mut protocol = render_push_aware_protocol(repo);
    if let Some(rules) = file_rule_guidance(repo) {
        protocol = format!("{protocol}\n\n{rules}");
    }
    let protocol = format!(
        "{protocol}\n\n{}",
        crate::authorization::StandingAuthorizations::load(repo).agents_paragraph()
    );
    if automation_issues_allowed(repo) {
        return format!("{protocol}\n\n{AUTOMATION_ISSUES_NOTE}");
    }
    protocol
}

/// Automations may keep outcome issues here (#1238). Stated only when the
/// repository opted in, so an agent permission layer can allowlist exactly
/// this command rather than raw `gh issue` writes.
const AUTOMATION_ISSUES_NOTE: &str = "This repository's `[automation] issues` policy lets \
automations keep one issue per failing outcome through `aethyme broker advanced \
issues upsert --fingerprint <key>`; it opens, comments on and closes only issues \
carrying its `<!-- aethyme-outcome:<key> -->` marker. It is for automation \
outcomes only.";

/// Whether `.aethyme/config.toml` sets `[automation] issues = "allow"`.
/// Anything else reads as deny, as the broker reads it.
fn automation_issues_allowed(repo: &Path) -> bool {
    repository_config(repo)
        .and_then(|config| {
            config
                .get("automation")?
                .get("issues")?
                .as_str()
                .map(|value| value == "allow")
        })
        .unwrap_or(false)
}

fn render_push_aware_protocol(repo: &Path) -> String {
    if pushes_session_branches(repo) {
        // Work that lives only in a worktree is lost with it. Where the
        // repository authorizes it, the session branch is the unit of
        // delivery, so the agent pushes it as it goes rather than at the end.
        let protocol = PUSHING_PROTOCOL.to_string();
        let sized = match pr_size_thresholds(repo) {
            Some((files, lines, level)) => {
                let guidance = match level.as_str() {
                    "error" => format!(
                        "Keep each pull request within {files} changed files and {lines} \
                         changed lines (`[review] pr_size`); `aethyme broker push --pr` \
                         refuses before publishing if either limit is exceeded or size cannot \
                         be measured."
                    ),
                    "off" => format!(
                        "`[review] pr_size` is off (limits are {files} changed files and \
                         {lines} changed lines); Aethyme still classifies oversized changes as \
                         `large` for review routing."
                    ),
                    _ => format!(
                        "Keep each pull request within {files} changed files and {lines} \
                         changed lines (`[review] pr_size`); `aethyme broker push --pr` warns \
                         after it succeeds when either limit is exceeded and suggests splitting."
                    ),
                };
                format!("{protocol}\n\n{guidance}")
            }
            None => protocol,
        };
        let guidance = boundary_guidance(repo);
        return match guidance {
            Some(boundaries) => format!("{sized}\n\n{boundaries}"),
            None => sized,
        };
    }
    NON_PUSHING_PROTOCOL.to_string()
}

pub(in crate::agents) const PUSHING_PROTOCOL: &str = r#"## Broker Coordination: before and after an edit

Other agents may be working in sibling worktrees.

Installed, trusted hooks deliver current-session actions, relevant peer
changes and changes to repository warning counts at prompt and tool boundaries.
Use `aethyme broker status --json` in your worktree to inspect the session on
demand. Add `--session <id>` from another checkout. Reuse its revision with
`--since-revision <token>` for changes only. Treat deferred checks as unknown.
Use `aethyme broker status --full --json` without `--session` for repository-wide
evidence. Check overlapping work before duplicating it. Path leases only
inform: they never block edits or submit. Reconcile before merging and
resolve blockers and refusals.

Read-only work can use an existing checkout without a session: check its
revision and report any freshness limitation. Start a session before editing.

1. `aethyme broker start --task "<task>"`, then work only in the worktree it
   reports and follow the working agreement it prints. Never edit another
   session's worktree.
   In a session, before running tools that need dependencies, check its
   preparation status and follow its `next_action`:
   `aethyme broker submit prepare status --session <id> --json`. Preparation
   is explicit; do not assume a fresh worktree has installed dependencies.
   Builds, temp files, logs and checkouts go in its `scratch_dir`, never `/tmp`.
2. Commit early and small. Run `aethyme broker advance --session <id>` from a
   clean worktree and follow its next action. Add `--pr` after the first meaningful
   commit to open a draft. Use `aethyme broker push --session <id>` directly
   when publishing only the committed changes from a dirty worktree. Sync before
   resuming a reused session and validate the current merge candidate before merging.
   Never leave work only in the worktree. To build on another session's
   unmerged work, start with `--stack-on <id>`: the broker targets your PR at
   its branch and retargets it when that PR merges; never edit PR bases yourself.
3. When done: `aethyme broker submit --session <id>` runs the gates and lands
   nothing. Merge the PR on GitHub, then `aethyme broker finish --session <id>`
   (it refuses while commits are unpushed).

This repository's `push_session_branches` policy authorizes pushing your own
session branch and opening a draft PR; nothing else. Other remote or shared Git
and GitHub writes go through `aethyme broker advanced git` and
`aethyme broker advanced gh`. If `.aethyme/broker-action-required.md` appears,
read it first. Leases, gates, advisories and recovery: `references/broker.md`."#;

pub(in crate::agents) const NON_PUSHING_PROTOCOL: &str = r#"## Broker Coordination: before and after an edit

Other agents may be working in sibling worktrees.

Installed, trusted hooks deliver current-session actions, relevant peer
changes and changes to repository warning counts at prompt and tool boundaries.
Use `aethyme broker status --json` in your worktree to inspect the session on
demand. Add `--session <id>` from another checkout. Reuse its revision with
`--since-revision <token>` for changes only. Treat deferred checks as unknown.
Use `aethyme broker status --full --json` without `--session` for repository-wide
evidence. Check overlapping work before duplicating it. Path leases only
inform: they never block edits or submit. Reconcile before merging and
resolve blockers and refusals.

Read-only work can use an existing checkout without a session: check its
revision and report any freshness limitation. Start a session before editing.

1. `aethyme broker start --task "<task>" [--short-name "<label>"]`, then work only in the worktree it
   reports and follow the working agreement it prints. Never edit another
   session's worktree.
   In a session, before running tools that need dependencies, check its
   preparation status and follow its `next_action`:
   `aethyme broker submit prepare status --session <id> --json`. Preparation
   is explicit; do not assume a fresh worktree has installed dependencies.
   Builds, temp files, logs and checkouts go in its `scratch_dir`, never `/tmp`.
2. When done: `aethyme broker submit --session <id>` runs the gates and lands
   nothing. Then `aethyme broker finish --session <id>`.

To commit in your own active session, use
`aethyme broker commit --session <id> -- <git-commit-args>`. It checks the
registered worktree and branch, audits path inventories before and after, and
runs the repository's normal Git hooks.
Hook-bypass options and inherited Git routing/config overrides are refused.
If ownership verification after the commit is unknown, inspect the worktree
and receipt before retrying.

Remote or shared Git and GitHub writes go through `aethyme broker advanced git`
and `aethyme broker advanced gh`; editing or submitting never authorizes
publishing. If `.aethyme/broker-action-required.md` appears, read it first.
Leases, gates, advisories and recovery: `references/broker.md`. Maintainers can
let agents push session branches and open draft PRs by setting
`[delivery] push_session_branches = true` in `.aethyme/config.toml`."#;
