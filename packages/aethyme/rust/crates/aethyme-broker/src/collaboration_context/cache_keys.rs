//! Epochs, versions and keys of cached answers.

use super::*;

pub(super) fn epoch_of(visibility: &dyn Visibility) -> Option<i64> {
    i64::try_from(visibility.epoch()).ok()
}

/// One posting's version: a digest of its live, visible contributions with
/// their attached brief and retention boundary.
fn version_of(posted: &BTreeSet<Posted>) -> String {
    let mut digest = Sha256::new();
    for entry in posted {
        let until = entry
            .until_ms
            .map_or_else(|| "released".to_string(), |ms| ms.to_string());
        digest.update(
            format!(
                "{}\t{}\t{}\n",
                entry.id,
                entry.brief.as_deref().unwrap_or("-"),
                until
            )
            .as_bytes(),
        );
    }
    hex(&digest.finalize())
}

/// The cache key, and how many postings it covers.
pub(super) fn cache_key_of(
    format: &str,
    query_value: &Value,
    scoped: &[bool],
    by_key: &BTreeMap<Vec<u8>, BTreeSet<Posted>>,
    broad: &BTreeSet<Posted>,
    unreadable: &[String],
    visibility: &dyn Visibility,
) -> (String, usize) {
    let versioned = |key: &[u8], posted: &BTreeSet<Posted>| {
        let mut entry = key_value(key);
        if let Value::Object(members) = &mut entry {
            let mut list: Vec<(String, Value)> = members
                .iter()
                .map(|(name, value)| (name.to_string(), value.clone()))
                .collect();
            list.push(("version".into(), text(&version_of(posted))));
            *members = Object::new(list).expect("distinct keys");
        }
        entry
    };
    let mut dependencies: Vec<Value> = by_key
        .iter()
        .map(|(key, posted)| versioned(key, posted))
        .collect();
    dependencies.push(versioned(&[TAG_BROAD], broad));
    let count = dependencies.len();
    let cache_input = object(vec![
        ("format", text(format)),
        ("query", query_value.clone()),
        // Whether each envelope, in query order, is provably about the
        // scope: read from retained snapshots, so it can change when one is
        // reclaimed while the envelope itself does not.
        (
            "analysis_scoped",
            Value::Array(scoped.iter().map(|bit| Value::Bool(*bit)).collect()),
        ),
        ("dependencies", Value::Array(dependencies)),
        (
            "unreadable",
            Value::Array(unreadable.iter().map(|id| text(id)).collect()),
        ),
        ("visibility", text(visibility.name())),
        ("visibility_epoch", text(&visibility.epoch().to_string())),
    ]);
    (
        format!(
            "sha256:{}",
            hex(&Sha256::digest(cache_input.to_canonical_bytes()))
        ),
        count,
    )
}
