//! Derive the same conflict bit as ls-files -u from the complete private
//! index stage listing. Payloads after the first tab are opaque path bytes.
use super::SnapshotError;

pub(super) fn unmerged(stage: &[u8]) -> Result<bool, SnapshotError> {
    let bad = || SnapshotError::Git("incomplete or malformed ls-files --stage -z".into());
    if stage.is_empty() {
        return Ok(false);
    }
    let mut unmerged = false;
    for entry in stage.strip_suffix(&[0]).ok_or_else(bad)?.split(|b| *b == 0) {
        let tab = entry.iter().position(|b| *b == b'\t').ok_or_else(bad)?;
        let mut header = entry[..tab].split(|b| *b == b' ');
        let mode = header.next().ok_or_else(bad)?;
        let oid = header.next().ok_or_else(bad)?;
        let number = header.next().ok_or_else(bad)?;
        if entry.len() <= tab + 1
            || header.next().is_some()
            || mode.len() != 6
            || !mode.iter().all(|b| matches!(*b, b'0'..=b'7'))
            || !matches!(oid.len(), 40 | 64)
            || !oid.iter().all(u8::is_ascii_hexdigit)
        {
            return Err(bad());
        }
        match number {
            b"0" => {}
            b"1" | b"2" | b"3" => unmerged = true,
            _ => return Err(bad()),
        }
    }
    Ok(unmerged)
}

#[test]
fn validate_even_after_a_conflict() {
    let entry = |n| format!("100644 {} {n}\tfile\t\n\0", "a".repeat(40));
    assert!(!unmerged(entry(0).as_bytes()).unwrap());
    assert!(unmerged(entry(2).as_bytes()).unwrap());
    assert!(unmerged(format!("{}partial", entry(3)).as_bytes()).is_err());
    assert!(unmerged(entry(4).as_bytes()).is_err());
}
