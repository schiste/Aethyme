//! Stable identifiers of a budget outcome.

/// `env-budget:<repository>:<metric>`, with the repository fingerprint
/// shortened: stable for the pair, short enough for an issue marker.
pub fn fingerprint(repository: &str, metric: &str) -> String {
    use sha2::Digest;
    let digest = format!("{:x}", sha2::Sha256::digest(repository.as_bytes()));
    // Hook metric names are free text; an issue fingerprint is not.
    let metric: String = metric
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .take(96)
        .collect();
    format!("env-budget:{}:{metric}", &digest[..12])
}

/// The outcome `key` for a metric: the name itself when it already is one
/// (1-64 of `A-Z a-z 0-9 . _ -`), otherwise a sanitized prefix and a digest
/// of the full name, so two free-text names never share an issue.
pub fn outcome_key(metric: &str) -> String {
    use sha2::Digest;
    let valid = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-');
    if (1..=64).contains(&metric.len()) && metric.chars().all(valid) {
        return metric.to_string();
    }
    let digest = format!("{:x}", sha2::Sha256::digest(metric.as_bytes()));
    let prefix: String = metric
        .chars()
        .map(|c| if valid(c) { c } else { '_' })
        .take(51)
        .collect();
    if prefix.is_empty() {
        digest[..12].to_string()
    } else {
        format!("{prefix}-{}", &digest[..12])
    }
}
