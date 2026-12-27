//! Conservative runtime dependency measurements for code-shape analysis.

use std::collections::{BTreeMap, BTreeSet};
#[cfg(test)]
use std::path::Path;
use std::path::PathBuf;
use tree_sitter::Parser;

mod index;
mod javascript;
mod python;
mod resolution;
mod syntax;
use javascript::add_js;
use python::add_python;
use resolution::resolve;
use syntax::{children, text, unquote};

#[derive(Debug, Default)]
pub struct Graph {
    pub edges: BTreeMap<PathBuf, BTreeSet<PathBuf>>,
    pub incomplete: Vec<String>,
    fan_in: BTreeMap<PathBuf, usize>,
    cycle_members: BTreeSet<PathBuf>,
}

pub fn build(
    sources: &BTreeMap<PathBuf, String>,
    external: &[String],
    aliases: &BTreeMap<String, String>,
) -> Result<Graph, String> {
    let known: BTreeSet<_> = sources.keys().cloned().collect();
    let mut graph = Graph::default();
    for (file, source) in sources {
        let extension = file.extension().and_then(|s| s.to_str()).unwrap_or("");
        let language = match extension {
            "py" => tree_sitter_python::LANGUAGE.into(),
            "ts" => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            "tsx" => tree_sitter_typescript::LANGUAGE_TSX.into(),
            "js" | "jsx" | "mjs" | "cjs" => tree_sitter_javascript::LANGUAGE.into(),
            _ => continue,
        };
        let mut parser = Parser::new();
        parser.set_language(&language).map_err(|e| e.to_string())?;
        let tree = parser
            .parse(source, None)
            .ok_or("parser did not return a tree")?;
        if tree.root_node().has_error() {
            return Err(format!("could not parse {}", file.display()));
        }
        let mut edges = BTreeSet::new();
        if extension == "py" {
            add_python(
                tree.root_node(),
                source,
                file,
                &known,
                &mut edges,
                &mut graph.incomplete,
                false,
            );
        } else {
            add_js(
                tree.root_node(),
                source,
                file,
                &known,
                aliases,
                &mut edges,
                &mut graph.incomplete,
            );
        }
        graph.edges.insert(file.clone(), edges);
    }
    graph.incomplete.retain(|message| {
        !external.iter().any(|prefix| {
            message.strip_suffix(prefix).is_some_and(|head| {
                head.ends_with("unresolved package or alias ")
                    || head.ends_with("unresolved Python module ")
            })
        })
    });
    graph.incomplete.sort();
    graph.incomplete.dedup();
    graph.index();
    Ok(graph)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn graph_counts_runtime_edges_and_cycles_but_not_type_imports() {
        let sources = BTreeMap::from([
            (
                PathBuf::from("a.ts"),
                "import { b } from './b'; import type { C } from './c';".to_string(),
            ),
            (
                PathBuf::from("b.ts"),
                "import './a'; export const b = 1;".to_string(),
            ),
            (PathBuf::from("c.ts"), "export type C = string;".to_string()),
        ]);
        let graph = build(&sources, &[], &BTreeMap::new()).unwrap();
        assert!(graph.incomplete.is_empty(), "{:?}", graph.incomplete);
        assert_eq!(graph.fan_in(Path::new("b.ts")), 1);
        assert!(graph.in_cycle(Path::new("a.ts")));
        assert!(!graph.in_cycle(Path::new("c.ts")));
    }
    #[test]
    fn unresolved_imports_are_not_silent() {
        let graph = build(
            &BTreeMap::from([(
                PathBuf::from("a.ts"),
                "import x from '@app/missing';".to_string(),
            )]),
            &[],
            &BTreeMap::new(),
        )
        .unwrap();
        assert_eq!(graph.incomplete.len(), 1);
    }
    #[test]
    fn cycle_members_do_not_include_bridges_or_dependents() {
        let sources = BTreeMap::from([
            (PathBuf::from("a.ts"), "import './b';".to_string()),
            (
                PathBuf::from("b.ts"),
                "import './a'; import './c';".to_string(),
            ),
            (PathBuf::from("c.ts"), "import './d';".to_string()),
            (PathBuf::from("d.ts"), "export const d = 1;".to_string()),
            (PathBuf::from("e.ts"), "import './a';".to_string()),
        ]);
        let graph = build(&sources, &[], &BTreeMap::new()).unwrap();
        assert!(graph.in_cycle(Path::new("a.ts")));
        assert!(graph.in_cycle(Path::new("b.ts")));
        for file in ["c.ts", "d.ts", "e.ts"] {
            assert!(!graph.in_cycle(Path::new(file)), "{file}");
        }
        assert_eq!(graph.fan_in(Path::new("a.ts")), 2);
    }
    #[test]
    fn configured_aliases_resolve_to_local_edges_and_do_not_mask_missing_targets() {
        let aliases = BTreeMap::from([("@/".into(), "src/".into())]);
        let sources = BTreeMap::from([
            (
                PathBuf::from("src/a.ts"),
                "import '@/b'; import '@/missing';".to_string(),
            ),
            (PathBuf::from("src/b.ts"), "export const b = 1;".to_string()),
        ]);
        let graph = build(&sources, &["@/missing".into()], &aliases).unwrap();
        assert_eq!(graph.fan_in(Path::new("src/b.ts")), 1);
        assert_eq!(graph.incomplete.len(), 1);
        assert!(graph.incomplete[0].contains("unresolved mapped alias"));
    }

    fn graph(files: &[(&str, &str)], aliases: &[(&str, &str)]) -> Result<Graph, String> {
        let sources = files
            .iter()
            .map(|(path, source)| (PathBuf::from(path), source.to_string()))
            .collect();
        let aliases = aliases
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        build(&sources, &[], &aliases)
    }

    fn edges<'a>(graph: &'a Graph, file: &str) -> Vec<&'a str> {
        graph.edges[Path::new(file)]
            .iter()
            .map(|p| p.to_str().unwrap())
            .collect()
    }

    #[test]
    fn javascript_specifiers_resolve_like_the_compiler() {
        let g = graph(
            &[
                (
                    "src/a.tsx",
                    "import './a'; import './b.js'; import type {T} from './t'; import {type U} from './u';\nrequire('./c'); require(name); require(); require(`./c`);\nimport '@/a'; import '@/self'; import 'node:fs'; import '../../outside';\n",
                ),
                ("src/b.ts", "export const b = 1;"),
                ("src/c.jsx", "export const c = 1;"),
                ("src/self.ts", "import '@/self';"),
                ("src/t.ts", "export type T = string;"),
                ("src/u.ts", "export type U = string;"),
                ("notes.md", "ignored"),
            ],
            &[("@/", "src/")],
        )
        .unwrap();
        assert_eq!(
            edges(&g, "src/a.tsx"),
            ["src/b.ts", "src/c.jsx", "src/self.ts"]
        );
        assert!(edges(&g, "src/self.ts").is_empty());
        assert!(!g.edges.contains_key(Path::new("notes.md")));
        assert_eq!(
            g.incomplete,
            [
                "src/a.tsx: dynamic import cannot be resolved",
                "src/a.tsx: unresolved relative import ../../outside",
            ]
        );
        assert_eq!(resolve(Path::new("/abs"), &BTreeSet::new()), None);
        assert_eq!(unquote("x"), None);
    }

    #[test]
    fn python_imports_resolve_modules_names_and_relative_levels() {
        let g = graph(
            &[
                (
                    "pkg/a.py",
                    "import pkg.b\nfrom . import c, a\nfrom .d import *\nfrom .missing import thing\nfrom ...far import x\nimport os, sys\nimport nowhere\nif TYPE_CHECKING:\n    import pkg.only_types\nelif True:\n    import pkg.e\nif typing.TYPE_CHECKING:\n    import pkg.only_types\n__import__('x')\ndef later():\n    import pkg.deferred\nimport pkg.a\n",
                ),
                ("pkg/b.py", "B = 1\n"),
                ("pkg/c.py", "C = 1\n"),
                ("pkg/d.py", "D = 1\n"),
                ("pkg/e.py", "E = 1\n"),
                ("pkg/only_types.py", "T = 1\n"),
                ("pkg/deferred.py", "L = 1\n"),
                ("pkg/__init__.py", ""),
            ],
            &[],
        )
        .unwrap();
        assert_eq!(
            edges(&g, "pkg/a.py"),
            [
                "pkg/__init__.py",
                "pkg/b.py",
                "pkg/c.py",
                "pkg/d.py",
                "pkg/e.py"
            ]
        );
        for message in [
            "pkg/a.py: dynamic Python import cannot be resolved",
            "pkg/a.py: invalid relative import ...far",
            "pkg/a.py: multiple Python imports require resolution",
            "pkg/a.py: unresolved Python module nowhere",
            "pkg/a.py: unresolved relative import .missing",
        ] {
            assert!(
                g.incomplete.iter().any(|m| m == message),
                "{message}: {:?}",
                g.incomplete
            );
        }
    }

    #[test]
    fn a_syntax_error_is_reported() {
        assert_eq!(
            graph(&[("a.ts", "function (")], &[]).unwrap_err(),
            "could not parse a.ts"
        );
    }
}
