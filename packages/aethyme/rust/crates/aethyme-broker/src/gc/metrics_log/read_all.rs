//! Reading a whole file under a deadline.

use super::*;

pub(in super::super) fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub(in super::super) fn read_all_until_with_clock<R, C>(
    reader: &mut R,
    deadline: Option<Instant>,
    mut now: C,
) -> std::io::Result<Option<Vec<u8>>>
where
    R: Read,
    C: FnMut() -> Instant,
{
    let mut bytes = Vec::new();
    let mut buffer = [0_u8; GC_FILE_READ_CHUNK_BYTES];
    loop {
        if deadline.is_some_and(|deadline| now() >= deadline) {
            return Ok(None);
        }
        let count = reader.read(&mut buffer)?;
        if count == 0 {
            if deadline.is_some_and(|deadline| now() >= deadline) {
                return Ok(None);
            }
            return Ok(Some(bytes));
        }
        if deadline.is_some()
            && bytes.len().saturating_add(count) > GC_METRICS_HEALTH_READ_LIMIT_BYTES
        {
            return Ok(None);
        }
        bytes.extend_from_slice(&buffer[..count]);
    }
}
