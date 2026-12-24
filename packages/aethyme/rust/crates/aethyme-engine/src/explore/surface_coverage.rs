//! Graph-store freshness and Surface/Flow coverage observability: which
//! ingress, proxy, middleware, credential and live-test surfaces the
//! source tree suggests versus what the committed graph indexes.

use super::*;

mod commits;
mod coverage;
mod coverage_keys;
mod indexed;
mod path_hints;
mod scan;
mod specs;
mod store_report;
mod timestamps;
pub(super) use commits::{read_head_commit, read_store_commit};
pub(super) use coverage::surface_flow_coverage;
pub(super) use coverage_keys::{
    strip_known_source_extension, surface_logical_path, unindexed_source_paths,
};
pub(super) use indexed::{
    indexed_frameworks_from_graph_paths, indexed_languages_from_graph_paths, normalized_path,
};
pub(super) use path_hints::{
    capped_path_hints, matching_paths, surface_hint_priority, surface_path_match_text,
};
pub(super) use scan::{
    collect_surface_flow_paths, collect_surface_flow_semantic_hits, semantic_path_matches,
};
pub(super) use specs::{
    SURFACE_COVERAGE_SPECS, SURFACE_FLOW_IGNORED_DIRS, SURFACE_FLOW_SEMANTIC_TERMS,
};
pub(super) use store_report::graph_store_observability;
pub(super) use timestamps::{modified_unix_secs, newest_fragment_modified_unix_secs};

pub(super) const SURFACE_FLOW_COVERAGE_SCHEMA_VERSION: u8 = 1;
pub(super) const SURFACE_FLOW_MAX_FRAGMENT_BYTES: u64 = 8_192;
pub(super) const SURFACE_FLOW_MAX_PATH_HINTS: usize = 8;
pub(super) const SURFACE_FLOW_MAX_SCANNED_PATHS: usize = 20_000;

#[derive(Clone, Copy)]
pub(super) struct SurfaceCoverageSpec {
    pub(super) key: &'static str,
    pub(super) label: &'static str,
    pub(super) patterns: &'static [&'static str],
    pub(super) semantic_terms: &'static [&'static str],
}

#[derive(Debug)]
pub(super) struct SurfaceSemanticHit {
    pub(super) path: String,
    pub(super) terms: Vec<&'static str>,
}

#[cfg(test)]
mod tests {
    use super::indexed::{indexed_frameworks_from_graph_paths, language_for_extension};

    #[test]
    fn frameworks_and_languages_are_read_from_indexed_paths() {
        let rows = [
            ("app/settings.py", "django"),
            ("api/serializers.py", "django-rest-framework"),
            ("svc/fastapi_app.py", "fastapi"),
            ("web/blueprint.py", "flask"),
            ("next.config.js", "nextjs"),
            ("src/middleware.ts", "edge-middleware"),
            ("wrangler.toml", "cloudflare-workers"),
            ("vercel.json", "vercel"),
            ("netlify.toml", "netlify"),
            ("config/routes.rb", "rails"),
            ("crates/axum_server.rs", "rust-web"),
        ];
        for (path, framework) in rows {
            let found = indexed_frameworks_from_graph_paths(&[path.to_string()], &[]);
            assert!(found.iter().any(|f| f == framework), "{path}: {found:?}");
        }
        assert!(indexed_frameworks_from_graph_paths(&["notes.txt".to_string()], &[]).is_empty());
        for (extension, language) in [
            ("cs", "csharp"),
            ("go", "go"),
            ("java", "java"),
            ("mjs", "javascript"),
            ("php", "php"),
            ("py", "python"),
            ("rb", "ruby"),
            ("rs", "rust"),
            ("swift", "swift"),
            ("tsx", "typescript"),
        ] {
            assert_eq!(language_for_extension(extension), Some(language));
        }
        assert_eq!(language_for_extension("md"), None);
    }
}
