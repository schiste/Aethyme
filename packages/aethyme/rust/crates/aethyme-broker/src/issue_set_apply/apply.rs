//! Planning and applying an issue set.

use super::*;

fn resolve_existing(
    manifest: &ValidatedManifest,
    journal: &mut Journal,
    backend: &mut dyn IssueSetBackend,
) -> Result<(), String> {
    let entries: BTreeMap<_, _> = std::iter::once(&manifest.manifest.parent)
        .chain(&manifest.manifest.issues)
        .map(|entry| (entry.key.clone(), entry))
        .collect();
    let labels = entries
        .values()
        .flat_map(|entry| entry.labels.iter().cloned())
        .collect();
    backend.validate_labels(&labels)?;
    // Resolve every existing issue and pending create before the first write.
    for key in &manifest.order {
        let marker = format!(
            "<!-- aethyme-issue-set:{}/{key} -->",
            manifest.manifest.set_id
        );
        if let Some(number) = journal.numbers.get(key) {
            if *number == 0 || !backend.has_marker(*number, &marker)? {
                return Err(format!(
                    "issue #{number} no longer carries the expected marker for {key}"
                ));
            }
            continue;
        }
        let matches = backend.find_marker(&marker)?;
        match matches.as_slice() {
            [number] if *number > 0 => {
                journal.numbers.insert(key.clone(), *number);
                journal.pending.remove(key);
            }
            [] if journal.pending.contains(key) => {
                return Err(format!(
                    "create for {key} has an unknown outcome; inspect GitHub and reconcile before retrying"
                ));
            }
            [] => {}
            _ => return Err(format!("ambiguous issue-set marker for {key}")),
        }
    }
    let mut allocated = BTreeSet::new();
    if journal
        .numbers
        .iter()
        .filter(|(key, _)| entries.contains_key(*key))
        .any(|(_, number)| !allocated.insert(*number))
    {
        return Err("multiple issue-set keys refer to the same GitHub issue".into());
    }
    Ok(())
}

/// Plan using the same locked journal and recovery checks as apply. This never
/// writes GitHub or changes the journal, including for uncertain creates.
pub(crate) fn plan(
    manifest: &ValidatedManifest,
    run_dir: &Path,
    repository: &str,
    backend: &mut dyn IssueSetBackend,
) -> Result<BTreeMap<String, Option<u64>>, String> {
    let (mut journal, _path, _lock) = open_journal(manifest, run_dir, repository)?;
    resolve_existing(manifest, &mut journal, backend)?;
    Ok(manifest
        .order
        .iter()
        .map(|key| (key.clone(), journal.numbers.get(key).copied()))
        .collect())
}

/// The caller must have checked the target repository's trusted policy before
/// constructing a backend. An unknown create is never repeated without first
/// finding its exact marker; an absent marker leaves the set blocked.
pub(crate) fn apply(
    manifest: &ValidatedManifest,
    run_dir: &Path,
    repository: &str,
    backend: &mut dyn IssueSetBackend,
) -> Result<BTreeMap<String, u64>, String> {
    let (mut journal, journal_path, _lock) = open_journal(manifest, run_dir, repository)?;
    resolve_existing(manifest, &mut journal, backend)?;
    let entries: BTreeMap<_, _> = std::iter::once(&manifest.manifest.parent)
        .chain(&manifest.manifest.issues)
        .map(|entry| (entry.key.clone(), entry))
        .collect();
    let mut allocated: BTreeSet<u64> = journal.numbers.values().copied().collect();
    save(&journal_path, &journal)?;
    for key in &manifest.order {
        if journal.numbers.contains_key(key) {
            continue;
        }
        let marker = format!(
            "<!-- aethyme-issue-set:{}/{key} -->",
            manifest.manifest.set_id
        );
        journal.pending.insert(key.clone());
        save(&journal_path, &journal)?;
        let number = backend.create(entries[key], &marker)?;
        if number == 0 || !allocated.insert(number) {
            return Err(format!(
                "create for {key} returned an invalid or duplicate issue number"
            ));
        }
        journal.numbers.insert(key.clone(), number);
        journal.pending.remove(key);
        save(&journal_path, &journal)?;
    }
    // Recheck every marker after creation and before making any links. A
    // malformed create result must never link an unrelated existing issue.
    for key in &manifest.order {
        let marker = format!(
            "<!-- aethyme-issue-set:{}/{key} -->",
            manifest.manifest.set_id
        );
        let number = journal.numbers[key];
        if !backend.has_marker(number, &marker)? {
            return Err(format!(
                "issue #{number} no longer carries the expected marker for {key}"
            ));
        }
    }
    let parent = journal.numbers[&manifest.manifest.parent.key];
    let mut fallback_children = Vec::new();
    for entry in &manifest.manifest.issues {
        let child = journal.numbers[&entry.key];
        if !backend.ensure_sub_issue(parent, child)? {
            fallback_children.push(child);
        }
    }
    let mut fallback_dependencies: BTreeMap<String, Vec<u64>> = BTreeMap::new();
    for entry in entries.values() {
        for dependency in &entry.depends_on {
            let blocked_by = journal.numbers[dependency];
            if !backend.ensure_dependency(journal.numbers[&entry.key], blocked_by)? {
                fallback_dependencies
                    .entry(entry.key.clone())
                    .or_default()
                    .push(blocked_by);
            }
        }
    }
    for key in &manifest.order {
        let mut content = manifest.render_body(key, &journal.numbers)?;
        if key == &manifest.manifest.parent.key && !fallback_children.is_empty() {
            content.push_str("\n\n### Sub-issues\n");
            for child in &fallback_children {
                content.push_str(&format!("- [ ] #{child}\n"));
            }
        }
        if let Some(dependencies) = fallback_dependencies.get(key) {
            content.push_str("\n\nDepends on: ");
            content.push_str(
                &dependencies
                    .iter()
                    .map(|number| format!("#{number}"))
                    .collect::<Vec<_>>()
                    .join(", "),
            );
        }
        let body = format!(
            "{}\n\n<!-- aethyme-issue-set:{}/{key} -->\n",
            content, manifest.manifest.set_id
        );
        backend.update(journal.numbers[key], entries[key], &body)?;
    }
    Ok(journal.numbers)
}
