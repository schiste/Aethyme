//! Repairing entries a seed cannot trust.

use super::*;

/// The most staged-vs-HEAD differences the seeded hash will repair; more
/// than this is rare enough that the full hash is the simpler answer.
const SEED_STAGED_REPAIR_LIMIT: usize = 2_000;

/// Put every index entry that differs from HEAD back to HEAD's version in the
/// seeded index. An index that has staged edits, additions or removals is
/// then equal to `read-tree HEAD` apart from stat data, which is exactly what
/// the full hash starts from. Unmerged entries, too many differences, or an
/// unexpected listing decline (the caller's `write-tree` check still proves
/// the outcome).
pub(super) fn repair_staged_entries(
    git: &SeededGit<'_>,
    quiescent: &mut bool,
) -> Result<(), SeedFallback> {
    let listed = git(
        &[
            "diff-index",
            "--cached",
            "--raw",
            "--no-renames",
            "--no-abbrev",
            "-z",
            "HEAD",
            "--",
        ],
        quiescent,
    )?;
    if listed.is_empty() {
        return Ok(());
    }
    // `-z` output: ":<old mode> <new mode> <old sha> <new sha> <status>" NUL
    // <path> NUL, repeated.
    let mut restore: Vec<String> = Vec::new();
    let mut remove: Vec<Vec<u8>> = Vec::new();
    let mut fields = listed.split(|byte| *byte == 0).filter(|f| !f.is_empty());
    while let Some(meta) = fields.next() {
        let path = fields.next().ok_or(SeedFallback::GitFailed)?;
        let meta = std::str::from_utf8(meta).map_err(|_| SeedFallback::GitFailed)?;
        let mut parts = meta
            .strip_prefix(':')
            .ok_or(SeedFallback::GitFailed)?
            .split(' ');
        let (Some(old_mode), Some(_), Some(old_sha), Some(_), Some(status)) = (
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
        ) else {
            return Err(SeedFallback::GitFailed);
        };
        match status {
            "A" => remove.push(path.to_vec()),
            "M" | "T" | "D" => {
                let path = std::str::from_utf8(path).map_err(|_| SeedFallback::GitFailed)?;
                restore.push(format!("{old_mode},{old_sha},{path}"));
            }
            // Unmerged or anything unknown: the full hash.
            _ => return Err(SeedFallback::IndexNotHead),
        }
        if restore.len() + remove.len() > SEED_STAGED_REPAIR_LIMIT {
            return Err(SeedFallback::IndexNotHead);
        }
    }
    // Removals first, so a file/directory swap does not collide.
    for chunk in remove.chunks(200) {
        let paths = chunk
            .iter()
            .map(|path| std::str::from_utf8(path).map_err(|_| SeedFallback::GitFailed))
            .collect::<Result<Vec<_>, _>>()?;
        let mut args: Vec<&str> = vec!["update-index", "--force-remove", "--"];
        args.extend(paths);
        git(&args, quiescent)?;
    }
    for chunk in restore.chunks(200) {
        let mut args: Vec<&str> = vec!["update-index", "--add", "--replace"];
        for entry in chunk {
            args.push("--cacheinfo");
            args.push(entry);
        }
        git(&args, quiescent)?;
    }
    Ok(())
}

/// Whether any tracked path has an attribute that makes Git convert content
/// on its way in or out (`text`, `eol`, `crlf`, `filter`, `ident`,
/// `working-tree-encoding`): set, or set to a value. Unspecified and unset
/// (`-text`, `binary`) convert nothing. Git resolves every attribute source
/// (the tree's files, `info/attributes`, the user's and the system's).
pub(in super::super) fn attributes_convert_content(
    root: &Path,
    index_file: &str,
    paths: &[u8],
) -> Result<bool, SeedFallback> {
    let _span = crate::phase_telemetry::span("tree_hash_seed_attributes");
    let args = [
        "check-attr",
        "--stdin",
        "-z",
        "text",
        "eol",
        "crlf",
        "filter",
        "ident",
        "working-tree-encoding",
    ];
    let mut command = git_command();
    command
        .args(args)
        .current_dir(root)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_INDEX_FILE", index_file);
    // Bounded like every other Git call of the hash: the paths come from a
    // file (the bounded runner feeds stdin from one), and a stalled child
    // ends at the git deadline instead of holding a lifecycle claim. A
    // timeout is `GitFailed`, which the caller answers with the full hash.
    let mut input = tempfile::tempfile().map_err(|_| SeedFallback::GitFailed)?;
    input
        .write_all(paths)
        .and_then(|()| input.seek(SeekFrom::Start(0)).map(|_| ()))
        .map_err(|_| SeedFallback::GitFailed)?;
    let args_display = args.join(" ");
    let started = Instant::now();
    let deadline = effective_git_deadline(&args_display, git_timeout(), started)
        .map_err(|_| SeedFallback::GitFailed)?;
    let budget =
        remaining_git_budget(&args_display, deadline).map_err(|_| SeedFallback::GitFailed)?;
    let output = match crate::bounded_output::output_with_input_limited(
        &mut command,
        input,
        budget,
        MAX_WORKING_TREE_HASH_OUTPUT_BYTES,
    ) {
        Ok(crate::bounded_output::LimitedOutput::Completed(output)) => output,
        Ok(_) => {
            note_git_timeout();
            return Err(SeedFallback::GitFailed);
        }
        Err(_) => return Err(SeedFallback::GitFailed),
    };
    if !output.status.success() {
        return Err(SeedFallback::GitFailed);
    }
    // `-z` output: <path> NUL <attribute> NUL <value> NUL, repeated.
    let fields: Vec<&[u8]> = output.stdout.split(|byte| *byte == 0).collect();
    let records = fields.len() / 3;
    if records == 0 && !output.stdout.is_empty() {
        return Err(SeedFallback::GitFailed);
    }
    for record in 0..records {
        let value = fields[record * 3 + 2];
        if value != b"unspecified" && value != b"unset" {
            return Ok(true);
        }
    }
    Ok(false)
}
