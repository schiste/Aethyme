use super::*;

/// Scan, and with `options.apply` repair, every target.
pub fn run(set: &MatchSet, targets: &[Target], locations: &Locations, options: &Options) -> Report {
    run_with_hook(set, targets, locations, options, &mut |_, _| {})
}

/// [`run`] with a hook called right before each compare-and-swap check
/// (tests use it to change the file under the writer).
pub fn run_with_hook(
    set: &MatchSet,
    targets: &[Target],
    locations: &Locations,
    options: &Options,
    hook: &mut dyn FnMut(&Path, usize),
) -> Report {
    let started = Instant::now();
    let mut files = Vec::new();
    for target in targets {
        if options
            .deadline
            .is_some_and(|deadline| Instant::now() + WORST_CASE_PER_FILE > deadline)
        {
            files.push(empty_report(target, "budget_exhausted", None));
            continue;
        }
        files.push(process(set, target, locations, options, hook));
    }
    let matched = files.iter().map(|file| file.findings.len()).sum();
    let repaired = files
        .iter()
        .flat_map(|file| &file.findings)
        .filter(|finding| finding.state == "repaired")
        .count();
    let mut phases = BTreeMap::new();
    phases.insert("total", elapsed_ms(started));
    Report {
        mode: if options.apply { "apply" } else { "check" },
        auto: options.auto,
        managed_entries: set.entries.len(),
        files,
        matched,
        repaired,
        phases_ms: phases,
    }
}

pub(super) fn empty_report(
    target: &Target,
    state: &'static str,
    detail: Option<String>,
) -> FileReport {
    FileReport {
        agent: target.kind.agent(),
        kind: target.kind,
        file: target.path.clone(),
        state,
        detail,
        writable: target.writable,
        servers: 0,
        already_managed: 0,
        findings: Vec::new(),
        backup: None,
        attempts: 0,
        phases_ms: BTreeMap::new(),
    }
}
