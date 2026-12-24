//! What a caller is told when indexing is refused or fails.

use aethyme_graph_indexer::{
    FilesystemIndexerError, IndexRepoError, IndexerContext, LanguageIndexError, LinkError,
    WalkOptions, default_registry, index_repo_to_disk, link_repo_path, walk_source_tree,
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
        // JavaScript is parsed by the TypeScript indexer.
        let expected = if language == "javascript" {
            "typescript"
        } else {
            language
        };
        assert_eq!(registry.get(language).unwrap().language(), expected);
        assert!(registry.parser_for(language).is_some(), "{language}");
    }
    assert!(registry.get("cobol").is_none());
    assert_eq!(registry.parser_for("cobol"), None);
}

#[test]
fn indexing_and_linking_errors_name_the_step_that_failed() {
    let guard = || std::io::Error::other("guarded");
    let walk = FilesystemIndexerError::Walk {
        message: "w".into(),
    };
    let parse = LanguageIndexError::Parse {
        message: "p".into(),
    };
    let read = IndexRepoError::ReadSource {
        source_path: "a.py".into(),
        message: "gone".into(),
    };
    for (message, expected) in [
        (
            IndexRepoError::WriteGuard(guard()).to_string(),
            "index_repo: guarded",
        ),
        (
            IndexRepoError::Walk(walk).to_string(),
            "index_repo: filesystem walk failed: w",
        ),
        (
            IndexRepoError::Language(parse).to_string(),
            "index_repo: language parse: p",
        ),
        (read.to_string(), "index_repo: read \"a.py\": gone"),
        (
            LinkError::WriteGuard(guard()).to_string(),
            "link_repo: guarded",
        ),
    ] {
        assert_eq!(message, expected);
    }
}

#[test]
fn linking_a_damaged_fragment_names_the_source_file() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::write(temp.path().join("a.py"), "def f():\n    g()\n").unwrap();
    let context = IndexerContext::new("a", temp.path(), "1").unwrap();
    let summary = index_repo_to_disk(&context, &WalkOptions::default()).unwrap();
    for fragment in &summary.fragments_written {
        std::fs::write(temp.path().join(fragment), b"damaged").unwrap();
    }
    let error = link_repo_path(temp.path().to_path_buf()).unwrap_err();
    assert!(error.to_string().contains("a.py"), "{error}");
}
