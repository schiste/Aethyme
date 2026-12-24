//! What is recorded about one walked file.

use super::*;

pub(in crate::filesystem) struct FileMeta {
    pub(in crate::filesystem) byte_size: u64,
    pub(in crate::filesystem) content_hash: String,
}

pub(in crate::filesystem) fn read_metadata(
    path: &Path,
    max_size: u64,
) -> std::io::Result<Option<FileMeta>> {
    let metadata = std::fs::metadata(path)?;
    let byte_size = metadata.len();
    if byte_size > max_size {
        return Ok(None);
    }
    let bytes = std::fs::read(path)?;
    let mut hasher = Hasher::new();
    hasher.update(&bytes);
    let hash = hasher.finalize();
    // 32 hex chars = 16 bytes = 128 bits. Enough for collision
    // resistance in the indexer's contexts (content-duplicate
    // detection across paths).
    let content_hash = hex_encode_first_n(hash.as_bytes(), 16);
    Ok(Some(FileMeta {
        byte_size,
        content_hash,
    }))
}

fn hex_encode_first_n(bytes: &[u8], n: usize) -> String {
    let mut out = String::with_capacity(n * 2);
    for b in bytes.iter().take(n) {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

pub(in crate::filesystem) fn non_code_format_label(
    format: &aethyme_graph_schema::NonCodeFormat,
) -> &'static str {
    use aethyme_graph_schema::NonCodeFormat::*;
    match format {
        Markdown => "markdown",
        Yaml => "yaml",
        Json => "json",
        Toml => "toml",
        Plain => "plain",
        Other(_) => "other",
    }
}
