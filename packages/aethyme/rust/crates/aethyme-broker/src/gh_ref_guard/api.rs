//! Assessing `gh api`.

use super::*;

pub(super) fn assess_api(tokens: &[&str], repository: &str) -> Verdict {
    if let Some(request) = parse_review_thread_request(tokens) {
        return match request.kind {
            ReviewThreadRequestKind::Lookup => Verdict::NoRefWrite,
            ReviewThreadRequestKind::Reply | ReviewThreadRequestKind::Resolve => Verdict::SafeWrite,
        };
    }
    if is_safe_write(tokens, repository) {
        return Verdict::SafeWrite;
    }
    if let ["-X", "DELETE", path] = tokens {
        return match branch_ref_path(path, repository) {
            Some(branch) => Verdict::DeleteBranch(branch),
            None => unverifiable(format!(
                "`gh api -X DELETE {path}` is not exactly \
                 repos/{repository}/git/refs/heads/<branch>"
            )),
        };
    }
    // A read: one endpoint, and only allowlisted read flags.
    let mut endpoint = None;
    let mut iter = tokens.iter();
    while let Some(&token) = iter.next() {
        if API_READ_FLAGS.contains(&token) {
            continue;
        }
        if API_READ_PAIRS.contains(&token) {
            let header = matches!(token, "-H" | "--header");
            match iter.next() {
                // Only content-negotiation headers: anything else might
                // override the method.
                Some(value)
                    if !header || {
                        let value = value.to_ascii_lowercase();
                        value.starts_with("accept:") || value.starts_with("x-github-api-version:")
                    } =>
                {
                    continue;
                }
                _ => return unverifiable("a gh api header or value the broker cannot vouch for"),
            }
        }
        if !token.starts_with('-') && endpoint.is_none() {
            endpoint = Some(token);
            continue;
        }
        return unverifiable(format!(
            "`gh api` token {token:?} can set a method or a body; only a plain GET or the exact \
             `-X DELETE repos/<owner>/<repo>/git/refs/heads/<branch>` is accepted"
        ));
    }
    match endpoint {
        Some(endpoint) if !endpoint.to_ascii_lowercase().contains("graphql") => Verdict::NoRefWrite,
        Some(_) => unverifiable("gh api graphql can run a mutation"),
        None => unverifiable("gh api without an endpoint"),
    }
}

/// The branch in exactly `repos/<owner>/<repo>/git/refs/heads/<branch>`.
/// Only plain branch characters; no encoding, dot segments, doubled or
/// trailing slashes, so the path GitHub routes is the path checked.
fn branch_ref_path(path: &str, repository: &str) -> Option<String> {
    let branch = path
        .strip_prefix("repos/")?
        .strip_prefix(repository)?
        .strip_prefix("/git/refs/heads/")?;
    let plain = |segment: &str| {
        !segment.is_empty()
            && segment != "."
            && segment != ".."
            && !segment.ends_with(".lock")
            && segment
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    };
    branch.split('/').all(plain).then(|| branch.to_string())
}
