//! Removing and reading markers.

use super::*;

/// Remove a marker after its supervised process and lease have shut down.
pub fn remove_console_marker(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// Read and verify all content-addressed markers without creating host state.
/// Invalid or foreign files are ignored; a status answer never treats an
/// unverified document as a running console.
pub fn read_console_markers() -> io::Result<Vec<ConsoleMarkerRecord>> {
    let directory = marker_directory(false)?;
    if !directory.exists() {
        return Ok(Vec::new());
    }
    let mut records = Vec::new();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        if !file_type.is_file() || file_type.is_symlink() {
            continue;
        }
        let path = entry.path();
        let Ok(marker) = serde_json::from_slice::<ConsoleRuntimeMarker>(&fs::read(&path)?) else {
            continue;
        };
        if marker.is_content_addressed()
            && path.file_name().and_then(|name| name.to_str()) == Some(marker.file_name().as_str())
        {
            records.push(ConsoleMarkerRecord { path, marker });
        }
    }
    records.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(records)
}

pub fn console_marker_for_lease<'a>(
    markers: &'a [ConsoleMarkerRecord],
    lease: &HostResourceLease,
) -> Option<&'a ConsoleMarkerRecord> {
    let port = console_port(lease)?.parse::<u16>().ok()?;
    markers.iter().find(|record| {
        record.marker.lease_id == lease.lease_id
            && record.marker.request_id == lease.request_id
            && record.marker.port == port
    })
}
