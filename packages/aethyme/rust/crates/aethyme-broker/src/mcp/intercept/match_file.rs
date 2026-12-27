use super::*;

/// The parsed match file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchFile {
    pub set: MatchSet,
    pub shim_dir: Option<PathBuf>,
}

impl MatchFile {
    pub(super) fn shims_executable(&self, name: &str) -> bool {
        self.set.entries.iter().any(|entry| {
            entry
                .executables
                .iter()
                .any(|executable| executable == name)
        })
    }
}

/// The match file's text. Line-based so the shim parses it without a TOML
/// parser; `end` makes a truncated file detectably corrupt.
pub fn render_match_file(set: &MatchSet, shim_dir: &Path) -> Result<String, String> {
    let dir = shim_dir.to_str().ok_or("the shim directory is not UTF-8")?;
    if dir.contains('\n') || dir.contains('\r') {
        return Err("the shim directory contains a line break".into());
    }
    let mut text = format!("{MATCH_HEADER}\nshim_dir {dir}\n");
    for entry in &set.entries {
        text.push_str(&format!(
            "entry {} {} {}\n",
            entry.name,
            entry.repair.as_str(),
            entry.args.as_str()
        ));
        if let Some(version) = &entry.version {
            text.push_str(&format!("version {version}\n"));
        }
        if entry.replaceable {
            text.push_str("replaceable\n");
        }
        if !entry.base_args.is_empty() {
            let encoded = serde_json::to_string(&entry.base_args).map_err(|e| e.to_string())?;
            text.push_str(&format!("base_args {encoded}\n"));
        }
        for package in &entry.packages {
            text.push_str(&format!("package {package}\n"));
        }
        for executable in &entry.executables {
            text.push_str(&format!("executable {executable}\n"));
        }
    }
    text.push_str("end\n");
    Ok(text)
}

/// Parse a match file; any deviation is `Err` with a stable code.
pub fn parse_match_file(bytes: &[u8]) -> Result<MatchFile, &'static str> {
    let text = std::str::from_utf8(bytes).map_err(|_| "match_file_not_utf8")?;
    let mut lines = text.lines();
    if lines.next() != Some(MATCH_HEADER) {
        return Err("match_file_header");
    }
    let mut set = MatchSet::default();
    let mut shim_dir = None;
    let mut ended = false;
    for line in lines {
        if ended {
            return Err("match_file_trailing");
        }
        let (key, value) = line.split_once(' ').unwrap_or((line, ""));
        let simple = |value: &str| !value.is_empty() && !value.contains(char::is_whitespace);
        match key {
            "shim_dir" if !value.is_empty() => shim_dir = Some(PathBuf::from(value)),
            "entry" => {
                let words: Vec<&str> = value.split(' ').collect();
                let (name, repair, args) = match words.as_slice() {
                    [name, repair] => (*name, *repair, "caller"),
                    [name, repair, args] => (*name, *repair, *args),
                    _ => return Err("match_file_entry"),
                };
                if !simple(name) {
                    return Err("match_file_entry");
                }
                set.entries.push(MatchEntry {
                    name: name.to_string(),
                    packages: Vec::new(),
                    executables: Vec::new(),
                    repair: RepairMode::parse(repair).ok_or("match_file_entry")?,
                    args: ArgsMode::parse(args).ok_or("match_file_entry")?,
                    version: None,
                    base_args: Vec::new(),
                    replaceable: false,
                });
            }
            "version" if simple(value) => {
                set.entries.last_mut().ok_or("match_file_order")?.version = Some(value.to_string());
            }
            "replaceable" if value.is_empty() => {
                set.entries
                    .last_mut()
                    .ok_or("match_file_order")?
                    .replaceable = true;
            }
            "base_args" => {
                set.entries.last_mut().ok_or("match_file_order")?.base_args =
                    serde_json::from_str(value).map_err(|_| "match_file_line")?;
            }
            "package" if simple(value) => set
                .entries
                .last_mut()
                .ok_or("match_file_order")?
                .packages
                .push(value.to_string()),
            "executable" if simple(value) => set
                .entries
                .last_mut()
                .ok_or("match_file_order")?
                .executables
                .push(value.to_string()),
            "end" if value.is_empty() => ended = true,
            _ => return Err("match_file_line"),
        }
    }
    if !ended {
        return Err("match_file_truncated");
    }
    Ok(MatchFile { set, shim_dir })
}

/// `argv[0]`'s basename when it can name a shim: UTF-8 and not `aethyme`.
pub(super) fn shim_name(argv0: &OsStr) -> Option<&str> {
    let name = Path::new(argv0).file_name()?.to_str()?;
    (!name.starts_with("aethyme")).then_some(name)
}
