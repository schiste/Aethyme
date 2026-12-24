//! The `check-contract` command.

use super::*;

/// Run the check. `args` excludes the leading `check-contract` word.
pub fn run(args: &[String]) -> u8 {
    let parsed = match parse_args(args) {
        Ok(Some(parsed)) => parsed,
        Ok(None) => {
            print!("{USAGE}");
            return 0;
        }
        Err(message) => {
            eprintln!("ERROR: {message}");
            eprint!("{USAGE}");
            return 2;
        }
    };

    let repo_root = match repo_root() {
        Ok(root) => root,
        Err(message) => {
            eprintln!("ERROR: {message}");
            return 2;
        }
    };

    let consumers_doc = parsed
        .consumers_doc
        .clone()
        .unwrap_or_else(|| repo_root.join(DEFAULT_CONSUMERS_DOC));
    let doc_text = match std::fs::read_to_string(&consumers_doc) {
        Ok(text) => text,
        Err(_) => {
            eprintln!(
                "ERROR: {} not found — cannot determine tracked symbols.",
                consumers_doc.display()
            );
            return 2;
        }
    };
    let tracked = extract_tracked_symbols(&doc_text);
    if tracked.is_empty() {
        eprintln!(
            "ERROR: no tracked symbols extracted from consumers doc — \
             the doc may be empty or malformed."
        );
        return 2;
    }

    let text_violations = find_text_consumer_violations(&text_consumer_checks(&repo_root));
    if !text_violations.is_empty() {
        eprintln!("ERROR: forbidden removed command references found in text consumers:");
        for (path, patterns) in &text_violations {
            eprintln!("  - {path}");
            for pattern in patterns {
                eprintln!("    contains: {pattern}");
            }
        }
        eprintln!(
            "Deployed artifacts and agent instructions must spell commands \
             `aethyme ...` — the product path carries no Python."
        );
        return 1;
    }

    let diff_lines = match read_requested_diff(&repo_root, &parsed.base, parsed.committed) {
        Ok(lines) => lines,
        Err(message) => {
            eprintln!("ERROR: {message}");
            return 2;
        }
    };
    if diff_lines.is_empty() {
        println!("clean: empty diff against base, nothing to check.");
        return 0;
    }

    let findings = match find_touched_symbols(&diff_lines, &tracked) {
        Ok(findings) => findings,
        Err(message) => {
            eprintln!("ERROR: could not scan tracked cross-process symbols: {message}");
            return 2;
        }
    };
    if findings.is_empty() {
        println!(
            "clean: no tracked cross-process symbols touched on removed lines \
             (checked {} symbols).",
            tracked.len()
        );
        return 0;
    }

    let mut sources = Vec::new();
    if let Some(path) = &parsed.pr_body {
        sources.push(DecisionSource {
            label: format!("PR body ({})", path.display()),
            text: std::fs::read_to_string(path)
                .map_err(|error| format!("could not read the file: {error}")),
        });
    }
    if parsed.commit_messages {
        sources.push(commit_message_source(&repo_root, &parsed.base));
    }
    let lookup = || associated_pull_request_sources(&repo_root);
    let merged_pr: Option<&dyn Fn() -> Vec<DecisionSource>> = if parsed.merged_pr {
        Some(&lookup)
    } else {
        None
    };
    let (sources, verdict) = decide(sources, merged_pr);

    println!("Cross-process symbols touched on removed lines:");
    for (symbol, lines) in &findings {
        println!("  - `{symbol}` ({} removed line(s))", lines.len());
    }
    println!();
    match verdict {
        Verdict::Declared { decision, source } => {
            println!(
                "Contract decision in {source}: **{}** — treating as deliberate.",
                decision.label()
            );
            0
        }
        Verdict::JustifiedNone {
            source,
            justification,
        } => {
            // The finding stays printed above; this records why the author
            // says it is spurious, so a reviewer sees both.
            println!(
                "Contract decision in {source}: **none**, justified — treating \
                 as deliberate.\n  justification: {justification}"
            );
            0
        }
        Verdict::UnjustifiedNone | Verdict::Undeclared => {
            eprint!("{}", failure_message(&verdict, &sources));
            1
        }
    }
}
