//! The producer permit and valid names.

use super::*;

/// Appointed local producer permission, never deserializable or cloneable.
#[derive(Debug)]
pub struct ProducerPermit {
    pub(super) producer: String,
    pub(super) generation: i64,
    pub(super) policy: VerifierPolicy,
    pub(super) epoch: crate::local_authority::Epoch,
    pub(super) target: String,
}

impl ProducerPermit {
    pub fn generation(&self) -> i64 {
        self.generation
    }

    pub fn producer(&self) -> &str {
        &self.producer
    }

    pub fn policy(&self) -> &VerifierPolicy {
        &self.policy
    }
}

pub(super) fn valid_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
}
