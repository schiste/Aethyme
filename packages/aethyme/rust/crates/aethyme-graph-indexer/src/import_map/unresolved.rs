//! Recording references and incompleteness while extracting.

use super::*;

// --- extraction -----------------------------------------------------------

/// Longest specifier kept. Real module paths are far shorter; a longer one is
/// noise or an attempt to make resolution expensive.
pub(in crate::import_map) const MAX_SPEC_BYTES: usize = 1024;

/// In `RawRef::names` of a Rust or PHP reference that should have named a file
/// of this repository (or a dependency it declares) and found nothing: a
/// missing module or include, a `#[path]` outside the package, a path whose
/// first segment nothing declares, a class under a PSR-4 prefix with no file.
/// A boundary check cannot call a file with such a reference clean.
pub const UNRESOLVED_LOCAL: &str = "unresolved-local";

pub(in crate::import_map) fn set_unresolved_local(reference: &mut RawRef, flag: bool) {
    reference.names.retain(|name| name != UNRESOLVED_LOCAL);
    if flag {
        reference.names.push(UNRESOLVED_LOCAL.to_string());
    }
}

/// Mark the extraction running on this thread as incomplete: it read fewer
/// references than the file makes. See [`extract_refs_checked`].
pub(crate) fn note_incomplete() {
    DROPPED_LONG_SPEC.with(|dropped| dropped.set(true));
}

pub(in crate::import_map) fn push_ref(
    refs: &mut Vec<RawRef>,
    kind: EdgeKind,
    spec: &str,
    names: Vec<String>,
) {
    if spec.len() > MAX_SPEC_BYTES {
        DROPPED_LONG_SPEC.with(|dropped| dropped.set(true));
    }
    if spec.is_empty()
        || spec.len() > MAX_SPEC_BYTES
        || refs
            .iter()
            .any(|r| r.kind == kind && r.spec == spec && r.names == names)
    {
        return;
    }
    refs.push(RawRef {
        kind,
        spec: spec.to_string(),
        names,
        targets: Vec::new(),
    });
}
