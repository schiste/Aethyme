//! What a caller is told when indexing is refused or fails.

use aethyme_graph_indexer::{
    FilesystemIndexerError, IndexerContext, LanguageIndexError, WalkOptions, default_registry,
    index_repo_to_disk, link_repo_path, walk_source_tree,
};

fn refusal(name: &str, root: &str, engine: &str) -> String {
    IndexerContext::new(name, root, engine)
        .unwrap_err()
        .to_string()
}

#[test]
fn a_context_names_the_value_it_refuses() {
    for (message, expected) in [
        (refusal("", "/r", "1"), "repo_name must not be empty"),
        (refusal("a:b", "/r", "1"), "\"a:b\" contains ':'"),
        (refusal("a", "/r", ""), "engine_version must not be empty"),
        (refusal("a", "rel", "1"), "\"rel\" is relative"),
    ] {
        assert!(message.contains(expected), "{message}");
    }
    let context = IndexerContext::new("a", "/r", "1").unwrap();
    for (error, expected) in [
        (
            context.clone().with_source_revision("").unwrap_err(),
            "source_revision must not be empty",
        ),
        (
            context.clone().with_source_tree_digest("").unwrap_err(),
            "source_tree_digest must not be empty",
        ),
    ] {
        assert!(error.to_string().contains(expected), "{error}");
    }
    let bound = context
        .with_source_revision("abc")
        .unwrap()
        .with_source_tree_digest("def")
        .unwrap();
    assert_eq!(bound.source_revision(), Some("abc"));
    assert_eq!(bound.source_tree_digest(), Some("def"));
}

#[test]
fn walking_and_linking_a_missing_repository_fail_with_their_cause() {
    let temp = tempfile::tempdir().unwrap();
    let missing = temp.path().join("missing");
    let context = IndexerContext::new("a", &missing, "1").unwrap();
    let walk = walk_source_tree(&context, &WalkOptions::default()).unwrap_err();
    assert!(
        walk.to_string().starts_with("filesystem walk failed: "),
        "{walk}"
    );
    let indexed = index_repo_to_disk(&context, &WalkOptions::default()).unwrap_err();
    assert!(indexed.to_string().starts_with("index_repo: "), "{indexed}");
    let linked = link_repo_path(missing).unwrap_err();
    assert!(linked.to_string().starts_with("link_repo: "), "{linked}");
    let message = FilesystemIndexerError::Walk {
        message: "boom".into(),
    };
    assert_eq!(message.to_string(), "filesystem walk failed: boom");
}

#[test]
fn language_errors_say_whether_parsing_or_a_node_failed() {
    let parse = LanguageIndexError::Parse {
        message: "m".into(),
    };
    let node = LanguageIndexError::NodeConstruction {
        message: "m".into(),
    };
    assert_eq!(parse.to_string(), "language parse: m");
    assert_eq!(node.to_string(), "language node construction: m");
}

#[test]
fn the_default_registry_parses_five_languages() {
    let registry = default_registry();
    let languages: Vec<&str> = registry.languages().collect();
    assert_eq!(
        languages,
        ["javascript", "php", "python", "rust", "typescript"]
    );
    for language in languages {
        assert_eq!(registry.get(language).unwrap().language(), language);
        assert!(registry.parser_for(language).is_some(), "{language}");
    }
    assert!(registry.get("cobol").is_none());
    assert_eq!(registry.parser_for("cobol"), None);
}
