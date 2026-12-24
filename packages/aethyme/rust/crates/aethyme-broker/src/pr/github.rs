//! Loading a pull request through `gh`.

use super::*;

pub(super) fn load_pr(
    main_root: &Path,
    head_branch: &str,
    options: &PrCheckOptions,
) -> Result<Option<Value>, PrError> {
    if let Some(number) = options.pr_number {
        return run_gh_json(
            main_root,
            &[
                "pr".into(),
                "view".into(),
                number.to_string(),
                "--json".into(),
                PR_VIEW_FIELDS.into(),
            ],
        )
        .map(Some);
    }

    let listed = run_gh_json(
        main_root,
        &[
            "pr".into(),
            "list".into(),
            "--state".into(),
            "open".into(),
            "--base".into(),
            options.target_branch.clone(),
            "--head".into(),
            head_branch.to_string(),
            "--limit".into(),
            "1".into(),
            "--json".into(),
            PR_LIST_FIELDS.into(),
        ],
    )?;
    let Some(first) = listed.as_array().and_then(|items| items.first()) else {
        return Ok(None);
    };
    let number = i64_value(first, "number").unwrap_or_default();
    if number <= 0 {
        return Ok(None);
    }
    run_gh_json(
        main_root,
        &[
            "pr".into(),
            "view".into(),
            number.to_string(),
            "--json".into(),
            PR_VIEW_FIELDS.into(),
        ],
    )
    .map(Some)
}

const PR_LIST_FIELDS: &str =
    "number,title,url,body,headRefName,headRefOid,baseRefName,isDraft,reviewDecision,updatedAt";

const PR_VIEW_FIELDS: &str = "number,title,url,body,headRefName,headRefOid,baseRefName,isDraft,\
reviewDecision,updatedAt,comments,reviews,statusCheckRollup";

fn run_gh_json(cwd: &Path, args: &[String]) -> Result<Value, PrError> {
    let output = Command::new("gh")
        .args(args)
        .current_dir(cwd)
        .output()
        .map_err(|source| PrError::Spawn {
            args: args.join(" "),
            source,
        })?;
    if !output.status.success() {
        return Err(PrError::Gh {
            args: args.join(" "),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
        });
    }
    serde_json::from_slice(&output.stdout).map_err(|source| PrError::Json {
        args: args.join(" "),
        source,
    })
}
