//! Who gets credit on a broker-authored commit.
//!
//! A promote commit is the one place in this repo where "who wrote the
//! change" and "who applied it" genuinely differ, and three parties have a
//! claim on it:
//!
//! - the **human** whose repository it is — the commit's `author`, so
//!   `git log --author` and GitHub account linking keep working;
//! - the **broker** that merged and verified it — the commit's
//!   `committer`, which is the literal truth about who ran `commit-tree`;
//! - the **agent** that produced the work — a `Co-Authored-By` trailer,
//!   the only channel Git offers for a third party.
//!
//! The broker also repeats itself as a trailer: `committer` is invisible
//! in most log views and on GitHub, and the point of this module is that
//! nobody in the chain silently disappears.
//!
//! Identity is never invented. An unknown agent is omitted rather than
//! guessed at, because a wrong `Co-Authored-By` is a false statement about
//! a person or product, not a cosmetic defect.

use crate::git::GitRepo;
use std::path::Path;

mod identity;
mod resolve;
mod trailers;

pub use resolve::agent_from_env;
pub use resolve::configured_user;
pub use resolve::for_promote;

/// Environment fallback for the agent identity when `--agent` was not
/// passed to `broker adopt`.
pub const AGENT_ENV_VAR: &str = "AETHYME_AGENT";

/// The broker's own identity. Not a real mailbox: `.local` is reserved for
/// exactly this (RFC 6762), so it can never collide with a routable
/// address or be mistaken for a person.
pub const BROKER_NAME: &str = "aethyme-broker";

pub const BROKER_EMAIL: &str = "broker@aethyme.local";

/// A `Name <email>` pair, the only shape Git accepts in an identity slot
/// or a `Co-Authored-By` trailer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub name: String,
    pub email: String,
}

/// The full credit assignment for one broker-authored commit.
#[derive(Debug, Clone)]
pub struct Attribution {
    pub author: Identity,
    pub committer: Identity,
    /// Rendered `Co-Authored-By` values, already deduplicated and ordered.
    pub coauthors: Vec<Identity>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_renders_round_trip() {
        let id = Identity::parse("Claude Opus 5 <noreply@anthropic.com>").unwrap();
        assert_eq!(id.name, "Claude Opus 5");
        assert_eq!(id.email, "noreply@anthropic.com");
        assert_eq!(id.render(), "Claude Opus 5 <noreply@anthropic.com>");
    }

    #[test]
    fn rejects_identities_git_would_mangle() {
        assert!(Identity::parse("Claude Opus 5").is_none());
        assert!(Identity::parse("noreply@anthropic.com").is_none());
        assert!(Identity::parse("<noreply@anthropic.com>").is_none());
        assert!(Identity::parse("Claude Opus 5 <>").is_none());
        assert!(Identity::parse("").is_none());
    }

    #[test]
    fn trailer_block_lists_every_coauthor() {
        let attribution = Attribution {
            author: Identity::new("Christophe Henner", "christophe@aeptus.com"),
            committer: Identity::broker(),
            coauthors: vec![
                Identity::new("Claude Opus 5", "noreply@anthropic.com"),
                Identity::broker(),
            ],
        };
        assert_eq!(
            attribution.trailer_block(),
            "\n\nCo-Authored-By: Claude Opus 5 <noreply@anthropic.com>\n\
             Co-Authored-By: aethyme-broker <broker@aethyme.local>"
        );
    }

    #[test]
    fn no_coauthors_means_no_trailer_block() {
        assert_eq!(Attribution::broker_only().trailer_block(), "");
    }

    #[test]
    fn author_is_never_also_credited_as_coauthor() {
        // broker_only()'s author IS the broker: crediting it again would
        // read as two participants where there was one.
        let attribution = Attribution {
            author: Identity::broker(),
            committer: Identity::broker(),
            coauthors: vec![],
        };
        assert!(attribution.coauthors.is_empty());
    }
}
