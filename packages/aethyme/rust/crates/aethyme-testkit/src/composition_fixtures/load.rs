//! Reading one case's `inputs.json`.

use std::path::Path;

use super::{BaseRef, CaseInput, ContributionInput, INPUTS_SCHEMA, RawInputs};

impl CaseInput {
    pub(super) fn load(dir: &Path, kind: &str) -> Self {
        let path = dir.join("inputs.json");
        let raw: RawInputs = serde_json::from_str(&crate::repos::read(&path))
            .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        assert_eq!(raw.schema, INPUTS_SCHEMA, "{}", path.display());
        let contributions = raw
            .contributions
            .into_iter()
            .map(|raw| ContributionInput {
                base: if let Some(name) = raw.base.strip_prefix("tree:") {
                    BaseRef::Tree(name.to_owned())
                } else if let Some(id) = raw.base.strip_prefix("contribution:") {
                    BaseRef::Contribution(id.to_owned())
                } else {
                    panic!("{}: {}: base {:?}", path.display(), raw.id, raw.base)
                },
                id: raw.id,
                requires: raw.requires,
                atomic_group: raw.atomic_group,
                revision_of: raw.revision_of,
                synthesized: raw.synthesized,
                derived_from: raw.derived_from,
            })
            .collect();
        let case = Self {
            case: raw.case,
            contributions,
            scenarios: raw.scenarios,
            trees: raw.trees,
            dir: dir.to_path_buf(),
            kind: kind.to_owned(),
        };
        case.validate();
        case
    }
}
