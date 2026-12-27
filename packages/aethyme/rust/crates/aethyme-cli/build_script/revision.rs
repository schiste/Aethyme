//! The commit and revision this build is made from.

use super::*;

fn is_full_oid(value: &str) -> bool {
    matches!(value.len(), 40 | 64) && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub(super) fn source_revision(manifest_dir: Option<&Path>) -> (String, String, bool) {
    let Some(manifest_dir) = manifest_dir else {
        return (String::new(), String::new(), true);
    };
    let Some(commit) = git_output(
        manifest_dir,
        &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"],
    )
    .filter(|value| is_full_oid(value)) else {
        return (String::new(), String::new(), true);
    };

    // Screen configuration before diff: local includes can redirect Git to
    // unbounded inputs, clean filters can execute commands, and sparse
    // checkouts omit tracked paths. These modes use conservative identity and
    // always recheck rather than running an incomplete dirty scan.
    let Some((_, sparse_checkout)) = local_git_config_state(manifest_dir) else {
        return (commit.clone(), format!("{commit}-dirty"), true);
    };
    if sparse_checkout {
        return (commit.clone(), format!("{commit}-dirty"), true);
    }

    // Compare the worktree with the exact commit, against a private index.
    // The fixed HEAD attribute source prevents untracked .gitattributes files
    // from changing this build identity. Unsupported Git versions fail closed.
    let Some(index_file) = copied_git_index_for_diff(manifest_dir) else {
        return (commit.clone(), format!("{commit}-dirty"), true);
    };
    let diff_code = git_exit_code(
        manifest_dir,
        &[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--ignore-submodules=none",
            "--quiet",
            "HEAD",
            "--",
        ],
        &index_file.path,
    );
    match diff_code {
        Some(0) => (commit.clone(), commit, false),
        Some(1) => (commit.clone(), format!("{commit}-dirty"), false),
        // Exit codes other than 0 (clean) and 1 (differences), or failure to
        // start Git, leave dirty state unknown. Report conservatively and make
        // Cargo recheck the build script on the next invocation.
        _ => (commit.clone(), format!("{commit}-dirty"), true),
    }
}
