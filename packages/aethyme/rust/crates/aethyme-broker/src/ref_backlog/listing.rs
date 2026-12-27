//! Listing the tracking refs of a remote.

use super::*;

/// Run Git in `root` within `budget`, in its own process group so a timeout
/// also stops any remote helper. `input` is fed on standard input.
pub(crate) fn run_git(
    root: &std::path::Path,
    args: &[&str],
    input: Option<&[u8]>,
    budget: Duration,
) -> Result<std::process::Output, String> {
    let mut command = crate::git::git_command();
    command
        .args(args)
        .current_dir(root)
        .env("GIT_OPTIONAL_LOCKS", "0");
    let result = match input {
        Some(bytes) => {
            let mut file = tempfile::tempfile().map_err(|error| error.to_string())?;
            file.write_all(bytes)
                .and_then(|()| file.rewind())
                .map_err(|error| error.to_string())?;
            crate::bounded_output::output_with_input_limited(
                &mut command,
                file,
                budget,
                LISTING_MAX_BYTES,
            )
        }
        None => crate::bounded_output::output_limited_in_owned_group(
            &mut command,
            budget,
            LISTING_MAX_BYTES,
        ),
    }
    .map_err(|error| format!("cannot run git {}: {error}", args.first().unwrap_or(&"")))?;
    match result {
        LimitedOutput::Completed(output) if output.status.success() => Ok(output),
        LimitedOutput::Completed(output) => Err(format!(
            "git {} failed: {}",
            args.first().unwrap_or(&""),
            String::from_utf8_lossy(&output.stderr).trim()
        )),
        LimitedOutput::Deadline => Err(format!(
            "git {} exceeded its deadline",
            args.first().unwrap_or(&"")
        )),
        LimitedOutput::OutputLimit => Err(format!(
            "git {} output exceeded its cap",
            args.first().unwrap_or(&"")
        )),
    }
}

/// Every ref under `refs/remotes/<remote>/`, in name order.
pub(super) fn list_tracking_refs(
    root: &std::path::Path,
    remote: &str,
    budget: Duration,
) -> Result<Vec<TrackingRef>, String> {
    let prefix = format!("refs/remotes/{remote}/");
    let output = run_git(
        root,
        &[
            "for-each-ref",
            "--sort=refname",
            "--format=%(objectname) %(refname) %(symref)",
            &prefix,
        ],
        None,
        budget,
    )?;
    let text =
        std::str::from_utf8(&output.stdout).map_err(|_| "ref listing was not UTF-8".to_string())?;
    let mut refs = Vec::new();
    for line in text.lines() {
        let mut fields = line.splitn(3, ' ');
        let (Some(object_id), Some(refname), symref) =
            (fields.next(), fields.next(), fields.next())
        else {
            return Err("ref listing line was malformed".into());
        };
        let Some(name) = refname.strip_prefix(&prefix) else {
            return Err("ref listing returned a ref outside its namespace".into());
        };
        refs.push(TrackingRef {
            name: name.to_string(),
            object_id: object_id.to_string(),
            symbolic: symref.is_some_and(|symref| !symref.is_empty()),
        });
    }
    Ok(refs)
}

/// Whether `remote`'s fetch refspec is exactly the standard one, so that
/// every ref below `refs/remotes/<remote>/` is a mirror of a remote branch.
pub(super) fn standard_fetch_refspec(
    root: &std::path::Path,
    remote: &str,
    budget: Duration,
) -> Result<bool, String> {
    let key = format!("remote.{remote}.fetch");
    let mut command = crate::git::git_command();
    command
        .args(["config", "--get-all", &key])
        .current_dir(root)
        .env("GIT_OPTIONAL_LOCKS", "0");
    let result = crate::bounded_output::output_limited_in_owned_group(&mut command, budget, 65_536)
        .map_err(|error| format!("cannot read the fetch refspec: {error}"))?;
    let LimitedOutput::Completed(output) = result else {
        return Err("reading the fetch refspec exceeded its bound".into());
    };
    // Exit 1: no such key.
    if !output.status.success() {
        return Ok(false);
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let expected = format!("+refs/heads/*:refs/remotes/{remote}/*");
    Ok(text.lines().map(str::trim).collect::<Vec<_>>() == [expected.as_str()])
}
