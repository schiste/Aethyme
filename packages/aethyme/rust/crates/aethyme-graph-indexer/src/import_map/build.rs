//! Building the import map of a tree.

use super::*;

/// Build the map of `tree`, re-reading only blobs that `previous` does not
/// already describe.
///
/// `previous` is reused only when it was written under this schema and its
/// config fingerprint (every `tsconfig*.json`/`package.json` blob, and the
/// presence of Python root markers) still matches; otherwise every file is
/// read again and [`BuildStats::full_reason`] says why.
pub fn build_import_map(
    mut tree: Vec<TreeEntry>,
    previous: Option<&ImportMap>,
    options: &BuildOptions,
    reader: &mut dyn BlobReader,
) -> Result<(ImportMap, BuildStats), String> {
    tree.sort_by(|a, b| a.path.cmp(&b.path));
    tree.dedup_by(|a, b| a.path == b.path);
    let mut stats = BuildStats {
        files: tree.len(),
        ..BuildStats::default()
    };
    let fingerprint = config_fingerprint(&tree);
    let clock = LangClock::default();

    let reusable = match previous {
        None => None,
        Some(_) if options.force_full => {
            stats.full_reason = Some("forced");
            None
        }
        Some(map) if map.schema != MAIN_GRAPH_SCHEMA_VERSION => {
            stats.full_reason = Some("schema changed");
            None
        }
        Some(map) if map.config_fingerprint != fingerprint => {
            stats.full_reason = Some("resolution inputs changed");
            None
        }
        Some(map) => Some(map),
    };
    stats.incremental = reusable.is_some();
    let previous_files: HashMap<&str, &MapFile> = reusable
        .map(|map| {
            map.files
                .iter()
                .map(|file| (file.path.as_str(), file))
                .collect()
        })
        .unwrap_or_default();

    // Configs are small and always re-read: they drive every resolution.
    let read_started = Instant::now();
    let mut config_entries: Vec<&TreeEntry> = tree
        .iter()
        .filter(|entry| is_config_path(&entry.path) && entry.size <= MAX_CONFIG_BYTES)
        .take(MAX_CONFIG_FILES)
        .collect();
    config_entries.sort_by(|a, b| a.path.cmp(&b.path));
    let mut configs: HashMap<String, Vec<u8>> = HashMap::new();
    if !config_entries.is_empty() {
        let oids: Vec<[u8; 20]> = config_entries.iter().map(|entry| entry.oid).collect();
        let blobs = reader.read_blobs(&oids)?;
        for (entry, blob) in config_entries.iter().zip(blobs) {
            configs.insert(entry.path.clone(), blob);
        }
    }
    stats.read += read_started.elapsed();

    // Decide per file: reuse or read.
    let mut files: Vec<MapFile> = Vec::with_capacity(tree.len());
    let mut to_read: Vec<usize> = Vec::new();
    for (position, entry) in tree.iter().enumerate() {
        let lang = lang_of(&entry.path);
        let class = classify(&entry.path, lang);
        let mut file = MapFile {
            path: entry.path.clone(),
            class,
            lang,
            oid: [0; 20],
            refs: Vec::new(),
        };
        if lang != Lang::Unparsed {
            file.oid = entry.oid;
            stats.parsed_files += 1;
            match previous_files.get(entry.path.as_str()) {
                Some(old) if old.oid == entry.oid && old.lang == lang => {
                    file.refs = old
                        .refs
                        .iter()
                        .map(|reference| RawRef {
                            targets: Vec::new(),
                            ..reference.clone()
                        })
                        .collect();
                    stats.files_reused += 1;
                }
                _ if entry.size > MAX_PARSE_BYTES => {}
                _ => to_read.push(position),
            }
        }
        files.push(file);
    }

    // Read and extract in bounded chunks.
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(options.threads.max(1))
        .stack_size(EXTRACT_STACK_BYTES)
        .build()
        .map_err(|error| format!("cannot build the extraction pool: {error}"))?;
    let mut cursor = 0;
    while cursor < to_read.len() {
        let mut end = cursor;
        let mut bytes = 0;
        while end < to_read.len() && end - cursor < CHUNK_FILES && bytes < CHUNK_BYTES {
            bytes += tree[to_read[end]].size;
            end += 1;
        }
        let chunk = &to_read[cursor..end];
        let oids: Vec<[u8; 20]> = chunk.iter().map(|position| tree[*position].oid).collect();
        let started = Instant::now();
        let blobs = reader.read_blobs(&oids)?;
        stats.read += started.elapsed();
        if blobs.len() != chunk.len() {
            return Err("the blob reader returned the wrong number of blobs".into());
        }
        let started = Instant::now();
        let extracted: Vec<Vec<RawRef>> = pool.install(|| {
            chunk
                .par_iter()
                .zip(blobs.par_iter())
                .map(|(position, blob)| {
                    let lang = files[*position].lang;
                    clock.time(lang, || extract_refs(&tree[*position].path, lang, blob))
                })
                .collect()
        });
        stats.extract += started.elapsed();
        for (position, refs) in chunk.iter().zip(extracted) {
            files[*position].refs = refs;
            stats.files_reparsed += 1;
        }
        cursor = end;
    }

    // Resolve every reference against the final file set.
    let resolve_started = Instant::now();
    let index: HashMap<Cow<'_, str>, u32> = files
        .iter()
        .enumerate()
        .map(|(position, file)| (Cow::Owned(file.path.clone()), position as u32))
        .collect();
    let ts_directories: HashSet<&str> = files
        .iter()
        .filter(|file| matches!(file.lang, Lang::TypeScript | Lang::JavaScript))
        .map(|file| dirname(&file.path))
        .collect();
    let resolver = Resolver::new(index, &configs, options, &ts_directories, (&files, &clock));
    pool.install(|| {
        files.par_iter_mut().for_each(|file| {
            let (path, lang) = (file.path.clone(), file.lang);
            for reference in &mut file.refs {
                let (targets, flag) = resolver.resolve_flagged(&path, lang, reference);
                reference.targets = targets;
                set_unresolved_local(reference, flag);
            }
        });
    });
    stats.resolve = resolve_started.elapsed();

    for file in &files {
        if file.lang == Lang::Unparsed {
            continue;
        }
        let entry = stats
            .coverage
            .entry(file.lang.as_str().to_string())
            .or_default();
        entry.files += 1;
        for reference in &file.refs {
            if !reference.targets.is_empty() {
                entry.resolved_refs += 1;
                stats.edges += reference.targets.len();
                if reference.kind == EdgeKind::DataRef {
                    stats.data_edges += reference.targets.len();
                }
            } else if is_local_reference(file.lang, reference) {
                entry.unresolved_local_refs += 1;
                stats.unresolved_local += 1;
            }
        }
    }

    (stats.rust, stats.php) = clock.totals();

    // The blobs every reference was resolved with ride along in the map, so
    // an overlay need not read them from Git again.
    let mut config_blobs: Vec<(String, Vec<u8>)> = configs.into_iter().collect();
    config_blobs.sort_by(|a, b| a.0.cmp(&b.0));
    Ok((
        ImportMap {
            schema: MAIN_GRAPH_SCHEMA_VERSION,
            config_fingerprint: fingerprint,
            files,
            config_blobs,
        },
        stats,
    ))
}

/// Whether `reference` names a file of this repository, so that resolving to
/// nothing means a file is missing rather than a package is external.
fn is_local_reference(lang: Lang, reference: &RawRef) -> bool {
    if reference.kind == EdgeKind::DataRef {
        return false;
    }
    match lang {
        Lang::Rust => reference.spec.starts_with("mod "),
        Lang::Php => reference
            .names
            .iter()
            .any(|name| name == php_extract::INCLUDE),
        _ => reference.spec.starts_with('.') || reference.spec.starts_with("@/"),
    }
}
