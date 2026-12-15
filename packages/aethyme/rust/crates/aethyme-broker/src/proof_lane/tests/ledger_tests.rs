use super::{NOON_MS, row};
use crate::proof_lane::ledger::{self, ProofOutcome};

#[test]
fn one_invalid_utf8_byte_costs_one_line_not_the_ledger() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let first = row("f", "d1", ProofOutcome::Proved, NOON_MS);
    let second = row("g", "d2", ProofOutcome::Refuted, NOON_MS + 1);
    ledger::append(&root, std::slice::from_ref(&first)).unwrap();
    let path = ledger::ledger_path(&root);
    let mut bytes = std::fs::read(&path).unwrap();
    bytes.extend_from_slice(b"{\"schema\":\"x\xff\xfe\"}\n");
    std::fs::write(&path, bytes).unwrap();
    ledger::append(&root, std::slice::from_ref(&second)).unwrap();

    let (rows, invalid) = ledger::load(&root);
    assert_eq!(rows, [first, second]);
    assert_eq!(invalid, 1);
}
