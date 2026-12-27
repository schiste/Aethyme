use crate::context_pack::{Anchor, AnchorKind};
use crate::graph::search::{score_symbol, symbol_search_multi};
use crate::map::RepositoryMap;
use crate::model::edge::EdgeKind;
use crate::model::file::FileRole;
use crate::model::task::{TaskInput, TaskKind};
use crate::store::redb::graph_store::{
    GraphStoreError, NeighborDirection, OverviewV2, OverviewV2Limits, ReadOnlyGraphStore,
    StoredNodeKind, SymbolMatchOptions,
};

mod area_filter;
mod areas;
mod areas_redb;
mod code_files;
mod config;
mod explain_areas;
mod explain_docs;
mod file_refs;
mod navigation_config;
mod resolve;
mod resolve_redb;
use area_filter::{filter_primary_area_anchors, filter_primary_area_anchors_redb};
pub(super) use areas::file_for_symbol;
use areas::{area_anchors, file_area_name};
use areas_redb::{area_anchors_redb, file_area_name_redb, file_for_symbol_redb};
use code_files::{code_file_anchors, code_file_anchors_redb, symbol_anchors_redb};
use config::{config_anchors, config_anchors_redb};
use explain_areas::{
    explain_repo_area_anchors, explain_repo_area_anchors_redb, explain_repo_config_anchors,
    explain_repo_config_anchors_redb,
};
use explain_docs::{
    explain_repo_doc_anchors, explain_repo_doc_anchors_redb, explain_repo_entrypoint_anchors,
    explain_repo_entrypoint_anchors_redb,
};
use file_refs::{
    candidate_queries, file_reference_anchors, file_reference_anchors_redb, wants_area_anchor,
};
use navigation_config::{navigation_config_anchors, navigation_config_anchors_redb};
pub use resolve::resolve_anchors;
pub use resolve_redb::resolve_anchors_redb;

const STOP_WORDS: &[&str] = &[
    "change",
    "changes",
    "update",
    "updates",
    "modify",
    "modifies",
    "fix",
    "fixes",
    "the",
    "this",
    "that",
    "repo",
    "repository",
    "component",
    "behavior",
    "flow",
    "find",
    "about",
    "where",
    "managed",
    "manages",
    "manage",
    // Task-instruction verbs already captured as semantic flags in scoring
    "controls",
    "owns",
    "identify",
    "name",
    // Common noise words from bug-fix task descriptions
    "failing",
    "failed",
    "test",
    "tests",
    "pass",
    "passing",
    "does",
    "not",
    "bug",
    "error",
];

#[cfg(test)]
mod tests {
    use std::fs;

    use crate::context_pack::AnchorKind;

    use super::resolve_anchors;
    use crate::map::RepositoryMap;
    use crate::model::task::TaskInput;

    #[test]
    fn fix_task_extracts_file_reference_from_task_text() {
        let root = std::env::temp_dir().join("aethyme_engine_anchor_fileref_test");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("packages/auth/src/__tests__")).expect("create test dir");
        fs::create_dir_all(root.join("packages/auth/src")).expect("create src dir");
        fs::write(
            root.join("packages/auth/src/__tests__/ability-implications.test.ts"),
            "import { describe } from 'vitest'\ndescribe('test', () => {})\n",
        )
        .expect("write test file");
        fs::write(
            root.join("packages/auth/src/rbac-canonical.ts"),
            "export const PERMISSION_IMPLICATIONS = {}\n",
        )
        .expect("write source file");

        let map = RepositoryMap::build(&root).expect("build repository map");
        let task = TaskInput::from_task_text(
            "Fix failing test: manage permission does not imply share in ability-implications.test.ts",
        );
        let anchors = resolve_anchors(&map, &task, 5);

