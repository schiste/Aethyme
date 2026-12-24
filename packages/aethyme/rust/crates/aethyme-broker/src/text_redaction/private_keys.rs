//! Private key blocks.

/// Where a PEM or PGP private key begins. Certificates and public keys are not
/// secrets, and are left alone.
pub(super) fn private_key_block(lower: &str) -> Option<usize> {
    lower.match_indices("-----begin").find_map(|(index, _)| {
        let header = lower.get(index..)?.lines().next()?;
        header.contains("private key").then_some(index)
    })
}

/// Whether `line` opens a private key block that continues on later lines.
pub(crate) fn opens_private_key(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    private_key_block(&lower).is_some_and(|index| !lower[index..].contains("-----end"))
}

/// Whether `line` closes a PEM or PGP block.
pub(crate) fn closes_key_block(line: &str) -> bool {
    line.to_ascii_lowercase().contains("-----end")
}
