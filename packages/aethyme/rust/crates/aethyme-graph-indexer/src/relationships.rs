//! Conservative links from structured documentation, configuration, and tests.
//!
//! Links require explicit references and a unique repository-wide code symbol.
//! Plain prose, ambiguous names, and unsupported syntax stay unlinked.

use crate::filesystem::IndexedFile;
use crate::pipeline::BuiltFragment;
use aethyme_graph_schema::{
    Confidence, ConfigValue, DocSection, Edge, EdgeAttributes, EdgeKind, Node, NodeId, NodeKind,
    ReferenceKindHint, Source, SourceRange,
};
use aethyme_graph_storage::{Fragment, FragmentBuildError};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

mod config;
mod edges;
mod index;
mod markdown;
mod symbols;

use config::add_config;
use config::config_key;
#[cfg(test)]
use config::config_target;
use config::json_scalars;
use config::toml_scalars;
use config::yaml_scalars;
use edges::derived_edge;
pub(crate) use edges::is_code_symbol;
use edges::is_test_file;
use edges::is_test_function;
pub(crate) use index::apply;
pub(crate) use index::index_non_code;
pub(crate) use index::should_read;
use markdown::add_markdown;
use markdown::doc_symbol_ref;
use markdown::fence_marker;
use markdown::is_identifier;
use markdown::linked_symbol_ref;
#[cfg(test)]
use markdown::markdown_headings;
use markdown::qualified_ref;
use markdown::section_references;
use markdown::setext_heading;
use symbols::container_names;
use symbols::language_family;
use symbols::scope_matches;
use symbols::unique_code_symbols;

/// A configuration file with more scalars than this is data, not
/// configuration (a lockfile, a fixture, a translation table). Its values are
/// left out rather than turned into tens of thousands of graph nodes.
const MAX_CONFIG_VALUES_PER_FILE: usize = 2_000;

pub(crate) struct PendingNonCode {
    path: String,
    nodes: Vec<Node>,
    edges: Vec<Edge>,
    references: Vec<PendingReference>,
}

struct PendingReference {
    source: NodeId,
    target: SymbolRef,
    attributes: EdgeAttributes,
}

/// A symbol name plus whatever the reference itself says about where the
/// symbol lives. A qualified reference resolves only to a symbol that the
/// qualifier really describes, never to whichever symbol shares the leaf name.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct SymbolRef {
    name: String,
    scope: Scope,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Scope {
    /// A bare name: any uniquely named symbol.
    Any,
    /// `module.name`, `module::name`, `Class.name`: the qualifier must be a
    /// directory or file stem of the symbol's file, or a type declared there.
    Qualifier(String),
    /// `path/to/file.py#name`: the symbol must be declared in that file.
    File(String),
}

impl SymbolRef {
    fn any(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            scope: Scope::Any,
        }
    }
}

struct SymbolTarget {
    id: NodeId,
    path: Box<str>,
}

struct ConfigScalar {
    path: String,
    value: String,
    line: u32,
}

