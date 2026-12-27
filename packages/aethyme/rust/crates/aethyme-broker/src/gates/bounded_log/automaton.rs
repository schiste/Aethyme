//! The pattern automaton of the classifier.

use super::*;

pub(super) const DFA_COLUMNS: usize = 128;

pub(super) const MAX_DFA_STATES: usize = 475;

pub(super) const MAX_TEST_TIMEOUT_DFA_STATES: usize = 64;

const NO_DFA_STATE: u16 = u16::MAX;

pub(super) struct DfaNode {
    pub(in super::super) transitions: [u16; DFA_COLUMNS],
    pub(in super::super) failure: u16,
    pub(in super::super) outputs: u64,
}

impl DfaNode {
    pub(super) fn new() -> Self {
        Self {
            transitions: [NO_DFA_STATE; DFA_COLUMNS],
            failure: 0,
            outputs: 0,
        }
    }
}

pub(super) struct PatternDfa {
    pub(in super::super) nodes: Vec<DfaNode>,
}

static CLASSIFIER_DFA: OnceLock<PatternDfa> = OnceLock::new();

static NON_CACHEABLE_TEST_TIMEOUT_DFA: OnceLock<PatternDfa> = OnceLock::new();

pub(super) fn classifier_dfa() -> &'static PatternDfa {
    CLASSIFIER_DFA.get_or_init(|| build_dfa(CLASSIFIER_PATTERNS, MAX_DFA_STATES, "classifier"))
}

pub(super) fn non_cacheable_test_timeout_dfa() -> &'static PatternDfa {
    NON_CACHEABLE_TEST_TIMEOUT_DFA.get_or_init(|| {
        build_dfa(
            NON_CACHEABLE_TEST_TIMEOUT_PATTERNS,
            MAX_TEST_TIMEOUT_DFA_STATES,
            "non-cacheable test-timeout",
        )
    })
}

fn build_dfa(patterns: &[&str], max_states: usize, kind: &str) -> PatternDfa {
    assert!(
        patterns.len() <= u64::BITS as usize,
        "DFA pattern mask is too small"
    );
    let mut nodes = Vec::with_capacity(max_states);
    nodes.push(DfaNode::new());

    for (pattern_index, pattern) in patterns.iter().enumerate() {
        let mut state = 0usize;
        for byte in pattern.bytes() {
            let column = byte.to_ascii_lowercase() as usize;
            debug_assert!(column < DFA_COLUMNS);
            let next = nodes[state].transitions[column];
            state = if next == NO_DFA_STATE {
                assert!(nodes.len() < max_states, "{kind} DFA state cap exceeded");
                let next = u16::try_from(nodes.len()).expect("pattern DFA fits in u16");
                nodes[state].transitions[column] = next;
                nodes.push(DfaNode::new());
                next as usize
            } else {
                next as usize
            };
        }
        nodes[state].outputs |= 1u64 << pattern_index;
    }

    let mut pending = VecDeque::with_capacity(nodes.len());
    for column in 0..DFA_COLUMNS {
        let next = nodes[0].transitions[column];
        if next == NO_DFA_STATE {
            nodes[0].transitions[column] = 0;
        } else {
            nodes[next as usize].failure = 0;
            pending.push_back(next);
        }
    }

    while let Some(state) = pending.pop_front() {
        let state_index = state as usize;
        let failure_index = nodes[state_index].failure as usize;
        nodes[state_index].outputs |= nodes[failure_index].outputs;

        for column in 0..DFA_COLUMNS {
            let next = nodes[state_index].transitions[column];
            if next == NO_DFA_STATE {
                nodes[state_index].transitions[column] = nodes[failure_index].transitions[column];
            } else {
                nodes[next as usize].failure = nodes[failure_index].transitions[column];
                pending.push_back(next);
            }
        }
    }

    debug_assert!(nodes.len() <= max_states);
    PatternDfa { nodes }
}
