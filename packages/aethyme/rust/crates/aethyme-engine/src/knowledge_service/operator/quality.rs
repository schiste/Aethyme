//! Optional numeric projection of one explicitly selected offline comparison.
use super::*;
const MAX: u64 = 16384;

pub(super) fn read(root: &Path) -> Value {
    let Some(path) = std::env::var_os("AETHYME_KNOWLEDGE_M1_REPORT") else {
        return Value::Null;
    };
    let _span = crate::phase_spans::span("knowledge_quality_report");
    let path = Path::new(&path);
    if !path.is_absolute()
        || root.canonicalize().ok().as_deref()
            != path.parent().and_then(Path::parent).and_then(Path::parent)
        || !path.ends_with(".aethyme/logs/reading-quality.json")
    {
        return Value::Null;
    }
    load(path).unwrap_or_else(|| json!({"status":"unavailable"}))
}

fn load(path: &Path) -> Option<Value> {
    if path.canonicalize().ok()? != path || !path.is_file() {
        return None;
    }
    let file = std::fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(MAX + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX {
        return None;
    }
    project(&serde_json::from_slice(&bytes).ok()?)
}

fn project(data: &Value) -> Option<Value> {
    let split = match data["split"].as_str()? {
        s @ ("heldout" | "operator" | "tuning") => s,
        _ => return None,
    };
    let k = data["k"].as_u64()?;
    if data["schema_version"] != "aethyme-retrieval-monitor-v1" || !(1..=10000).contains(&k) {
        return None;
    }
    let mut out = json!({"status":"observed","split":split,"k":k,"publication_authorized":false});
    let mut total = None;
    for name in [
        "precision",
        "recall",
        "candidate_recall",
        "ndcg",
        "grounded_answer",
        "unsafe",
    ] {
        let row = &data["metrics"][name];
        let n = row["n"].as_u64()?;
        let missing = row["unknown"].as_u64()?;
        let size = n.checked_add(missing)?;
        if !(1..=1000000).contains(&size) || total.replace(size).is_some_and(|s| s != size) {
            return None;
        }
        out[name] = metric(row, n, missing)?;
    }
    Some(out)
}

fn metric(row: &Value, n: u64, missing: u64) -> Option<Value> {
    let mut out =
        json!({"n":n,"unknown":missing,"ci95":null,"baseline":null,"candidate":null,"delta":null});
    if n == 0 {
        return ["baseline", "candidate", "delta", "ci95"]
            .iter()
            .all(|key| row[*key].is_null())
            .then_some(out);
    }
    let a = row["baseline"].as_f64()?;
    let b = row["candidate"].as_f64()?;
    let d = row["delta"].as_f64()?;
    if !(0.0..=1.0).contains(&a) || !(0.0..=1.0).contains(&b) || (b - a - d).abs() > 1e-9 {
        return None;
    }
    out["baseline"] = json!(a);
    out["candidate"] = json!(b);
    out["delta"] = json!(d);
    if n >= 30 {
        let ci = row["ci95"].as_array()?;
        if ci.len() != 2 {
            return None;
        }
        let (low, high) = (ci[0].as_f64()?, ci[1].as_f64()?);
        if low < -1. || high > 1. || low > high {
            return None;
        }
        out["ci95"] = json!([low, high]);
    } else if !row["ci95"].is_null() {
        return None;
    }
    Some(out)
}
#[cfg(test)]
mod tests;
