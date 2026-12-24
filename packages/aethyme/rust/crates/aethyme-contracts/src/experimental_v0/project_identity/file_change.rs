//! The wire form and order of one file change.

use super::*;

impl IdentityRelation {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SamePath => "same_path",
            Self::ExplicitRename => "explicit_rename",
            Self::ExplicitCopy => "explicit_copy",
            Self::ExplicitSplit => "explicit_split",
            Self::New => "new",
            Self::Removed => "removed",
            Self::UncertainRename => "uncertain_rename",
        }
    }
}

impl FileChange {
    pub fn to_value(&self) -> Value {
        let state_value = |state: &FileState| {
            Value::Object(
                Object::new(vec![
                    ("path_hex".into(), text(&HEXLOWER.encode(&state.path))),
                    ("mode".into(), text(state.kind.git_mode())),
                    (
                        "content_sha256".into(),
                        text(&HEXLOWER.encode(&state.content_sha256)),
                    ),
                    ("file_id".into(), text(state.file_id.as_str())),
                ])
                .expect("distinct file state fields"),
            )
        };
        let derived = self
            .derived_from
            .iter()
            .map(|id| text(id.as_str()))
            .collect();
        let possible = self
            .possible_sources
            .iter()
            .map(|id| text(id.as_str()))
            .collect();
        let mut fields = vec![
            ("relation".into(), text(self.relation.as_str())),
            ("derived_from".into(), Value::Array(derived)),
            ("possible_sources".into(), Value::Array(possible)),
        ];
        if let Some(before) = &self.before {
            fields.push(("before".into(), state_value(before)));
        }
        if let Some(after) = &self.after {
            fields.push(("after".into(), state_value(after)));
        }
        Value::Object(Object::new(fields).expect("distinct file change fields"))
    }
}

pub(super) fn change_sort_path(change: &FileChange) -> &[u8] {
    change
        .after
        .as_ref()
        .or(change.before.as_ref())
        .map(|state| state.path.as_slice())
        .unwrap_or_default()
}
