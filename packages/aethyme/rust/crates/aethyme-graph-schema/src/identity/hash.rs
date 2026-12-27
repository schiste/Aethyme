//! The length-prefixed BLAKE3 identifier hash.

use blake3::Hasher;

use crate::NodeKind;

/// Compute the 128-bit BLAKE3 hash over the length-prefixed identifier
/// tuple. The order of inputs is fixed forever (no schema versioning):
/// repo → file_path → symbol_name → kind_name.
///
/// Length-prefixing prevents concatenation ambiguity: without it,
/// repo="foo"+path="bar" hashes the same as repo="foob"+path="ar".
pub(super) fn compute_hash(
    kind: NodeKind,
    repo: &str,
    file_path: &str,
    symbol_name: &str,
) -> [u8; 16] {
    let mut hasher = Hasher::new();
    write_length_prefixed(&mut hasher, repo.as_bytes());
    write_length_prefixed(&mut hasher, file_path.as_bytes());
    write_length_prefixed(&mut hasher, symbol_name.as_bytes());
    write_length_prefixed(&mut hasher, kind.name().as_bytes());
    let full = hasher.finalize();
    let mut out = [0u8; 16];
    out.copy_from_slice(&full.as_bytes()[..16]);
    out
}

fn write_length_prefixed(hasher: &mut Hasher, bytes: &[u8]) {
    hasher.update(&(bytes.len() as u64).to_le_bytes());
    hasher.update(bytes);
}
