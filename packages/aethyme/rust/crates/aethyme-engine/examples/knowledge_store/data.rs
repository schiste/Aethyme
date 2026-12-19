use super::*;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, Read};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    id: String,
    path: String,
    symbol: String,
    text: String,
    depends_on: Vec<String>,
}

pub(super) fn load(path: &Path) -> Result<(Rows, String)> {
    const LIMIT: u64 = 4 * 1024 * 1024;
    let file = std::fs::File::open(path)?;
    if !file.metadata()?.is_file() || file.metadata()?.len() > LIMIT {
        return Err("fixture too large or not regular".into());
    }
    let mut digest = Sha256::new();
    let mut records = std::collections::BTreeSet::new();
    let mut index = BTreeMap::<String, std::collections::BTreeSet<String>>::new();
    let mut total = 0;
    for line in BufReader::new(file.take(LIMIT + 1)).split(b'\n') {
        let line = line?;
        total += line.len() + 1;
        if total > LIMIT as usize || records.len() >= 10_000 || line.len() > 8192 {
            return Err("fixture limit exceeded".into());
        }
        digest.update(&line);
        digest.update(b"\n");
        let row: Record = serde_json::from_slice(&line)?;
        if row.id.is_empty() || row.id.len() > 128 || !records.insert(row.id.clone()) {
            return Err("invalid or duplicate id".into());
        }
        for (prefix, key) in [("path", row.path), ("symbol", row.symbol)] {
            if key.is_empty() {
                return Err("empty selector".into());
            }
            index
                .entry(format!("{prefix}/{key}"))
                .or_default()
                .insert(row.id.clone());
        }
        for word in row.text.split_whitespace().take(128) {
            index
                .entry(format!("term/{}", word.to_lowercase()))
                .or_default()
                .insert(row.id.clone());
        }
        index
            .entry(format!("depends_on/{}", row.id))
            .or_default()
            .extend(row.depends_on);
        if index.len() > 50_000 {
            return Err("posting budget exceeded".into());
        }
    }
    if records.is_empty() {
        return Err("no input".into());
    }
    let mut rows = Rows::new();
    for (key, values) in index {
        if values.iter().any(|id| !records.contains(id)) {
            return Err("dangling edge".into());
        }
        rows.insert(key, bincode::serialize(&values)?);
    }
    Ok((rows, format!("{:x}", digest.finalize())))
}
