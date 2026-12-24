//! Searching source text with ripgrep.

use super::*;

pub(super) fn source_text_files_with_ripgrep(
    repo: &Path,
    terms: &[String],
    max_files: usize,
    max_line_refs: usize,
    ripgrep_bin: &OsStr,
) -> Vec<AnswerItem> {
    if terms.is_empty() || max_files == 0 {
        return Vec::new();
    }

    let mut hits_by_file: std::collections::BTreeMap<String, TextHit> =
        std::collections::BTreeMap::new();
    let mut needs_native_fallback = false;

    for chunk in terms.chunks(8) {
        let pattern = chunk
            .iter()
            .map(|t| regex::escape(t))
            .collect::<Vec<_>>()
            .join("|");
        if pattern.is_empty() {
            continue;
        }
        let lowered_terms: Vec<String> = chunk.iter().map(|t| t.to_ascii_lowercase()).collect();
        let output = match std::process::Command::new(ripgrep_bin)
            .arg("-i")
            .arg("--no-heading")
            .arg("--with-filename")
            .arg("--line-number")
            .arg("--max-filesize")
            .arg(SOURCE_TEXT_FILE_SIZE_CAP_BYTES.to_string())
            .arg("--no-messages")
            .arg("-e")
            .arg(&pattern)
            .arg(repo)
            .output()
        {
            Ok(output) if output.status.success() || output.status.code() == Some(1) => output,
            Ok(_) | Err(_) => {
                needs_native_fallback = true;
                break;
            }
        };
        if !output.stdout.is_empty() {
            ingest_rg_output(&output.stdout, repo, &lowered_terms, &mut hits_by_file);
        }
    }

    if needs_native_fallback {
        hits_by_file = native_text_hits(repo, terms);
    }

    let mut ranked: Vec<TextHit> = hits_by_file.into_values().collect();
    // Sort by composite score: (suffix_class_rank desc, distinct_terms
    // desc, hit_count desc, path asc). suffix_class_rank pushes executable
    // source ahead of locale data / changelogs so the agent doesn't see a
    // wall of i18n JSON files when their query terms happen to be common
    // words.
    // Mirrors the Python helper's role-aware penalty without porting the
    // full heuristic (deferred to session 4+).
    ranked.sort_by(|a, b| {
        suffix_class_rank(&b.path)
            .cmp(&suffix_class_rank(&a.path))
            .then_with(|| b.matched_terms.len().cmp(&a.matched_terms.len()))
            .then_with(|| b.hit_count.cmp(&a.hit_count))
            .then_with(|| a.path.cmp(&b.path))
    });

    ranked
        .into_iter()
        .take(max_files)
        .map(|hit| {
            let matched_count = hit.matched_terms.len();
            let confidence: f64 = if matched_count >= 3 {
                0.84
            } else if matched_count == 2 {
                0.78
            } else {
                0.70
            };
            let reason = if matched_count >= 2 {
                "Source text matched multiple request terms in executable code; \
                 line refs are evidence, not filename-only hints."
            } else {
                "Source text matched one request term; verify the line context \
                 before treating as authoritative."
            };
            let mut line_refs: Vec<&TextLineRef> = hit.line_refs.iter().collect();
            // Highest-scoring lines = most distinct matched terms,
            // then earliest line number for stability.
            line_refs.sort_by(|a, b| {
                b.matched_terms
                    .len()
                    .cmp(&a.matched_terms.len())
                    .then_with(|| a.line.cmp(&b.line))
            });
            let line_refs_json: Vec<serde_json::Value> = line_refs
                .into_iter()
                .take(max_line_refs)
                .map(|r| {
                    serde_json::json!({
                        "line": r.line,
                        "text": r.text,
                        "matched_terms": r.matched_terms,
                    })
                })
                .collect();
            let evidence = serde_json::json!({
                "source": "source-text-search",
                "matched_terms": hit.matched_terms.iter().collect::<Vec<_>>(),
                "hit_count": hit.hit_count,
                "line_refs": line_refs_json,
            });
            AnswerItem {
                kind: "source_text_file".into(),
                target: hit.path.clone(),
                path: Some(hit.path),
                status: "candidate".into(),
                confidence,
                reason: reason.into(),
                role: "candidate".into(),
                evidence,
            }
        })
        .collect()
}

fn ingest_rg_output(
    stdout: &[u8],
    repo: &Path,
    lowered_terms: &[String],
    hits_by_file: &mut std::collections::BTreeMap<String, TextHit>,
) {
    let text = match std::str::from_utf8(stdout) {
        Ok(s) => s,
        Err(_) => return,
    };
    for line in text.lines() {
        // ripgrep default format: <path>:<line>:<text>
        let mut parts = line.splitn(3, ':');
        let abs_path = match parts.next() {
            Some(p) => p,
            None => continue,
        };
        let line_no: u64 = match parts.next().and_then(|n| n.parse().ok()) {
            Some(n) => n,
            None => continue,
        };
        let line_text = parts.next().unwrap_or("");
        let rel_path = match Path::new(abs_path).strip_prefix(repo) {
            Ok(p) => p.to_string_lossy().to_string(),
            Err(_) => abs_path.to_string(),
        };
        record_text_line(&rel_path, line_no, line_text, lowered_terms, hits_by_file);
    }
}

pub(super) fn record_text_line(
    rel_path: &str,
    line_no: u64,
    line_text: &str,
    lowered_terms: &[String],
    hits_by_file: &mut std::collections::BTreeMap<String, TextHit>,
) {
    let lower = line_text.to_ascii_lowercase();
    let matched: Vec<String> = lowered_terms
        .iter()
        .filter(|term| lower.contains(term.as_str()))
        .cloned()
        .collect();
    if matched.is_empty() {
        return;
    }
    let entry = hits_by_file
        .entry(rel_path.to_string())
        .or_insert_with(|| TextHit {
            path: rel_path.to_string(),
            matched_terms: std::collections::BTreeSet::new(),
            hit_count: 0,
            line_refs: Vec::new(),
        });
    for term in &matched {
        entry.matched_terms.insert(term.clone());
    }
    entry.hit_count += 1;
    // Cap stored line refs per file to bound memory; the ranking step
    // picks the top N by term coverage afterwards.
    if entry.line_refs.len() < 32 {
        entry.line_refs.push(TextLineRef {
            line: line_no,
            text: line_text.trim().chars().take(220).collect(),
            matched_terms: matched,
        });
    }
}
