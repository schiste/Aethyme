//! Laying a map out as columns.

use super::pool::{put_u32, to_u32};
use super::{MAGIC, Pool, bad};
use crate::main_graph::{ImportMap, MainGraphError};

pub(crate) fn encode(map: &ImportMap) -> Result<Vec<u8>, MainGraphError> {
    let mut pool = Pool::default();
    // Paths first, in file order, so string `i` is file `i`'s path. They are
    // unique, so interning them never merges two files.
    for file in &map.files {
        pool.intern(&file.path)?;
    }
    if pool.order.len() != map.files.len() {
        return Err(bad("import map lists a path twice"));
    }
    let mut spec = Vec::new();
    let mut names = Vec::new();
    let mut targets = Vec::new();
    let mut kinds = Vec::new();
    let mut names_end = Vec::new();
    let mut targets_end = Vec::new();
    let mut refs_end = Vec::with_capacity(map.files.len());
    let mut ref_count = 0_usize;
    for file in &map.files {
        for reference in &file.refs {
            kinds.push(reference.kind.code());
            spec.push(pool.intern(&reference.spec)?);
            for name in &reference.names {
                names.push(pool.intern(name)?);
            }
            targets.extend_from_slice(&reference.targets);
            names_end.push(to_u32(names.len(), "names")?);
            targets_end.push(to_u32(targets.len(), "edges")?);
            ref_count += 1;
        }
        refs_end.push(to_u32(ref_count, "references")?);
    }
    let config_paths: Vec<u32> = map
        .config_blobs
        .iter()
        .map(|(path, _)| pool.intern(path))
        .collect::<Result<_, _>>()?;

    let mut out = Vec::with_capacity(
        64 + pool.order.iter().map(|text| text.len() + 4).sum::<usize>()
            + map.files.len() * 30
            + ref_count * 13
            + (names.len() + targets.len()) * 4,
    );
    out.extend_from_slice(&MAGIC);
    put_u32(&mut out, map.schema);
    for count in [
        map.files.len(),
        ref_count,
        names.len(),
        targets.len(),
        pool.order.len(),
        map.config_blobs.len(),
    ] {
        put_u32(&mut out, to_u32(count, "items")?);
    }
    put_u32(&mut out, to_u32(map.config_fingerprint.len(), "bytes")?);
    out.extend_from_slice(map.config_fingerprint.as_bytes());

    let mut end = 0_usize;
    for text in &pool.order {
        end += text.len();
        put_u32(&mut out, to_u32(end, "string bytes")?);
    }
    for text in &pool.order {
        out.extend_from_slice(text.as_bytes());
    }

    out.extend(map.files.iter().map(|file| file.class.code()));
    out.extend(map.files.iter().map(|file| file.lang.code()));
    for file in &map.files {
        out.extend_from_slice(&file.oid);
    }
    refs_end.iter().for_each(|value| put_u32(&mut out, *value));

    out.extend_from_slice(&kinds);
    for column in [&spec, &names_end, &targets_end, &names, &targets] {
        column.iter().for_each(|value| put_u32(&mut out, *value));
    }

    config_paths
        .iter()
        .for_each(|value| put_u32(&mut out, *value));
    let mut end = 0_usize;
    for (_, blob) in &map.config_blobs {
        end += blob.len();
        put_u32(&mut out, to_u32(end, "config bytes")?);
    }
    for (_, blob) in &map.config_blobs {
        out.extend_from_slice(blob);
    }
    Ok(out)
}
