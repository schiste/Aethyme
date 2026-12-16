//! `DECISIONS.md`: the queue of questions for the human. The code-proof
//! skill's `scripts/status.py` is the parser of record: an entry is a
//! heading `## D<n> [open] <question>`, switched to `[ruled]` once the human
//! has answered, and the template's example sits in an HTML comment that is
//! ignored. An open entry blocks only the work it names, but the lane's
//! session loop ends and waits when none remain unblocked, so the broker
//! treats any open entry as "awaiting a decision" and refuses `resume`.

use std::path::Path;

use serde::Serialize;

use super::lane::ProjectLane;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OpenDecision {
    /// `D1`, `D2`, ...
    pub id: String,
    pub question: String,
}

fn strip_comments(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("<!--") {
        let Some(length) = rest[start..].find("-->") else {
            break;
        };
        out.push_str(&rest[..start]);
        rest = &rest[start + length + 3..];
    }
    out.push_str(rest);
    out
}

/// The open entries of `text`, in file order.
pub fn parse_open(text: &str) -> Vec<OpenDecision> {
    strip_comments(text)
        .lines()
        .filter_map(|line| {
            let rest = line.strip_prefix("##")?;
            let body = rest.trim_start();
            if body.len() == rest.len() {
                return None;
            }
            let number_end = body
                .strip_prefix('D')?
                .find(|c: char| !c.is_ascii_digit())
                .map(|at| at + 1)?;
            if number_end < 2 {
                return None;
            }
            let (id, after) = body.split_at(number_end);
            let tail = after.trim_start();
            if tail.len() == after.len() {
                return None;
            }
            let question = tail.strip_prefix("[open]")?.trim();
            Some(OpenDecision {
                id: id.to_string(),
                question: question.to_string(),
            })
        })
        .collect()
}

/// Open entries of the lane's `DECISIONS.md` in `workdir`; none when absent.
pub fn read_open(workdir: &Path, lane: ProjectLane) -> Vec<OpenDecision> {
    std::fs::read_to_string(workdir.join(lane.state_dir()).join("DECISIONS.md"))
        .map(|text| parse_open(&text))
        .unwrap_or_default()
}
