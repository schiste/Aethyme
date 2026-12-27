//! Checking the generated policy's receipt and content.

use super::*;

pub(in crate::deploy) fn policy_receipt_body_is_intact(
    receipt: &crate::agents::GeneratedPolicyReceipt,
) -> bool {
    if policy_sha256(&receipt.policy_body) == receipt.policy_sha256 {
        return true;
    }
    crate::bridge::strip_appended_bridge(&receipt.policy_body)
        .is_some_and(|body| policy_sha256(&body) == receipt.policy_sha256)
}

pub(in crate::deploy) fn verify_policy_content(
    actual: &str,
    canonical: &str,
) -> (bool, PolicyProvenance) {
    let receipt = generated_policy_receipt(actual);
    if !crate::bridge::bridge_block_is_valid(actual) {
        return match receipt {
            Some(receipt) => (
                false,
                PolicyProvenance::ModifiedAfterGeneration {
                    generator_version: receipt.generator_version,
                },
            ),
            None => (false, PolicyProvenance::Unmanaged),
        };
    }
    if policy_matches_canonical(actual, canonical) {
        return (true, PolicyProvenance::Current);
    }
    let canonical_receipt = generated_policy_receipt(canonical)
        .expect("rendered canonical policy always carries provenance");
    if let Some(receipt) = receipt {
        if !policy_receipt_body_is_intact(&receipt) {
            return (
                false,
                PolicyProvenance::ModifiedAfterGeneration {
                    generator_version: receipt.generator_version,
                },
            );
        }
        if receipt.policy_sha256 == canonical_receipt.policy_sha256 {
            return (true, PolicyProvenance::Current);
        }
        return (
            false,
            PolicyProvenance::StaleGenerated {
                generator_version: receipt.generator_version,
            },
        );
    }
    if looks_like_generated_agents_document(actual) {
        let normalized = format!("{}\n", actual.trim_end());
        return (
            policy_sha256(&normalized) == canonical_receipt.policy_sha256,
            PolicyProvenance::LegacyGenerated,
        );
    }
    (false, PolicyProvenance::Unmanaged)
}

fn policy_matches_canonical(actual: &str, canonical: &str) -> bool {
    if actual == canonical {
        return true;
    }
    if actual.matches(crate::BLOCK_BEGIN).count() != 1
        || actual.matches(crate::BLOCK_END).count() != 1
    {
        return false;
    }
    let managed = format!(
        "{}\n{}\n{}",
        crate::BLOCK_BEGIN,
        canonical.trim_end(),
        crate::BLOCK_END
    );
    crate::render::splice_generated_block(actual, &managed) == actual
}
