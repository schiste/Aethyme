//! Updating an import map for changed files.

use super::*;

/// Names a reference might be spelling when it points at `path`: the file
/// name, its stem, and for `index.*` / `__init__.py` the directory's name.
fn added_tokens(path: &str) -> Vec<String> {
    let name = file_name(path);
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    let mut tokens = vec![name.to_string(), stem.to_string()];
    if matches!(stem, "index" | "__init__" | "mod")
        && let Some(directory) = dirname(path).rsplit('/').next()
        && !directory.is_empty()
    {
        tokens.push(directory.to_string());
    }
    tokens
}

fn reference_mentions(reference: &RawRef, tokens: &HashSet<&str>) -> bool {
    let last = reference
        .spec
        .rsplit(['/', '.'])
        .find(|segment| !segment.is_empty())
        .unwrap_or("");
    let file = reference.spec.rsplit('/').next().unwrap_or("");
    // A Rust path or PHP class name spells the file it reaches among the
    // segments, not only at the end (`crate::a::b::Item` reaches `b.rs`).
    if reference.spec.contains("::")
        || reference.spec.contains('\\')
        || reference.spec.starts_with("mod ")
    {
        return reference
            .spec
            .split([':', '\\', ' '])
            .any(|segment| !segment.is_empty() && tokens.contains(segment));
    }
    tokens.contains(last)
        || tokens.contains(file)
        || reference
            .names
            .iter()
            .any(|name| tokens.contains(name.as_str()))
}

