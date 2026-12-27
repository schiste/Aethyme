//! The profile a view is built for.

use super::*;

impl ViewProfile {
    /// This binary's structural indexer for `repo_name`.
    pub fn current(repo_name: &str) -> Self {
        Self::with_version(repo_name, env!("CARGO_PKG_VERSION"))
    }

    /// The same profile under another producer version (an upgrade, T90).
    pub fn with_version(repo_name: &str, producer_version: &str) -> Self {
        let registry = default_registry();
        Self {
            producer: PRODUCER.into(),
            producer_version: producer_version.into(),
            repo_name: repo_name.into(),
            parsers: PROFILE_LANGUAGES
                .iter()
                .filter_map(|language| {
                    registry
                        .parser_for(language)
                        .map(|parser| ((*language).to_string(), parser.to_string()))
                })
                .collect(),
        }
    }

    pub fn digest(&self) -> String {
        hex(&Sha256::digest(
            serde_json::to_vec(self).expect("a profile serializes"),
        ))
    }

    /// The pinned AQ0 profile record for this profile.
    pub fn reference(&self) -> ProfileRef {
        let body = serde_json::json!({
            "schema": ANALYSIS_PROFILE_SCHEMA.name,
            "producer": self.producer,
            "producer_version": self.producer_version,
            "schema_version": VIEW_SCHEMA,
            "languages": self.parsers.keys().collect::<Vec<_>>(),
            "edge_kinds": QUERY_EDGES.iter().map(|kind| kind.name()).collect::<Vec<_>>(),
            "configuration_digest": self.digest(),
        });
        let bytes = serde_json::to_vec(&body).expect("a profile record serializes");
        let record = Record::decode(&bytes, &[&ANALYSIS_PROFILE_SCHEMA])
            .expect("the profile record is valid by construction");
        ProfileRef::Pinned(profile_id(&record).expect("an analysis profile record"))
    }
}
