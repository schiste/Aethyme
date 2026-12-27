//! Agents read `repo-act/SKILL.md` in full, so it stays a short index: past
//! lessons live in its `references/` topic files.

use std::fs;

use aethyme_testkit::repo_root;

const LIMIT_BYTES: usize = 8 * 1024;

/// Why `skill` is not a short index of exactly the `references` files.
fn index_problems(skill: &str, references: &[String]) -> Vec<String> {
    let mut problems = Vec::new();
    if skill.len() >= LIMIT_BYTES {
        problems.push(format!(
            "SKILL.md is {} bytes, the limit is under {LIMIT_BYTES}: move lessons to references/",
            skill.len()
        ));
    }
    for name in references {
        if !skill.contains(&format!("`references/{name}`")) {
            problems.push(format!("references/{name} is not in the index"));
        }
    }
    problems
}

#[test]
fn repo_act_skill_stays_a_short_index() {
    for tree in [".claude", ".codex"] {
        let directory = repo_root().join(tree).join("skills/repo-act");
        let skill = fs::read_to_string(directory.join("SKILL.md")).unwrap();
        let references: Vec<String> = fs::read_dir(directory.join("references"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        let mut problems = index_problems(&skill, &references);
        // Every file the index names must exist.
        for named in skill.split("`references/").skip(1) {
            let name = named.split('`').next().unwrap_or_default();
            if name.ends_with(".md") && !references.iter().any(|file| file == name) {
                problems.push(format!("references/{name} is indexed but missing"));
            }
        }
        assert!(problems.is_empty(), "{tree} repo-act: {problems:#?}");
    }
}

#[test]
fn index_check_refuses_an_overgrown_skill_and_accepts_a_short_index() {
    let references = ["tests.md".to_string()];
    let valid = "- Zero tests matched: `references/tests.md`\n";
    assert_eq!(index_problems(valid, &references), Vec::<String>::new());

    let overgrown = format!("{valid}{}", "x".repeat(LIMIT_BYTES));
    assert_eq!(index_problems(&overgrown, &references).len(), 1);
    assert_eq!(index_problems("no index\n", &references).len(), 1);
}
