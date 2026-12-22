//! Read a length-bounded, label-free task stream from stdin. Never write into a checkout.
use aethyme_engine::explore::knowledge::replay;
use serde::Deserialize;
use std::io::{self, BufRead, Read};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Task {
    revision: String,
    question: String,
}

fn main() -> Result<(), &'static str> {
    let root = std::env::current_dir().map_err(|_| "missing root")?;
    let mut input = io::stdin().lock();
    loop {
        let mut bytes = Vec::new();
        let size = input
            .by_ref()
            .take(16385)
            .read_until(b'\n', &mut bytes)
            .map_err(|_| "input")?;
        if size == 0 {
            break;
        }
        if size > 16384 || !bytes.ends_with(b"\n") {
            return Err("invalid frame");
        }
        let task: Task = serde_json::from_slice(&bytes).map_err(|_| "invalid task")?;
        let report =
            replay::compare(&root, &task.revision, &task.question).map_err(|_| "invalid replay")?;
        println!("{report}");
    }
    Ok(())
}
