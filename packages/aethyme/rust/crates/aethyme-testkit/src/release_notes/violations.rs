//! The pairing of CHANGELOG entries and UPGRADING sections.

use super::{
    BREAKING_MARKER, REQUIRED_UPGRADE_HEADINGS, changelog_entries, is_marked_breaking,
    upgrade_anchor, upgrading_sections,
};

/// Every violation of the CHANGELOG/UPGRADING pairing, one message each.
pub fn contract_violations(changelog: &str, upgrading: &str) -> Vec<String> {
    let entries = changelog_entries(changelog);
    let upgrades = upgrading_sections(upgrading);
    let mut problems = Vec::new();
    for (version, entry) in &entries {
        let marked = is_marked_breaking(entry);
        match (marked, upgrades.contains_key(version)) {
            (true, false) => problems.push(format!(
                "CHANGELOG {version} is marked {BREAKING_MARKER} but UPGRADING.md has no `## v{version}` section"
            )),
            (false, true) => problems.push(format!(
                "UPGRADING.md has `## v{version}` but its CHANGELOG entry does not open with {BREAKING_MARKER}"
            )),
            _ => {}
        }
        let anchor = format!("UPGRADING.md#{}", upgrade_anchor(version));
        if marked && !entry.lines().next().unwrap_or("").contains(&anchor) {
            problems.push(format!(
                "CHANGELOG {version}: the {BREAKING_MARKER} line must link {anchor}"
            ));
        }
    }
    for (version, section) in &upgrades {
        if !entries.contains_key(version) {
            problems.push(format!(
                "UPGRADING.md has `## v{version}` but CHANGELOG.md has no `## [{version}] - <date>` entry"
            ));
        }
        for heading in REQUIRED_UPGRADE_HEADINGS {
            if !section.lines().any(|line| line.trim_end() == *heading) {
                problems.push(format!("UPGRADING.md v{version} is missing `{heading}`"));
            }
        }
    }
    problems
}
