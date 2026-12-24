use super::*;

pub(super) struct Entry {
    pub(super) path: PathBuf,
    pub(super) digest: [u8; 32],
    pub(super) bytes: usize,
    pub(super) last_used: Instant,
    pub(super) slot: Slot,
}

#[derive(Default)]
pub(super) struct ParseCache(pub(super) VecDeque<Entry>);

impl ParseCache {
    pub(super) fn slot(
        &mut self,
        file: &Path,
        digest: [u8; 32],
        bytes: usize,
        now: Instant,
    ) -> Slot {
        self.0
            .retain(|entry| now.saturating_duration_since(entry.last_used) < PARSE_IDLE);
        if let Some(i) = self.0.iter().position(|entry| entry.path == file)
            && let Some(mut entry) = self.0.remove(i)
            && entry.digest == digest
            && !matches!(entry.slot.get(), Some(None))
        {
            entry.last_used = now;
            let slot = Arc::clone(&entry.slot);
            self.0.push_back(entry);
            return slot;
        }
        let slot = Slot::default();
        if bytes <= MAX_CACHED_BYTES {
            let mut size = self.0.iter().map(|entry| entry.bytes).sum::<usize>() + bytes;
            while self.0.len() >= MAX_PARSES || size > MAX_CACHED_BYTES {
                let Some(entry) = self.0.pop_front() else {
                    break;
                };
                size -= entry.bytes;
            }
            self.0.push_back(Entry {
                path: file.to_owned(),
                digest,
                bytes,
                last_used: now,
                slot: Arc::clone(&slot),
            });
        }
        slot
    }
}

/// Read the same bounded text we hash and parse. A timestamp can survive
/// an edit or a checkout switch. Parsing runs outside the cache lock.
pub(super) fn load(file: &Path) -> Option<Parsed> {
    static CACHE: OnceLock<Mutex<ParseCache>> = OnceLock::new();
    let metadata = std::fs::metadata(file).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_CONFIG_BYTES {
        return None;
    }
    let mut text = String::new();
    std::fs::File::open(file)
        .ok()?
        .take(MAX_CONFIG_BYTES + 1)
        .read_to_string(&mut text)
        .ok()?;
    if text.len() as u64 > MAX_CONFIG_BYTES {
        return None;
    }
    let digest = Sha256::digest(text.as_bytes()).into();
    let slot = CACHE
        .get_or_init(Mutex::default)
        .lock()
        .map(|mut cache| cache.slot(file, digest, text.len(), Instant::now()))
        .unwrap_or_default();
    slot.get_or_init(|| {
        let entries = match file.extension().and_then(|ext| ext.to_str()) {
            Some("toml") => parse_codex(&text)?,
            _ => parse_json(&text)?,
        };
        Some(Arc::new(entries))
    })
    .clone()
}
