//! Names of holds and their temporaries.

use super::*;

pub(super) fn holds_dir(view_dir: &Path) -> PathBuf {
    view_dir.join("holds")
}

pub(super) fn hold_filename(holder: &str) -> String {
    format!("{}.json", &hex(&Sha256::digest(holder.as_bytes()))[..32])
}

pub(super) fn is_hold_temporary(filename: &str) -> bool {
    let Some(identifier) = filename
        .strip_prefix(".hold-")
        .and_then(|name| name.strip_suffix(".tmp"))
    else {
        return false;
    };
    let Some((pid, sequence)) = identifier.split_once('-') else {
        return false;
    };
    pid.parse::<u32>().is_ok() && sequence.parse::<u64>().is_ok()
}
