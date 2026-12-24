//! Scan-id and timestamp helpers.

use std::fs::File;
use std::io::Read;
use std::time::{SystemTime, UNIX_EPOCH};

mod timestamps;
pub use timestamps::now_timestamps;
#[cfg(test)]
use timestamps::render;

/// A random UUIDv4 in the canonical lowercase-hyphenated form Python's
/// `str(uuid.uuid4())` produces. Entropy from `/dev/urandom` (the
/// workspace carries no rand crate; scan ids only need uniqueness).
pub fn uuid4() -> String {
    let mut bytes = entropy("/dev/urandom");
    bytes[6] = (bytes[6] & 0x0f) | 0x40; // version 4
    bytes[8] = (bytes[8] & 0x3f) | 0x80; // RFC 4122 variant
    let h = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
    format!(
        "{}-{}-{}-{}-{}",
        h(&bytes[0..4]),
        h(&bytes[4..6]),
        h(&bytes[6..8]),
        h(&bytes[8..10]),
        h(&bytes[10..16])
    )
}

/// Sixteen bytes read from `device`.
fn entropy(device: &str) -> [u8; 16] {
    let mut bytes = [0u8; 16];
    if let Ok(mut f) = File::open(device) {
        let _ = f.read_exact(&mut bytes);
    } else {
        // Last-resort fallback: clock-derived. Still unique enough for
        // a scan id; never used on platforms with /dev/urandom.
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        bytes[..16].copy_from_slice(&now.as_nanos().to_le_bytes());
    }
    bytes
}

/// Python `str.strip()` (no args): trim Unicode whitespace from both
/// ends. `char::is_whitespace` is the closest Rust equivalent (see the
/// dialect-audit note in `detectors/mod.rs`).
pub fn py_strip(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace())
}

/// Python `s[:n]` character slicing.
pub fn py_slice(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uuid4_shape() {
        let u = uuid4();
        assert_eq!(u.len(), 36);
        let parts: Vec<&str> = u.split('-').collect();
        assert_eq!(
            parts.iter().map(|p| p.len()).collect::<Vec<_>>(),
            vec![8, 4, 4, 4, 12]
        );
        assert!(parts[2].starts_with('4'));
        assert_ne!(uuid4(), uuid4());
    }

    #[test]
    fn timestamps_shape() {
        let (iso, display) = now_timestamps();
        assert!(iso.ends_with("+00:00"));
        assert!(iso.contains('T'));
        assert!(display.ends_with(" UTC"));
    }

    #[test]
    fn slicing_and_strip() {
        assert_eq!(py_slice("héllo wörld", 7), "héllo w");
        assert_eq!(py_strip("  a b \t"), "a b");
    }

    #[test]
    fn without_an_entropy_device_the_clock_fills_the_id() {
        let bytes = entropy("/nonexistent-entropy-device");
        assert!(u128::from_le_bytes(bytes) > 0);
    }

    #[test]
    fn whole_seconds_drop_the_fraction() {
        assert_eq!(
            render(0, 0),
            (
                "1970-01-01T00:00:00+00:00".to_string(),
                "1970-01-01 00:00:00 UTC".to_string()
            )
        );
        assert_eq!(render(86_461, 5).0, "1970-01-02T00:01:01.000005+00:00");
    }
}