/// Patch `map` (the map of one tree) into the map of a nearby tree, given the
/// files that differ. Only the changed files are read and parsed.
///
/// The caller guarantees no `tsconfig*.json`, `package.json` or Python root
/// marker changed ([`affects_resolution`]); `config_blobs` are those files'
/// contents, in either tree. References of untouched files keep their targets
/// (re-numbered when files were added or removed) except those that lost a
/// target, and those that spell the name of an added file, which are resolved
/// again. That is exact apart from one case: a reference that, before the
/// change, resolved through a longer route to a file that an added file now
/// shadows without sharing a name with the reference.
pub fn overlay_import_map(
    mut map: ImportMap,
    changes: Vec<TreeChange>,
    config_blobs: &HashMap<String, Vec<u8>>,
    options: &BuildOptions,
    reader: &mut dyn BlobReader,
) -> Result<(ImportMap, OverlayStats), String> {
    let mut stats = OverlayStats::default();
    let clock = LangClock::default();
    let mut upserts: BTreeMap<String, ([u8; 20], u64)> = BTreeMap::new();
    let mut deletes: HashSet<String> = HashSet::new();
    for change in changes {
        match change {
            TreeChange::Upsert { path, oid, size } => {
                deletes.remove(&path);
                upserts.insert(path, (oid, size));
            }
            TreeChange::Delete { path } => {
                upserts.remove(&path);
                deletes.insert(path);
            }
        }
    }
    let dead: HashSet<u32> = deletes
        .iter()
        .filter_map(|path| map.file_index(path))
        .map(|index| index as u32)
        .collect();
    let added: Vec<&String> = upserts
        .keys()
        .filter(|path| map.file_index(path).is_none())
        .collect();
    stats.added = added.len();
    stats.deleted = dead.len();

    // Files that lost a target: (file position, reference position).
    let mut lost: HashSet<(usize, usize)> = HashSet::new();
    if !dead.is_empty() || !added.is_empty() {
        let old_len = map.files.len();
        let mut keyed: Vec<(MapFile, Option<u32>)> = std::mem::take(&mut map.files)
            .into_iter()
            .enumerate()
            .filter(|(position, _)| !dead.contains(&(*position as u32)))
            .map(|(position, file)| (file, Some(position as u32)))
            .collect();
        for path in &added {
            let lang = lang_of(path);
            keyed.push((
                MapFile {
                    path: (*path).clone(),
                    class: classify(path, lang),
                    lang,
                    oid: [0; 20],
                    refs: Vec::new(),
                },
                None,
            ));
        }
        keyed.sort_by(|a, b| a.0.path.cmp(&b.0.path));
        let mut renumber = vec![u32::MAX; old_len];
        for (position, (_, origin)) in keyed.iter().enumerate() {
            if let Some(origin) = origin {
                renumber[*origin as usize] = position as u32;
            }
        }
        map.files = keyed.into_iter().map(|(file, _)| file).collect();
        for (position, file) in map.files.iter_mut().enumerate() {
            for (slot, reference) in file.refs.iter_mut().enumerate() {
                let before = reference.targets.len();
                // In place: the references of a 15,000-file map are not
                // reallocated to move a few indexes.
                reference.targets.retain_mut(|target| {
                    let renumbered = renumber[*target as usize];
                    *target = renumbered;
                    renumbered != u32::MAX
                });
                if reference.targets.len() != before {
                    lost.insert((position, slot));
                }
            }
        }
    }

    // Read and extract the changed files.
    let mut touched: Vec<usize> = Vec::new();
    let mut to_read: Vec<(usize, [u8; 20], u64)> = Vec::new();
    for (path, (oid, size)) in &upserts {
        let Some(position) = map.file_index(path) else {
            continue;
        };
        let lang = lang_of(path);
        let file = &mut map.files[position];
        file.lang = lang;
        file.class = classify(path, lang);
        file.refs = Vec::new();
        file.oid = if lang == Lang::Unparsed {
            [0; 20]
        } else {
            *oid
        };
        touched.push(position);
        // A blob over the parse limit is never read, so it is never allocated.
        if lang != Lang::Unparsed && *size <= MAX_PARSE_BYTES {
            to_read.push((position, *oid, *size));
        }
    }
    // Always extract on a thread with the large stack: the calling thread (a
    // push worker) has the default one, which deeply nested input can overflow.
    // A push changes a handful of files: one thread with the large stack parses
    // them. The pool (a thread per core) is built only for a big overlay.
    let mut pool: Option<rayon::ThreadPool> = None;
    let mut cursor = 0;
    while cursor < to_read.len() {
        let mut end = cursor;
        let mut bytes = 0;
        while end < to_read.len() && end - cursor < 128 && bytes < CHUNK_BYTES {
            bytes += to_read[end].2;
            end += 1;
        }
        let chunk = &to_read[cursor..end];
        cursor = end;
        let oids: Vec<[u8; 20]> = chunk.iter().map(|(_, oid, _)| *oid).collect();
        let started = Instant::now();
        let blobs = reader.read_blobs(&oids)?;
        stats.read += started.elapsed();
        if blobs.len() != chunk.len() {
            return Err("the blob reader returned the wrong number of blobs".into());
        }
        let started = Instant::now();
        let work: Vec<(usize, &Vec<u8>)> = chunk
            .iter()
            .map(|(position, _, _)| *position)
            .zip(blobs.iter())
            .collect();
        let extract = |(position, blob): &(usize, &Vec<u8>)| -> Vec<RawRef> {
            if blob.len() as u64 > MAX_PARSE_BYTES {
                return Vec::new();
            }
            let file = &map.files[*position];
            clock.time(file.lang, || extract_refs(&file.path, file.lang, blob))
        };
        let extracted: Vec<Vec<RawRef>> = if work.len() <= INLINE_EXTRACT_FILES {
            std::thread::scope(|scope| {
                std::thread::Builder::new()
                    .stack_size(EXTRACT_STACK_BYTES)
                    .spawn_scoped(scope, || {
                        work.iter().map(extract).collect::<Vec<Vec<RawRef>>>()
                    })
                    .map_err(|error| format!("cannot start the extraction thread: {error}"))?
                    .join()
                    .map_err(|_| "the extraction thread panicked".to_string())
            })?
        } else {
            if pool.is_none() {
                pool = Some(
                    rayon::ThreadPoolBuilder::new()
                        .num_threads(options.threads.max(1))
                        .stack_size(EXTRACT_STACK_BYTES)
                        .build()
                        .map_err(|error| format!("cannot build the extraction pool: {error}"))?,
                );
            }
            match &pool {
                Some(pool) => pool.install(|| work.par_iter().map(extract).collect()),
                None => Vec::new(),
            }
        };
        stats.extract += started.elapsed();
        for ((position, _), refs) in work.iter().zip(extracted) {
            map.files[*position].refs = refs;
            stats.files_reparsed += 1;
        }
    }

    // Resolve what needs it.
    let started = Instant::now();
    let touched_set: HashSet<usize> = touched.iter().copied().collect();
    let tokens_owned: Vec<String> = added.iter().flat_map(|path| added_tokens(path)).collect();
    let tokens: HashSet<&str> = tokens_owned.iter().map(String::as_str).collect();
    let mut pending: Vec<(usize, usize)> = Vec::new();
    for (position, file) in map.files.iter().enumerate() {
        if touched_set.contains(&position) {
            pending.extend((0..file.refs.len()).map(|slot| (position, slot)));
            continue;
        }
        for (slot, reference) in file.refs.iter().enumerate() {
            if lost.contains(&(position, slot))
                || (!tokens.is_empty() && reference_mentions(reference, &tokens))
            {
                pending.push((position, slot));
            }
        }
    }
    stats.refs_resolved = pending.len();
    if !pending.is_empty() {
        let index: HashMap<Cow<'_, str>, u32> = map
            .files
            .iter()
            .enumerate()
            .map(|(position, file)| (Cow::Borrowed(file.path.as_str()), position as u32))
            .collect();
        let ts_directories: HashSet<&str> = map
            .files
            .iter()
            .filter(|file| matches!(file.lang, Lang::TypeScript | Lang::JavaScript))
            .map(|file| dirname(&file.path))
            .collect();
        let resolver = Resolver::new(
            index,
            config_blobs,
            options,
            &ts_directories,
            (&map.files, &clock),
        );
        let resolved: Vec<(Vec<u32>, bool)> = pending
            .iter()
            .map(|(position, slot)| {
                let file = &map.files[*position];
                resolver.resolve_flagged(&file.path, file.lang, &file.refs[*slot])
            })
            .collect();
        drop(resolver);
        for ((position, slot), (targets, flag)) in pending.into_iter().zip(resolved) {
            let reference = &mut map.files[position].refs[slot];
            reference.targets = targets;
            set_unresolved_local(reference, flag);
        }
    }
    stats.resolve = started.elapsed();
    (stats.rust, stats.php) = clock.totals();
    Ok((map, stats))
}
