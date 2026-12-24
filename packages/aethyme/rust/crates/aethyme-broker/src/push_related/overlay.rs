//! Reading the graph overlaid to the head.

use super::*;

impl OverlayReaders {
    pub(super) fn spawn(root: &Path) -> Result<Self, String> {
        Ok(Self {
            reader: CatFile::spawn(root)?,
            probe: SizeProbe::spawn(root)?,
        })
    }
}

/// `map` (the default branch's import map) patched to the tree of the commit
/// `raw` leads to: every file in `raw` is re-read from Git objects. Returns
/// the patched map and how many files were re-parsed. The caller has already
/// refused an overlay past [`OVERLAY_CAP`] or one a resolution config changes,
/// which is what makes the configs the map carries the patched tree's too.
pub(crate) fn overlay_to_head(
    main_root: &Path,
    map: ImportMap,
    raw: &[RawChange],
) -> Result<(ImportMap, usize), String> {
    overlay_to_head_with(main_root, map, raw, None)
}

pub(super) fn overlay_to_head_with(
    main_root: &Path,
    map: ImportMap,
    raw: &[RawChange],
    readers: Option<OverlayReaders>,
) -> Result<(ImportMap, usize), String> {
    let mut configs: HashMap<String, Vec<u8>> = map.config_blobs.iter().cloned().collect();
    let OverlayReaders { mut reader, probe } = match readers {
        Some(readers) => readers,
        None => OverlayReaders::spawn(main_root)?,
    };
    let sizes_span = phase_telemetry::span("push_related_overlay_sizes");
    let upsert_oids: Vec<[u8; 20]> = raw
        .iter()
        .filter(|entry| entry.status != 'D')
        .map(|entry| entry.oid)
        .collect();
    let sizes: HashMap<[u8; 20], u64> = upsert_oids
        .iter()
        .copied()
        .zip(probe.sizes(&upsert_oids)?)
        .collect();
    let changes = raw
        .iter()
        .filter_map(|entry| entry.tree_change(&sizes))
        .collect();
    drop(sizes_span);
    // A manifest the change edits may only differ in what the files it touches
    // are classified by (a new dependency): read the head's.
    for entry in raw
        .iter()
        .filter(|entry| entry.status != 'D' && is_signed_manifest(&entry.path))
    {
        if let Some(blob) = reader.read_blobs(&[entry.oid])?.pop() {
            configs.insert(entry.path.clone(), blob);
        }
    }
    let _patch_span = phase_telemetry::span("push_related_overlay_patch");
    let (patched, stats) = overlay_import_map(
        map,
        changes,
        &configs,
        &BuildOptions::default(),
        &mut reader,
    )?;
    phase_telemetry::add("push_related_overlay_blob_read", stats.read);
    phase_telemetry::add("push_related_overlay_extract", stats.extract);
    phase_telemetry::add("push_related_overlay_re_resolve", stats.resolve);
    phase_telemetry::add("import_map_rust", stats.rust);
    phase_telemetry::add("import_map_php", stats.php);
    Ok((patched, stats.files_reparsed))
}