struct Heading {
    line: u32,
    title: String,
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};

    use super::{
        Scope, SymbolRef, SymbolTarget, config_target, language_family, markdown_headings,
        scope_matches, section_references, yaml_scalars,
    };
    use aethyme_graph_schema::NodeId;

    fn qualified(name: &str, qualifier: &str) -> SymbolRef {
        SymbolRef {
            name: name.to_owned(),
            scope: Scope::Qualifier(qualifier.to_owned()),
        }
    }

    fn in_file(name: &str, path: &str) -> SymbolRef {
        SymbolRef {
            name: name.to_owned(),
            scope: Scope::File(path.to_owned()),
        }
    }

    fn references(document: &str, lines: &[&str]) -> Vec<SymbolRef> {
        section_references(lines, 1, lines.len() as u32, document)
            .into_iter()
            .collect()
    }

    #[test]
    fn markdown_only_links_explicit_code_and_fragment_references() {
        let lines = [
            "# API",
            "Call \x60handle_request()\x60 from the client.",
            "[source](src/handlers.py#handle_request)",
            "Plain handle_request prose is not a reference.",
            "\x60\x60\x60python",
            "# this is code, not a section",
            "\x60also_not_a_reference\x60",
            "\x60\x60\x60",
        ];
        let headings = markdown_headings(&lines);
        assert_eq!(headings.len(), 1);
        assert_eq!(headings[0].title, "API");
        assert_eq!(
            references("README.md", &lines),
            vec![
                SymbolRef::any("handle_request"),
                in_file("handle_request", "src/handlers.py"),
            ]
        );
    }

    #[test]
    fn markdown_heading_anchors_and_paths_are_not_symbols() {
        let lines = [
            "See [usage](#usage), [the guide](guide.md#install) and",
            "[a page](https://example.test/x.py#run).",
            "Files: \x60src/handlers.py\x60 and \x60config.yaml\x60.",
        ];
        assert_eq!(references("docs/README.md", &lines), Vec::new());
    }

    #[test]
    fn markdown_links_resolve_against_the_document_and_stay_in_the_repository() {
        assert_eq!(
            references("docs/api/README.md", &["[x](../../src/app.py#run)"]),
            vec![in_file("run", "src/app.py")]
        );
        assert_eq!(
            references("docs/README.md", &["[x](/src/app.py#run)"]),
            vec![in_file("run", "src/app.py")]
        );
        assert_eq!(
            references("docs/README.md", &["[x](../../outside.py#run)"]),
            Vec::new()
        );
    }

    #[test]
    fn markdown_qualified_code_keeps_its_qualifier() {
        assert_eq!(
            references(
                "README.md",
                &["Use \x60handlers.handle_request\x60 or \x60Server::start\x60."]
            ),
            vec![
                qualified("handle_request", "handlers"),
                qualified("start", "Server")
            ]
        );
    }

    #[test]
    fn markdown_setext_sections_keep_heading_boundaries() {
        let lines = [
            "Overview",
            "========",
            "See \x60start_server\x60.",
            "Next",
            "----",
            "No link.",
        ];
        let headings = markdown_headings(&lines);
        assert_eq!(headings.len(), 2);
        assert_eq!(headings[0].title, "Overview");
        assert_eq!(headings[1].title, "Next");
    }

    #[test]
    fn config_links_require_qualified_names() {
        assert_eq!(
            config_target("src.handlers#handle_request"),
            Some(qualified("handle_request", "handlers"))
        );
        assert_eq!(
            config_target("src/handlers.py#handle_request"),
            Some(qualified("handle_request", "handlers"))
        );
        assert_eq!(
            config_target("app.handlers.handle_request"),
            Some(qualified("handle_request", "handlers"))
        );
        assert_eq!(
            config_target("app.handlers:handle_request"),
            Some(qualified("handle_request", "handlers"))
        );
        assert_eq!(config_target("handle_request"), None);
        assert_eq!(
            config_target("example.com"),
            Some(qualified("com", "example"))
        );
        assert_eq!(config_target("1.2.3"), None);
        assert_eq!(config_target("https://example.test/#handle_request"), None);
    }

    #[test]
    fn a_qualifier_must_describe_the_symbol_it_resolves_to() {
        let target = SymbolTarget {
            id: NodeId::new(
                aethyme_graph_schema::NodeKind::Function,
                "repo",
                "src/app/handlers.py",
                "handle_request",
            )
            .unwrap(),
            path: "src/app/handlers.py".into(),
        };
        let mut containers: HashMap<Box<str>, HashSet<String>> = HashMap::new();
        containers.insert(
            "src/app/handlers.py".into(),
            ["Router".to_owned()].into_iter().collect(),
        );
        for (scope, expected) in [
            (Scope::Any, true),
            (Scope::Qualifier("handlers".to_owned()), true),
            (Scope::Qualifier("app".to_owned()), true),
            (Scope::Qualifier("Router".to_owned()), true),
            (Scope::Qualifier("billing".to_owned()), false),
            (Scope::Qualifier("py".to_owned()), false),
            (Scope::File("src/app/handlers.py".to_owned()), true),
            (Scope::File("src/handlers.py".to_owned()), false),
        ] {
            assert_eq!(
                scope_matches(&scope, &target, &containers),
                expected,
                "{scope:?}"
            );
        }
    }

    #[test]
    fn languages_group_by_runtime() {
        assert_eq!(language_family("tests/test_app.py"), "python");
        assert_eq!(
            language_family("web/app.test.tsx"),
            language_family("web/app.js")
        );
        assert_ne!(
            language_family("tests/test_app.py"),
            language_family("web/app.ts")
        );
    }

    #[test]
    fn yaml_values_keep_dotted_paths_and_source_lines() {
        let values = yaml_scalars("server:\n  handler: src.handlers#handle_request\n");
        assert_eq!(values.len(), 1);
        assert_eq!(values[0].path, "server.handler");
        assert_eq!(values[0].value, "src.handlers#handle_request");
        assert_eq!(values[0].line, 2);
    }
}
