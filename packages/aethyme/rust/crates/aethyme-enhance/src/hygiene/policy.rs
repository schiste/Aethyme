//! The commit policy of each commit type.

use super::*;

pub(in crate::hygiene) const SUBSTANTIVE_SECTIONS: &[&str] =
    &["Problem", "Decision", "Rationale", "Validation"];

pub(in crate::hygiene) const SUBJECT_ONLY_SECTIONS: &[&str] = &[];

pub const OPTIONAL_SECTIONS: [&str; 4] =
    ["Alternatives considered", "Risks", "Follow-up", "Memory"];

pub const COMMIT_POLICIES: [CommitPolicy; 9] = [
    CommitPolicy {
        commit_type: "fix",
        body_required: true,
        required_sections: SUBSTANTIVE_SECTIONS,
    },
    CommitPolicy {
        commit_type: "feat",
        body_required: true,
        required_sections: SUBSTANTIVE_SECTIONS,
    },
    CommitPolicy {
        commit_type: "refactor",
        body_required: true,
        required_sections: SUBSTANTIVE_SECTIONS,
    },
    CommitPolicy {
        commit_type: "perf",
        body_required: true,
        required_sections: SUBSTANTIVE_SECTIONS,
    },
    CommitPolicy {
        commit_type: "test",
        body_required: false,
        required_sections: SUBJECT_ONLY_SECTIONS,
    },
    CommitPolicy {
        commit_type: "docs",
        body_required: false,
        required_sections: SUBJECT_ONLY_SECTIONS,
    },
    CommitPolicy {
        commit_type: "build",
        body_required: false,
        required_sections: SUBJECT_ONLY_SECTIONS,
    },
    CommitPolicy {
        commit_type: "chore",
        body_required: false,
        required_sections: SUBJECT_ONLY_SECTIONS,
    },
    CommitPolicy {
        commit_type: "revert",
        body_required: false,
        required_sections: SUBJECT_ONLY_SECTIONS,
    },
];

pub fn commit_policy(commit_type: &str) -> Option<&'static CommitPolicy> {
    COMMIT_POLICIES
        .iter()
        .find(|policy| policy.commit_type == commit_type)
}

pub(in crate::hygiene) fn known_sections() -> impl Iterator<Item = &'static str> {
    SUBSTANTIVE_SECTIONS
        .iter()
        .copied()
        .chain(OPTIONAL_SECTIONS)
}
