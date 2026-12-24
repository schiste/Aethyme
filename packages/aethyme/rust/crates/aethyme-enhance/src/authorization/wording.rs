//! The paragraphs and agreement lines that state the authorizations.

use super::*;

/// Column the generated paragraph wraps at, like the hand-wrapped text
/// around it.
pub(in crate::authorization) const WRAP_COLUMN: usize = 80;

const PREPARE_GRANTED: &str =
    "`aethyme broker submit prepare --session <id>` in your own worktree \
as soon as the broker reports it required (the declared frozen, pinned installs; no dependency or \
lockfile change)";

const PREPARE_WITHHELD: &str = "running `aethyme broker submit prepare`";

const ENVIRONMENTS_GRANTED: &str = "creating, using and dropping local test databases and \
environments named for the session (`$AETHYME_TEST_DB_SUFFIX` or the script's own scratch name), \
broker-leased (`aethyme env`) or made by the repository's declared test or scratch commands, then \
dropped (never shared, staging or production data)";

const ENVIRONMENTS_WITHHELD: &str = "creating test environments or databases";

/// `broker start` working-agreement lines: one per key, in full.
const PREPARE_GRANTED_LINE: &str = "Preparation is a standing authorization for every session (no \
need to ask again per session id): when the broker reports preparation required, run `aethyme \
broker submit prepare --session <id>` at once, in your own session worktree only. It installs the \
repository's declared, frozen and pinned dependency set with lockfiles unchanged: no dependency \
upgrades, additions or lockfile edits. Anything else still needs the owner.";

const PREPARE_WITHHELD_LINE: &str = "Ask the owner before running `aethyme broker submit prepare \
--session <id>` or installing dependencies in a session worktree \
([authorization] prepare_session_worktrees = false).";

const ENVIRONMENTS_GRANTED_LINE: &str = "Disposable test state is a standing authorization for every \
session (no need to ask again per session id): create, use and drop local test databases and \
environments, whether broker-leased (`aethyme env up`, `aethyme env exec`, `aethyme env down <id>`) \
or made by the repository's own declared test or scratch commands, when each is named for this \
session (`$AETHYME_TEST_DB_SUFFIX` or the script's own scratch naming) and dropped afterwards. \
Never a shared, staging or production database, service or data (not `aethyme env shared`), never \
data that outlives the session; nothing else is implied.";

const ENVIRONMENTS_WITHHELD_LINE: &str = "Ask the owner before creating any test environment or \
database, including the environments the repository declares \
([authorization] disposable_test_environments = false).";

impl StandingAuthorizations {
    /// The paragraph the generated agent instructions carry: what is granted
    /// without asking, then what still needs the owner.
    pub fn agents_paragraph(&self) -> String {
        let mut granted = Vec::new();
        let mut withheld = Vec::new();
        if self.prepare_session_worktrees {
            granted.push(PREPARE_GRANTED);
        } else {
            withheld.push(PREPARE_WITHHELD);
        }
        if self.disposable_test_environments {
            granted.push(ENVIRONMENTS_GRANTED);
        } else {
            withheld.push(ENVIRONMENTS_WITHHELD);
        }
        let mut sentences = Vec::new();
        if !granted.is_empty() {
            sentences.push(format!(
                "Standing authorizations (`[{SECTION}]`), for every session without asking \
                 again: {}. Nothing else is implied.",
                granted.join("; ")
            ));
        }
        if !withheld.is_empty() {
            sentences.push(format!(
                "Ask the owner before {} (`[{SECTION}]`).",
                withheld.join(" or ")
            ));
        }
        wrap(&sentences.join(" "), WRAP_COLUMN)
    }

    /// The lines `broker start` prints under its working agreement.
    pub fn agreement_lines(&self) -> Vec<&'static str> {
        vec![
            if self.prepare_session_worktrees {
                PREPARE_GRANTED_LINE
            } else {
                PREPARE_WITHHELD_LINE
            },
            if self.disposable_test_environments {
                ENVIRONMENTS_GRANTED_LINE
            } else {
                ENVIRONMENTS_WITHHELD_LINE
            },
        ]
    }
}

/// Greedy word wrap on single spaces: a word that would pass `column` starts
/// the next line, and a word longer than `column` stands alone.
pub(in crate::authorization) fn wrap(text: &str, column: usize) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut line = String::new();
    for word in text.split(' ') {
        if line.is_empty() {
            line.push_str(word);
        } else if line.chars().count() + 1 + word.chars().count() <= column {
            line.push(' ');
            line.push_str(word);
        } else {
            lines.push(std::mem::take(&mut line));
            line.push_str(word);
        }
    }
    lines.push(line);
    lines.join("\n")
}
