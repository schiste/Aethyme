//! Keeping the receipt within its size bound.

use super::*;

fn bounded_text(text: &str, limit: usize) -> String {
    text.chars()
        .filter(|character| !character.is_control())
        .take(limit)
        .collect()
}

/// Truncate a pass's lists (and its error texts) until the receipt fits
/// [`MAX_RECEIPT_BYTES`]; the totals keep counting what was dropped.
pub fn cap(receipt: &mut Receipt) -> Vec<u8> {
    if let Some(error) = receipt.last_error.as_mut() {
        *error = bounded_text(error, 512);
    }
    if let Some(pass) = receipt.last_pass.as_mut() {
        pass.errors.truncate(20);
        pass.repositories.truncate(100);
        for error in &mut pass.errors {
            *error = bounded_text(error, 512);
        }
    }
    loop {
        let bytes = serde_json::to_vec(receipt).unwrap_or_default();
        if bytes.len() <= MAX_RECEIPT_BYTES {
            return bytes;
        }
        let Some(pass) = receipt.last_pass.as_mut() else {
            return bytes;
        };
        let longest = pass.candidates.len().max(pass.skipped.len());
        if longest == 0 {
            // Nothing left to drop but the lists of tools and consumers.
            pass.top_consumers = None;
            pass.errors.clear();
            if serde_json::to_vec(receipt).unwrap_or_default().len() > MAX_RECEIPT_BYTES {
                receipt.last_pass = None;
            }
            continue;
        }
        let keep = longest / 2;
        pass.candidates.truncate(keep);
        pass.skipped.truncate(keep);
    }
}
