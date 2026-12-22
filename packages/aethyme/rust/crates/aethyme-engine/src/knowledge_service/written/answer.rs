use super::ledger::{Status, now_ms, path, update};
use super::*;

/// Record the owner's typed answer and tell the agent what to do next. Only a
/// message that is nothing but an answer counts, so quoted text never does.
pub fn answer(common: &Path, prompt: &str) -> Option<String> {
    let (status, numbers) = parse(prompt)?;
    path(common)
        .is_file()
        .then(|| record(common, status, &numbers).1)
}

/// The same answer given as a command, which the owner runs with `!`. That
/// passes no hook, so the pre-tool hook can refuse every call an agent makes.
pub(super) fn command(common: &Path, args: &[String]) -> Outcome<Value> {
    let (status, numbers) = parse(&args.join(" ")).ok_or("invalid")?;
    let (ok, message) = record(common, status, &numbers);
    let word = if ok { "ok" } else { "invalid" };
    Ok(json!({"schema_version":1,"ok":ok,"status":word,"result":{"message":message}}))
}

fn record(common: &Path, status: Status, numbers: &BTreeSet<u64>) -> (bool, String) {
    let _span = crate::phase_spans::span("knowledge_written_answer");
    let listed = numbers
        .iter()
        .map(u64::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    let recorded = update(common, |ledger| {
        if numbers.iter().any(|n| !ledger.questions.contains_key(n)) {
            return Err("invalid");
        }
        for (number, question) in &mut ledger.questions {
            if numbers.contains(number) {
                question.status = status;
                question.changed_ms = now_ms();
            }
        }
        Ok(())
    });
    let message = match (recorded, status) {
        (Ok(()), Status::Approved) => format!(
            "The user approved knowledge question(s) {listed} in writing. Run `aethyme knowledge apply` in the worktree that asked, then commit the changed .aethyme/knowledge files."
        ),
        (Ok(()), _) => format!(
            "The user rejected knowledge question(s) {listed}. Leave those records as drafts and do not ask again unless the wording changes."
        ),
        (Err("invalid"), _) => format!(
            "No answer was recorded: {listed} includes a number Aethyme never asked about. Show the user the open question numbers."
        ),
        (Err(_), _) => format!(
            "The answer for knowledge question(s) {listed} could not be saved. Ask the user to repeat it."
        ),
    };
    (recorded.is_ok(), message)
}

pub(super) fn parse(prompt: &str) -> Option<(Status, BTreeSet<u64>)> {
    let text = prompt.trim();
    if text.len() > 128 {
        return None;
    }
    let text = text.trim_end_matches('.').to_ascii_lowercase();
    let mut words = text
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|w| !w.is_empty() && *w != "and");
    let status = match words.next()? {
        "approve" | "approved" => Status::Approved,
        "reject" | "rejected" => Status::Rejected,
        _ => return None,
    };
    let numbers = words
        .map(|w| w.parse().ok())
        .collect::<Option<BTreeSet<u64>>>()?;
    (!numbers.is_empty()).then_some((status, numbers))
}