        // Should find the referenced test file
        assert!(
            anchors
                .iter()
                .any(|a| a.id.contains("ability-implications.test.ts")),
            "expected anchor for ability-implications.test.ts, got: {:?}",
            anchors.iter().map(|a| &a.id).collect::<Vec<_>>()
        );
        // Should anchor on the parent area (packages in this minimal repo)
        assert!(
            anchors.iter().any(|a| a.kind == AnchorKind::Folder),
            "expected at least one area anchor, got: {:?}",
            anchors.iter().map(|a| (&a.kind, &a.id)).collect::<Vec<_>>()
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn change_symbol_task_extracts_useful_symbol_token() {
        let root = std::env::temp_dir().join("aethyme_engine_anchor_test");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("src")).expect("create temp repo");
        fs::write(
            root.join("src/auth.py"),
            "def validate_token():\n    return True\n",
        )
        .expect("write source file");

        let map = RepositoryMap::build(&root).expect("build repository map");
        let task = TaskInput::from_task_text("Update validate_token flow");
        let anchors = resolve_anchors(&map, &task, 3);

        assert!(
            anchors
                .iter()
                .any(|anchor| anchor.id.contains("validate_token"))
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn explain_repo_prefers_structural_folder_anchors() {
        let root = std::env::temp_dir().join("aethyme_engine_anchor_repo_test");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("documentation")).expect("create docs dir");
        fs::create_dir_all(root.join("GameEngine/src")).expect("create engine dir");
        fs::write(root.join("README.md"), "# Demo Repo\n").expect("write readme");
        fs::write(
            root.join("documentation/technical-architecture.md"),
            "# Architecture\n",
        )
        .expect("write architecture doc");
        fs::write(root.join("GameEngine/src/main.rs"), "fn main() {}\n").expect("write entrypoint");
        fs::write(
            root.join("GameEngine/Cargo.toml"),
            "[package]\nname='demo'\n",
        )
        .expect("write manifest");

        let map = RepositoryMap::build(&root).expect("build repository map");
        let task = TaskInput::from_task_text("Explain this repo");
        let anchors = resolve_anchors(&map, &task, 5);

        assert!(anchors.iter().any(|anchor| anchor.id == "README.md"));
        assert!(anchors.iter().any(|anchor| anchor.id == "documentation"));
        assert!(anchors.iter().any(|anchor| anchor.id == "GameEngine"));
        assert!(
            anchors
                .iter()
                .any(|anchor| anchor.id.ends_with("technical-architecture.md"))
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn unknown_arm_narrative_query_surfaces_symbols_not_only_folders() {
        // Regression test for the MediaWiki bug-fix-1 anchor gap.
        //
        // Pre-2026-05-10: a narrative query with many tokens that
        // happen to match top-level folder names would fill the
        // anchor limit (default 5) with folder anchors, leaving no
        // budget for symbol matches. Symbols were appended AFTER
        // areas in the Unknown arm — too late.
        //
        // Post-2026-05-10: the Unknown arm runs `symbol_search`
        // before `area_anchors`, with areas as fillers. A query
        // that mentions a symbol present in the graph MUST surface
        // at least one Symbol anchor.
        let root = std::env::temp_dir().join("aethyme_engine_anchor_narrative_test");
        let _ = fs::remove_dir_all(&root);
        // Set up a minimal repo with one symbol whose name matches a
        // query token, plus several folder names that match other
        // query tokens (to simulate the "areas saturate limit" case).
        fs::create_dir_all(root.join("Page/sub")).expect("create dir");
        fs::create_dir_all(root.join("Diff/sub")).expect("create dir");
        fs::create_dir_all(root.join("Revision/sub")).expect("create dir");
        fs::create_dir_all(root.join("Watchlist/sub")).expect("create dir");
        // Stub file in each folder so they're registered as areas.
        for name in &["Page", "Diff", "Revision", "Watchlist"] {
            fs::write(
                root.join(name).join("sub").join("Stub.py"),
                "def stub():\n    pass\n",
            )
            .expect("write stub");
        }
        // The producer symbol — name matches a query token.
        // Use `showDiffPage` because:
        //   - it doesn't contain change/update/modify/fix substrings,
        //     so the task stays classified as Unknown;
        //   - `Page` in its name also matches an area, exposing the
        //     symbols-vs-folders competition.
        fs::write(
            root.join("Page/sub/handler.py"),
            "def showDiffPage(self):\n    return 42\n",
        )
        .expect("write handler.py");

        let map = RepositoryMap::build(&root).expect("build repository map");

        // Descriptive query mimicking T419918: no fix/change/update/
        // modify verb, so classifies as Unknown. The tokens "page",
        // "diff", "revision", "watchlist" all match area names; the
        // token "showDiffPage" matches our planted symbol.
        let task = TaskInput::from_task_text(
            "Viewing a diff on a watchlisted page calls showDiffPage \
             and marks revisions as seen instead of only the one viewed",
        );
        assert_eq!(
            task.kind,
            crate::model::task::TaskKind::Unknown,
            "test setup precondition: query must classify as Unknown; \
             got {:?}",
            task.kind,
        );

        let anchors = resolve_anchors(&map, &task, 5);

        // Post-fix: at least one Symbol anchor must surface even
        // though four folder names (Page, Diff, Revision, Watchlist)
        // match query tokens and would have saturated the limit
        // pre-fix.
        let symbol_count = anchors
            .iter()
            .filter(|a| a.kind == AnchorKind::Symbol)
            .count();
        assert!(
            symbol_count >= 1,
            "expected at least 1 Symbol anchor; got {}: {:?}",
            symbol_count,
            anchors.iter().map(|a| (&a.kind, &a.id)).collect::<Vec<_>>()
        );
        // And the showDiffPage symbol specifically should be among
        // the anchors — that's the canonical recall test.
        assert!(
            anchors.iter().any(|a| a.id.contains("showDiffPage")),
            "expected an anchor naming `showDiffPage`; got: {:?}",
            anchors.iter().map(|a| &a.id).collect::<Vec<_>>()
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn unknown_arm_orientation_query_still_gets_folder_anchors() {
        // Companion to the test above: a query that has NO matching
        // symbols (purely a "what's in here?" exploration) must
        // still get folder anchors as fillers. This pins the
        // "areas-as-filler" semantics — they appear when nothing
        // more specific does, preserving the orientation value of
        // the Unknown arm.
        let root = std::env::temp_dir().join("aethyme_engine_anchor_orientation_test");
        let _ = fs::remove_dir_all(&root);
        // Mimic the structure of `explain_repo_prefers_structural_folder_anchors`
        // (which we know produces area anchors): top-level dirs with
        // content. This guarantees the test environment HAS areas to
        // surface.
        fs::create_dir_all(root.join("Inventory/src")).expect("create dir");
        fs::create_dir_all(root.join("Auth/src")).expect("create dir");
        fs::write(root.join("Inventory/src/lib.py"), "def stub():\n    pass\n")
            .expect("write inventory file");
        fs::write(root.join("Auth/src/lib.py"), "def stub():\n    pass\n")
            .expect("write auth file");

        let map = RepositoryMap::build(&root).expect("build repository map");
        // Query with no token matching any planted symbol name.
        // "look around in the Inventory area" → token "inventory"
        // matches the Inventory folder; no symbol named "inventory"
        // exists. We expect a Folder anchor for Inventory.
        let task = TaskInput::from_task_text("Look around in the Inventory area");
        assert_eq!(
            task.kind,
            crate::model::task::TaskKind::Unknown,
            "test setup precondition: query must classify as Unknown; \
             got {:?}",
            task.kind,
        );
        let anchors = resolve_anchors(&map, &task, 5);

        assert!(
            anchors.iter().any(|a| a.kind == AnchorKind::Folder),
            "orientation queries must still receive folder anchors; \
             got: {:?}",
            anchors.iter().map(|a| (&a.kind, &a.id)).collect::<Vec<_>>()
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn manifest_navigation_task_prefers_config_and_area_anchors() {
        let root = std::env::temp_dir().join("aethyme_engine_anchor_manifest_test");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("GameEngine/src")).expect("create engine dir");
        fs::create_dir_all(root.join("Other")).expect("create other dir");
        fs::write(root.join("GameEngine/src/main.rs"), "fn main() {}\n").expect("write entrypoint");
        fs::write(
            root.join("GameEngine/Cargo.toml"),
            "[package]\nname='demo'\n",
        )
        .expect("write manifest");
        fs::write(root.join("Other/project.godot"), "[application]\n")
            .expect("write off-area config");

        let map = RepositoryMap::build(&root).expect("build repository map");
        let task = TaskInput::from_task_text(
            "Find the manifest that manages the main code entrypoint in the GameEngine area",
        );
        let anchors = resolve_anchors(&map, &task, 5);

        assert_eq!(
            task.kind,
            crate::model::task::TaskKind::NavigateConfigOwnership
        );
        assert!(
            anchors
                .iter()
                .any(|anchor| anchor.id.ends_with("Cargo.toml"))
        );
        assert!(anchors.iter().any(|anchor| anchor.id == "GameEngine"));
        assert!(
            !anchors
                .iter()
                .any(|anchor| anchor.id.contains("Other/project.godot"))
        );
        assert_eq!(
            anchors
                .iter()
                .filter(|anchor| anchor.kind == AnchorKind::File)
                .count(),
            1
        );

        let _ = fs::remove_dir_all(&root);
    }
}
