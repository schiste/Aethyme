//! Reading and measuring file contents.

use super::*;

/// Measure one file's text. A file the parser cannot measure at all counts as
/// a partial zero, which warns and never blocks.
pub(super) fn measure_source(path: &str, source: &[u8], rust_measured: bool) -> FileMeasure {
    if source.len() > MAX_MEASURED_BYTES {
        // A base too large to measure cannot prove growth: partial.
        return FileMeasure {
            functions: 0,
            lines: 0,
            partial: true,
        };
    }
    // By extension alone: the base of a file renamed out of a test name is
    // measured by the same parser as its head.
    if rust_measured && path.ends_with(".rs") {
        return rust::measure(source);
    }
    let text = String::from_utf8_lossy(source);
    match aethyme_quality::code_shape_scan::measure_tolerant(Path::new(path), &text) {
        Ok(measured) => FileMeasure {
            functions: measured.metrics.callables as u64,
            lines: measured.metrics.source_lines as u64,
            partial: measured.partial,
        },
        Err(_) => FileMeasure {
            functions: 0,
            lines: 0,
            partial: true,
        },
    }
}

pub(super) fn git_text(root: &Path, args: &[&str]) -> Result<String, String> {
    let output = crate::git::git_command()
        .current_dir(root)
        .args(args)
        .output()
        .map_err(|error| format!("could not run git: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "git {} exited with {}: {}",
            args.iter()
                .find(|arg| !arg.starts_with('-') && !arg.contains('='))
                .unwrap_or(&""),
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Read `<rev>:<path>` objects with one `git cat-file --batch`; `None` for an
/// object that does not exist or is not a blob.
pub(super) fn read_blobs(root: &Path, specs: &[String]) -> Result<Vec<Option<Vec<u8>>>, String> {
    if specs.is_empty() {
        return Ok(Vec::new());
    }
    let mut child = crate::git::git_command()
        .current_dir(root)
        .args(["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("could not run git cat-file: {error}"))?;
    let input: String = specs.iter().map(|spec| format!("{spec}\n")).collect();
    let mut stdin = child.stdin.take().expect("piped stdin");
    let writer = std::thread::spawn(move || stdin.write_all(input.as_bytes()));
    let output = child
        .wait_with_output()
        .map_err(|error| format!("git cat-file: {error}"))?;
    let written = writer.join().map_err(|_| "git cat-file writer panicked")?;
    written.map_err(|error| format!("git cat-file: {error}"))?;
    if !output.status.success() {
        return Err(format!("git cat-file exited with {}", output.status));
    }
    parse_batch(&output.stdout, specs.len())
}

pub(super) fn parse_batch(
    mut stdout: &[u8],
    expected: usize,
) -> Result<Vec<Option<Vec<u8>>>, String> {
    let mut blobs = Vec::with_capacity(expected);
    while blobs.len() < expected {
        let newline = stdout
            .iter()
            .position(|byte| *byte == b'\n')
            .ok_or("truncated git cat-file output")?;
        let header = String::from_utf8_lossy(&stdout[..newline]).into_owned();
        stdout = &stdout[newline + 1..];
        let fields: Vec<&str> = header.split(' ').collect();
        let size = match fields.as_slice() {
            [_, kind, size] if matches!(*kind, "blob" | "tree" | "commit" | "tag") => size
                .parse::<usize>()
                .map_err(|_| format!("unreadable git cat-file header {header:?}"))?,
            // `<object> missing` or `<object> ambiguous`.
            _ => {
                blobs.push(None);
                continue;
            }
        };
        if stdout.len() < size + 1 {
            return Err("truncated git cat-file output".into());
        }
        blobs.push((fields[1] == "blob").then(|| stdout[..size].to_vec()));
        stdout = &stdout[size + 1..];
    }
    Ok(blobs)
}
