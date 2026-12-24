//! The strict precheck of a decision.

use super::*;

/// Exact, host-collected bytes of all other known decision inputs. An absent
/// collection or external result is different from an empty one. The host is
/// responsible for including any additional inputs and establishing their origin.
#[derive(Debug, PartialEq, Eq)]
pub struct DecisionInputs {
    pub change: Vec<u8>,
    pub policy: Vec<u8>,
    pub options: Vec<u8>,
    pub collection: Option<Vec<u8>>,
    pub external: Option<Vec<u8>>,
    pub additional: BTreeMap<String, Vec<u8>>,
}

/// Checks pinned schemas, duplicates, subject, candidate bytes and independently
/// captured inputs. Success is not a publication authorization: the host must
/// ensure the snapshots are complete, authentic and current at publication and
/// synchronize the final check with publication. It must observe the real process
/// result and use a fresh verdict, not accept untrusted supplied status or cache.
pub fn strict_precheck_v1(
    before: &DecisionInputs,
    current_inputs: &DecisionInputs,
    verdict: &[u8],
    exit_code: Option<i32>,
    timed_out: bool,
    current_content: &BTreeMap<String, Option<Vec<u8>>>,
) -> Result<SubjectPrechecked, &'static str> {
    if before != current_inputs {
        return Err("decision inputs changed");
    }
    let change = parse_unique(&before.change)?;
    let result = parse_unique(verdict)?;
    if !validator(CHANGE_SCHEMA, &CHANGE_VALIDATOR).is_valid(&change) {
        return Err("change schema invalid");
    }
    if !validator(VERDICT_SCHEMA, &VERDICT_VALIDATOR).is_valid(&result) {
        return Err("verdict schema invalid");
    }
    let checks = result["checks"].as_array().ok_or("invalid checks")?;
    // IDs identify individual check instances, including the host-required
    // checks. Ambiguous or dangling references cannot support a safe precheck.
    let mut check_ids = BTreeSet::new();
    for check in checks {
        let id = check["id"].as_str().ok_or("invalid check ID")?;
        if !check_ids.insert(id) {
            return Err("duplicate check ID");
        }
    }
    for finding in result["findings"].as_array().ok_or("invalid findings")? {
        if let Some(id) = finding.get("check_id") {
            let id = id.as_str().ok_or("invalid finding check ID")?;
            if !check_ids.contains(id) {
                return Err("finding references unknown check");
            }
        }
    }
    let count = |status: &str| {
        checks
            .iter()
            .filter(|check| check["status"] == status)
            .count() as u64
    };
    let blocking = |status: &str| {
        checks
            .iter()
            .filter(|check| check["blocking"] == true && check["status"] == status)
            .count() as u64
    };
    let summary = &result["summary"];
    if summary["checks"] != checks.len() as u64
        || summary["passed"] != count("passed")
        || summary["failed"] != count("failed")
        || summary["not_checked"] != count("not_checked")
        || summary["blocking_failed"] != blocking("failed")
        || summary["blocking_not_checked"] != blocking("not_checked")
    {
        return Err("inconsistent verdict summary");
    }
    precheck_v1(
        &before.change,
        verdict,
        exit_code,
        timed_out,
        current_content,
    )
}
