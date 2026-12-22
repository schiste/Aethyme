use super::*;
use storage::Store;

pub(super) fn run(name: &str, rows: &Rows, dir: &Path, n: usize) -> Result<serde_json::Value> {
    let file = dir.join("index");
    let start = Instant::now();
    let mut db = Store::open(name, &file)?;
    db.update(&file, rows, None)?;
    drop(db);
    let build = start.elapsed().as_micros();
    let initial = file.metadata()?.len();
    let start = Instant::now();
    let mut db = Store::open(name, &file)?;
    let reopen = start.elapsed().as_micros();
    let mut timings = BTreeMap::new();
    for prefix in ["path/", "symbol/", "term/", "depends_on/"] {
        let keys: Vec<_> = rows.keys().filter(|k| k.starts_with(prefix)).collect();
        if keys.is_empty() {
            return Err("empty query family".into());
        }
        let mut ns = Vec::new();
        for i in 0..n.max(100) {
            let key = keys[i * 7919 % keys.len()];
            let start = Instant::now();
            let found = db.get(key)?;
            ns.push(start.elapsed().as_nanos());
            if found.as_ref() != rows.get(key) {
                return Err("result mismatch".into());
            }
        }
        timings.insert(prefix, summary(ns));
    }
    let mut commits = Vec::new();
    let mut previous: Option<String> = None;
    for actor in 0..n {
        let key = format!("change/{actor}");
        let delta = Rows::from([(key.clone(), actor.to_le_bytes().to_vec())]);
        let start = Instant::now();
        db.update(&file, &delta, previous.as_deref())?;
        commits.push(start.elapsed().as_nanos());
        if let Some(old) = previous
            && db.get(&old)?.is_some()
        {
            return Err("stale posting".into());
        }
        previous = Some(key);
    }
    let before_compact = file.metadata()?.len();
    let start = Instant::now();
    db.compact(&file)?;
    let compact = start.elapsed().as_micros();
    drop(db);
    let db = Store::open(name, &file)?;
    if db.get(&format!("change/{}", n - 1))? != Some((n - 1).to_le_bytes().to_vec()) {
        return Err("lost commit".into());
    }
    for (k, v) in rows {
        if db.get(k)?.as_ref() != Some(v) {
            return Err("recovery mismatch".into());
        }
    }
    drop(db);
    Ok(
        json!({"build_us":build,"reopen_us":reopen,"initial_bytes":initial,"queries":timings,
        "mutation":summary(commits),"pre_compaction_bytes":before_compact,"compaction_us":compact,
        "retained_bytes":file.metadata()?.len(),"verified_postings":rows.len()}),
    )
}

fn summary(mut ns: Vec<u128>) -> serde_json::Value {
    let first = ns[0];
    ns.sort_unstable();
    let pct = |p: usize, min| (ns.len() >= min).then(|| ns[(ns.len() * p).div_ceil(100) - 1]);
    json!({"samples":ns.len(),"first_ns":first,"p50_ns":pct(50,1),"p95_ns":pct(95,20),"p99_ns":pct(99,100)})
}
