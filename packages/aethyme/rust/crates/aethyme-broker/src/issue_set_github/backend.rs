//! The issue set backend over GitHub.

use super::*;

impl IssueSetBackend for GithubIssueSet<'_> {
    fn validate_labels(&mut self, labels: &BTreeSet<String>) -> Result<(), String> {
        let available: BTreeSet<String> = self
            .list(&format!("repos/{}/labels", self.repository))?
            .into_iter()
            .filter_map(|value| value.get("name").and_then(Value::as_str).map(str::to_owned))
            .collect();
        for label in labels {
            if label.contains(',') {
                return Err(format!(
                    "label {label:?} cannot be passed unambiguously to GitHub CLI"
                ));
            }
            if !available.contains(label) {
                return Err(format!(
                    "label {label:?} does not exist in {}",
                    self.repository
                ));
            }
        }
        Ok(())
    }

    fn find_marker(&mut self, marker: &str) -> Result<Vec<u64>, String> {
        let issues = self.list(&format!("repos/{}/issues?state=all", self.repository))?;
        marker_matches(&issues, marker)
    }

    fn has_marker(&mut self, number: u64, marker: &str) -> Result<bool, String> {
        Ok(self
            .issue(number)?
            .get("body")
            .and_then(Value::as_str)
            .is_some_and(|body| body.contains(marker)))
    }

    fn create(&mut self, entry: &Entry, marker: &str) -> Result<u64, String> {
        let mut file = tempfile::NamedTempFile::new().map_err(|e| e.to_string())?;
        file.write_all(marker.as_bytes())
            .map_err(|e| e.to_string())?;
        let mut args = vec![
            "issue".into(),
            "create".into(),
            "--title".into(),
            entry.title.clone(),
            "--body-file".into(),
            file.path().to_string_lossy().into_owned(),
        ];
        for label in &entry.labels {
            args.extend(["--label".into(), label.clone()]);
        }
        let output = self.write(args, "issues/set/create")?;
        let url = output
            .trim()
            .strip_prefix("https://github.com/")
            .ok_or("GitHub create returned an invalid URL")?;
        let parts: Vec<_> = url.split('/').collect();
        let repo_parts: Vec<_> = self.repository.split('/').collect();
        let number = match (parts.as_slice(), repo_parts.as_slice()) {
            ([owner, repo, "issues", number], [expected_owner, expected_repo])
                if owner.eq_ignore_ascii_case(expected_owner)
                    && repo.eq_ignore_ascii_case(expected_repo) =>
            {
                number.parse::<u64>().ok().filter(|number| *number > 0)
            }
            _ => None,
        }
        .ok_or("GitHub create returned no matching issue URL; reconcile before retrying")?;
        Ok(number)
    }

    fn update(&mut self, number: u64, entry: &Entry, body: &str) -> Result<(), String> {
        let current = self.issue(number)?;
        let marker = body
            .lines()
            .last()
            .filter(|line| line.starts_with("<!-- aethyme-issue-set:") && line.ends_with(" -->"))
            .ok_or("rendered issue body has no issue-set marker")?;
        if !current
            .get("body")
            .and_then(Value::as_str)
            .is_some_and(|body| body.contains(marker))
        {
            return Err(format!(
                "issue #{number} no longer has its issue-set marker"
            ));
        }
        let existing: BTreeSet<_> = current
            .get("labels")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|label| label.get("name").and_then(Value::as_str))
            .collect();
        let missing: Vec<_> = entry
            .labels
            .iter()
            .filter(|label| !existing.contains(label.as_str()))
            .cloned()
            .collect();
        if current.get("title").and_then(Value::as_str) == Some(entry.title.as_str())
            && current.get("body").and_then(Value::as_str) == Some(body)
            && missing.is_empty()
        {
            return Ok(());
        }
        let mut file = tempfile::NamedTempFile::new().map_err(|e| e.to_string())?;
        file.write_all(body.as_bytes()).map_err(|e| e.to_string())?;
        let mut args = vec![
            "issue".into(),
            "edit".into(),
            number.to_string(),
            "--title".into(),
            entry.title.clone(),
            "--body-file".into(),
            file.path().to_string_lossy().into_owned(),
        ];
        for label in missing {
            args.extend(["--add-label".into(), label]);
        }
        self.write(args, &format!("issues/{number}/set/update"))?;
        Ok(())
    }

    fn ensure_sub_issue(&mut self, parent: u64, child: u64) -> Result<bool, String> {
        let path = format!("repos/{}/issues/{parent}/sub_issues", self.repository);
        self.issue(parent)?;
        let id = self.database_id(child)?;
        let Some(relationships) = self.relationship_list(&path)? else {
            return Ok(false);
        };
        if contains_database_id(&relationships, id)? {
            return Ok(true);
        }
        self.write(
            vec![
                "api".into(),
                "-X".into(),
                "POST".into(),
                path,
                "-F".into(),
                format!("sub_issue_id={id}"),
            ],
            "issues/sub-issues",
        )?;
        Ok(true)
    }

    fn ensure_dependency(&mut self, issue: u64, blocked_by: u64) -> Result<bool, String> {
        let path = format!(
            "repos/{}/issues/{issue}/dependencies/blocked_by",
            self.repository
        );
        self.issue(issue)?;
        let id = self.database_id(blocked_by)?;
        let Some(relationships) = self.relationship_list(&path)? else {
            return Ok(false);
        };
        if contains_database_id(&relationships, id)? {
            return Ok(true);
        }
        self.write(
            vec![
                "api".into(),
                "-X".into(),
                "POST".into(),
                path,
                "-F".into(),
                format!("issue_id={id}"),
            ],
            "issues/dependencies",
        )?;
        Ok(true)
    }
}
