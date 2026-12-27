//! Run numbers and their report in details.

use super::LogRun;
use std::fs::{self};
use std::path::Path;

impl LogRun {
    /// The run about to be appended to `path`.
    pub fn next(path: &Path) -> Self {
        Self {
            path: path.to_path_buf(),
            offset: fs::metadata(path).map(|m| m.len()).unwrap_or(0),
        }
    }
}

/// `detail` with a `log` entry naming the run that holds the failure's
/// output, when there is one (#1522).
pub fn with_log(mut detail: serde_json::Value, run: Option<&LogRun>) -> serde_json::Value {
    if let (Some(run), Some(object)) = (run, detail.as_object_mut())
        && let Ok(value) = serde_json::to_value(run)
    {
        object.insert("log".into(), value);
    }
    detail
}
