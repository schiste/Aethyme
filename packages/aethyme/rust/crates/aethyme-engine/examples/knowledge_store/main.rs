//! Offline, serial qualification probe. Build only as an example.
mod data;
mod storage;
mod trial;

use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Instant;

type Rows = BTreeMap<String, Vec<u8>>;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.len() != 3 || std::env::var("AETHYME_KNOWLEDGE_STORE_PROBE").as_deref() != Ok("1") {
        return Err("opt in and supply backend, JSONL fixture and simulated participants".into());
    }
    let participants: usize = args[2].parse()?;
    if !matches!(participants, 1 | 10 | 50 | 100 | 250 | 500 | 1000) {
        return Err("unsupported scenario".into());
    }
    let path = Path::new(&args[1]);
    let (rows, digest) = data::load(path)?;
    let dir = tempfile::tempdir()?;
    let result = trial::run(&args[0], &rows, dir.path(), participants)?;
    println!(
        "{}",
        json!({
            "schema":"aethyme.knowledge.store-probe/v1","fixture_sha256":digest,
            "backend":args[0],"simulated":participants,"executing_peak":1,
            "logical_bytes":rows.iter().map(|(k,v)|k.len()+v.len()).sum::<usize>(),
            "source_bytes":path.metadata()?.len(),"measurements":result,
            "physical_concurrency":null,"cpu_ms":null,"peak_rss_bytes":null,
            "storage_reads":null,"storage_writes":null,"process_cache":"reopen_then_warm",
            "qualification":"requires_independent_envelopes"
        })
    );
    Ok(())
}

#[cfg(test)]
mod tests;
