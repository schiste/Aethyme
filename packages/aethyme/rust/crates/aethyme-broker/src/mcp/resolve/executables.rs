use super::*;

/// The first `PATH` entry holding an executable file called `name`.
pub fn search_path(name: &str, path_env: Option<&OsStr>) -> Option<PathBuf> {
    let path_env = path_env?;
    std::env::split_paths(path_env)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(name))
        .find(|candidate| is_executable_file(candidate))
}

pub fn is_executable_file(path: &Path) -> bool {
    path.metadata()
        .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}

/// The `#!` line of `path` without `#!`, when it has one.
pub fn read_shebang(path: &Path) -> Option<String> {
    let mut buffer = [0u8; 256];
    let mut file = std::fs::File::open(path).ok()?;
    let read = file.read(&mut buffer).ok()?;
    let head = buffer.get(..read)?;
    let line = head.strip_prefix(b"#!")?;
    let end = line
        .iter()
        .position(|byte| *byte == b'\n')
        .unwrap_or(line.len());
    let text = String::from_utf8_lossy(&line[..end]);
    let text = text.trim().trim_end_matches('\r').trim().to_string();
    (!text.is_empty()).then_some(text)
}

/// Whether a `#!` interpreter is a POSIX shell.
pub fn is_shell(interpreter: &str) -> bool {
    matches!(
        Path::new(interpreter).file_name().and_then(OsStr::to_str),
        Some("sh" | "bash" | "dash")
    )
}
