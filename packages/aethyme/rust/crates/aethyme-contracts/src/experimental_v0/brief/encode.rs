//! Writing the brief record and walking its prose.

use super::*;

impl Brief {
    /// Tokens of agent-authored text, `scope_ref`s included.
    pub fn token_count(&self) -> usize {
        self.prose().map(count_tokens).sum()
    }

    /// The canonical brief record and its ID. `schema`, `token_profile` and
    /// `requires` come from the tool; empty lists are omitted, so a brief has
    /// one encoding.
    ///
    /// # Panics
    ///
    /// If the brief is invalid: validate it (or build it with a `from_*`
    /// constructor) first.
    pub fn to_record(&self) -> (Vec<u8>, RecordId) {
        let errors = self.validate();
        assert!(
            errors.is_empty(),
            "to_record on an invalid brief: {errors:?}"
        );
        let text = |s: &str| Value::String(s.to_string());
        let mut members = vec![
            ("schema".to_string(), text(BRIEF_SCHEMA_NAME)),
            ("token_profile".to_string(), text(TOKEN_PROFILE)),
            ("intent".to_string(), text(&self.intent)),
        ];
        if !self.decisions.is_empty() {
            let decisions = self
                .decisions
                .iter()
                .map(|d| {
                    let members = vec![
                        ("scope_ref".to_string(), text(&d.scope_ref)),
                        ("choice".to_string(), text(&d.choice)),
                        ("reason".to_string(), text(&d.reason)),
                    ];
                    Value::Object(Object::new(members).expect("distinct keys"))
                })
                .collect();
            members.push(("decisions".to_string(), Value::Array(decisions)));
        }
        for (name, list) in self.lists() {
            if !list.is_empty() {
                members.push((
                    name.to_string(),
                    Value::Array(list.iter().map(|s| text(s)).collect()),
                ));
            }
        }
        let requires =
            BRIEF_SCHEMA.required_capabilities(members.iter().map(|(name, _)| name.as_str()));
        if !requires.is_empty() {
            members.push((
                "requires".to_string(),
                Value::Array(requires.into_iter().map(text).collect()),
            ));
        }
        let bytes =
            Value::Object(Object::new(members).expect("distinct keys")).to_canonical_bytes();
        let (_, id) = Self::from_record(&bytes).expect("a valid brief encodes to a valid record");
        (bytes, id)
    }

    pub(super) fn lists(&self) -> [(&'static str, &Vec<String>); 3] {
        [
            (LIST_FIELDS[0], &self.preserves),
            (LIST_FIELDS[1], &self.assumptions),
            (LIST_FIELDS[2], &self.deferred),
        ]
    }

    pub(super) fn prose(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.intent.as_str())
            .chain(
                self.decisions
                    .iter()
                    .flat_map(|d| [d.scope_ref.as_str(), d.choice.as_str(), d.reason.as_str()]),
            )
            .chain(
                self.lists()
                    .into_iter()
                    .flat_map(|(_, list)| list.iter().map(String::as_str)),
            )
    }
}
