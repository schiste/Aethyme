//! Linting a commit message against its type's policy.

use super::*;

/// Lint a commit message against the typed Aethyme hygiene contract.
/// Returns the exact Python result dict as an ordered [`Value`].
pub fn lint_commit_message(message: &str) -> Value {
    // Python: message.strip("\n") — newlines only.
    let stripped = message.trim_matches('\n');
    let mut errors: Vec<String> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();

    if py_strip(stripped).is_empty() {
        return obj(vec![
            ("ok", Value::Bool(false)),
            (
                "errors",
                Value::Array(vec![Value::str("Commit message is empty.")]),
            ),
            ("warnings", Value::Array(vec![])),
            ("subject", Value::Null),
            ("sections", Value::object()),
            ("required_sections", Value::Array(vec![])),
            ("recognized_sections", Value::Array(vec![])),
            ("body_required", Value::Bool(false)),
            ("memory_candidates", Value::Array(vec![])),
        ]);
    }

    let lines = crate::util::py_splitlines(stripped);
    let subject_line = py_strip(lines.first().copied().unwrap_or(""));
    let subject = parse_subject(subject_line, &mut errors);
    let sections = parse_sections(&lines[1.min(lines.len())..]);

    let subject_len = subject_line.chars().count();
    if subject_len > 72 {
        warnings.push(format!(
            "Subject is {subject_len} characters; prefer 72 or fewer."
        ));
    }

    if let Some(parsed) = &subject {
        if parsed.scope.is_none() {
            warnings.push(
                "Subject has no scope; prefer `type(scope): summary` for durable routing."
                    .to_string(),
            );
        }
    }

    let mut required_sections: &[&str] = &[];
    let mut body_required = false;
    if let Some(parsed) = &subject {
        let policy = commit_policy(&parsed.commit_type)
            .expect("parsed subjects always carry an allowed commit type");
        body_required = policy.body_required;
        required_sections = policy.required_sections;
        if body_required {
            let any_content = sections.iter().any(|(_, text)| !py_strip(text).is_empty());
            if !any_content {
                errors.push(format!(
                    "Structured body is required for substantive commits: {}.",
                    required_sections.join(", ")
                ));
            }
        }
    }

    for section_name in required_sections {
        match sections.iter().find(|(name, _)| name == section_name) {
            None => {
                errors.push(format!("Missing required section: {section_name}."));
            }
            Some((_, text)) => {
                if py_strip(text).is_empty() {
                    errors.push(format!("Section `{section_name}` must not be empty."));
                }
            }
        }
    }

    let memory_candidates = memory_candidates(&sections);
    obj(vec![
        ("ok", Value::Bool(errors.is_empty())),
        (
            "errors",
            Value::Array(errors.into_iter().map(Value::Str).collect()),
        ),
        (
            "warnings",
            Value::Array(warnings.into_iter().map(Value::Str).collect()),
        ),
        (
            "subject",
            match &subject {
                None => Value::Null,
                Some(parsed) => obj(vec![
                    ("type", Value::str(parsed.commit_type.clone())),
                    (
                        "scope",
                        match &parsed.scope {
                            Some(scope) => Value::str(scope.clone()),
                            None => Value::Null,
                        },
                    ),
                    ("summary", Value::str(parsed.summary.clone())),
                ]),
            },
        ),
        (
            "sections",
            Value::Object(
                sections
                    .iter()
                    .map(|(name, text)| (name.clone(), Value::str(text.clone())))
                    .collect(),
            ),
        ),
        (
            "recognized_sections",
            Value::Array(
                sections
                    .iter()
                    .map(|(name, _)| Value::str(name.clone()))
                    .collect(),
            ),
        ),
        (
            "required_sections",
            Value::Array(
                required_sections
                    .iter()
                    .map(|name| Value::str(*name))
                    .collect(),
            ),
        ),
        ("body_required", Value::Bool(body_required)),
        ("memory_candidates", Value::Array(memory_candidates)),
    ])
}

fn memory_candidates(sections: &[(String, String)]) -> Vec<Value> {
    let section_text = |name: &str| -> Option<&str> {
        sections
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, text)| text.as_str())
            .filter(|text| !text.is_empty())
    };
    let mut candidates = Vec::new();
    for (candidate_type, source_section) in [
        ("decision", "Decision"),
        ("memory-note", "Memory"),
        ("gotcha", "Risks"),
        ("validation-rule", "Validation"),
    ] {
        if let Some(text) = section_text(source_section) {
            candidates.push(obj(vec![
                ("type", Value::str(candidate_type)),
                ("source_section", Value::str(source_section)),
                ("summary", Value::str(first_line(text))),
            ]));
        }
    }
    candidates
}

fn first_line(text: &str) -> String {
    for line in crate::util::py_splitlines(text) {
        let stripped = py_strip(line);
        if !stripped.is_empty() {
            let without_prefix = stripped.strip_prefix("- ").unwrap_or(stripped);
            return py_strip(without_prefix).to_string();
        }
    }
    String::new()
}
