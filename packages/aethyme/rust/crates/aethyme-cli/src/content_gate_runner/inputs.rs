//! Bounded reads and snapshots of the decision inputs.

use super::*;

pub(super) fn read(path: &Path) -> Result<Vec<u8>, String> {
    if !fs::metadata(path)
        .map_err(|_| "cannot stat input")?
        .is_file()
    {
        return Err("input is not a regular file".into());
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .map_err(|_| "cannot open input")?
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "cannot read input")?;
    if bytes.len() as u64 > LIMIT {
        return Err("input exceeds size limit".into());
    }
    Ok(bytes)
}

pub(super) fn optional(path: &Option<PathBuf>) -> Result<Option<Vec<u8>>, String> {
    path.as_ref().map(|p| read(p)).transpose()
}

pub(super) fn snapshot(manifest_path: &Path, m: &Manifest) -> Result<DecisionInputs, String> {
    let mut additional = BTreeMap::new();
    for (name, path) in &m.additional {
        if name.is_empty() || name.contains('\0') {
            return Err("empty additional input name".into());
        }
        additional.insert(name.clone(), read(path)?);
    }
    let executable = Path::new(&m.validator[0]);
    if !executable.is_absolute() {
        return Err("validator executable must be an absolute path".into());
    }
    if !fs::metadata(executable)
        .map_err(|_| "cannot stat validator executable")?
        .is_file()
    {
        return Err("validator executable is not a regular file".into());
    }
    let file = fs::File::open(executable).map_err(|_| "cannot open validator executable")?;
    let mut hasher = Sha256::new();
    let length = io::copy(&mut file.take(512 * 1024 * 1024 + 1), &mut hasher)
        .map_err(|_| "cannot hash validator executable")?;
    if length > 512 * 1024 * 1024 {
        return Err("validator executable exceeds size limit".into());
    }
    additional.insert(
        "\0aethyme.runner.executable".into(),
        hasher.finalize().to_vec(),
    );
    // The manifest itself binds executable, argument vector, file inventory and deadline.
    additional.insert("\0aethyme.runner.manifest".into(), read(manifest_path)?);
    Ok(DecisionInputs {
        change: read(&m.change)?,
        policy: read(&m.policy)?,
        options: read(&m.options)?,
        collection: optional(&m.collection)?,
        external: optional(&m.external)?,
        additional,
    })
}

pub(super) fn content(m: &Manifest) -> Result<BTreeMap<String, Option<Vec<u8>>>, String> {
    m.content
        .iter()
        .map(|(id, path)| {
            let value = match fs::symlink_metadata(path) {
                Ok(meta) if meta.file_type().is_file() => Some(read(path)?),
                Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                _ => return Err("candidate is not a regular file or could not be observed".into()),
            };
            Ok((id.clone(), value))
        })
        .collect()
}
