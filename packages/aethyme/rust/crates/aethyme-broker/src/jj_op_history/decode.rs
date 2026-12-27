//! Decoding operations and views.

use super::*;

impl Operation {
    /// The view and the metadata's start time, end time, description, host
    /// and user (fields 1 to 5, each as encoded), ignoring the rest (tags,
    /// workspace name) whose encoding may vary. `None` when malformed.
    pub(super) fn twin_key(&self) -> Option<TwinKey> {
        let view = self.view.clone()?;
        let mut parts: Vec<Vec<u8>> = vec![Vec::new(); 5];
        for (field, range) in length_delimited(&self.metadata)? {
            if (1..=5).contains(&field) {
                parts[field as usize - 1] = self.metadata[range].to_vec();
            }
        }
        Some((view, parts))
    }
}

/// An operation file's view id, parent ids (hex) and metadata bytes.
pub(crate) fn decode_operation(bytes: &[u8]) -> Option<Operation> {
    let mut operation = Operation {
        view: None,
        parents: Vec::new(),
        metadata: Vec::new(),
    };
    for (field, range) in length_delimited(bytes)? {
        match field {
            1 => operation.view = Some(hex(&bytes[range])),
            2 => operation.parents.push(hex(&bytes[range])),
            3 => operation.metadata = bytes[range].to_vec(),
            _ => {}
        }
    }
    Some(operation)
}

/// A working copy's recorded operation: field 2 of its `checkout` file, with
/// the byte range it occupies.
pub(super) fn checkout_operation(bytes: &[u8]) -> Option<(String, std::ops::Range<usize>)> {
    let mut found = None;
    for (field, range) in length_delimited(bytes)? {
        if field == 2 {
            if found.is_some() {
                return None;
            }
            found = Some((hex(&bytes[range.clone()]), range));
        }
    }
    found.filter(|(id, _)| is_id(id))
}

/// The workspace names of a view: the keys of its working-copy map
/// (field 8, entries {1: name, 2: commit id}).
pub(super) fn view_workspace_names(bytes: &[u8]) -> Option<BTreeSet<String>> {
    let mut names = BTreeSet::new();
    for (field, range) in length_delimited(bytes)? {
        if field != 8 {
            continue;
        }
        let entry = &bytes[range];
        for (key, range) in length_delimited(entry)? {
            if key == 1 {
                names.insert(std::str::from_utf8(&entry[range]).ok()?.to_string());
            }
        }
    }
    Some(names)
}
