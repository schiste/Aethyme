use super::*;

mod rust_php;
mod rust_refs;

/// A blob store over in-memory fixtures; counts the blobs it serves.
struct Fixture {
    blobs: HashMap<[u8; 20], Vec<u8>>,
    served: usize,
}

impl BlobReader for Fixture {
    fn read_blobs(&mut self, oids: &[[u8; 20]]) -> Result<Vec<Vec<u8>>, String> {
        self.served += oids.len();
        oids.iter()
            .map(|oid| {
                self.blobs
                    .get(oid)
                    .cloned()
                    .ok_or_else(|| "missing blob".to_string())
            })
            .collect()
    }
}

fn fixture(files: &[(&str, &str)]) -> (Vec<TreeEntry>, Fixture) {
    let mut blobs = HashMap::new();
    let mut tree = Vec::new();
    for (path, content) in files {
        let digest = blake3::hash(content.as_bytes());
        let mut oid = [0_u8; 20];
        oid.copy_from_slice(&digest.as_bytes()[..20]);
        blobs.insert(oid, content.as_bytes().to_vec());
        tree.push(TreeEntry {
            path: (*path).to_string(),
            oid,
            size: content.len() as u64,
        });
    }
    (tree, Fixture { blobs, served: 0 })
}

pub(super) fn build(files: &[(&str, &str)]) -> ImportMap {
    let (tree, mut reader) = fixture(files);
    build_import_map(tree, None, &BuildOptions::default(), &mut reader)
        .unwrap()
        .0
}

fn importers(map: &ImportMap, path: &str) -> Vec<String> {
    let mut found: Vec<String> = map
        .query()
        .related(path)
        .importers
        .into_iter()
        .map(|hit| hit.path)
        .collect();
    found.sort();
    found
}

fn tests_of(map: &ImportMap, path: &str) -> Vec<String> {
    let mut found: Vec<String> = map
        .query()
        .related(path)
        .tests
        .into_iter()
        .map(|hit| hit.path)
        .collect();
    found.sort();
    found
}

#[test]
fn barrel_pass_through_reaches_the_page_view() {
    let map = build(&[
        (
            "pkg/src/risk/RiskRulesTable.tsx",
            "export const RiskRulesTable = () => null;",
        ),
        (
            "pkg/src/risk/index.ts",
            "export { RiskRulesTable } from './RiskRulesTable';\nexport * from './other';",
        ),
        ("pkg/src/risk/other.ts", "export const x = 1;"),
        (
            "pkg/src/risk/RiskRulesListPageView.tsx",
            "import { RiskRulesTable } from './index';\nexport const V = () => <RiskRulesTable />;",
        ),
        (
            "pkg/src/risk/risk.rule.table.test.tsx",
            "import { RiskRulesTable } from './RiskRulesTable';",
        ),
        (
            "pkg/src/risk/RiskRulesListPageView.test.tsx",
            "import { V } from './RiskRulesListPageView';",
        ),
    ]);
    let found = importers(&map, "pkg/src/risk/RiskRulesTable.tsx");
    assert_eq!(
        found,
        vec![
            "pkg/src/risk/RiskRulesListPageView.tsx",
            "pkg/src/risk/index.ts"
        ]
    );
    let hits = map.query().related("pkg/src/risk/RiskRulesTable.tsx");
    let through = hits
        .importers
        .iter()
        .find(|hit| hit.path.ends_with("PageView.tsx"))
        .unwrap();
    assert_eq!(through.reason, "barrel");
    assert_eq!(through.via.as_deref(), Some("pkg/src/risk/index.ts"));
    assert_eq!(
        tests_of(&map, "pkg/src/risk/RiskRulesTable.tsx"),
        vec![
            "pkg/src/risk/RiskRulesListPageView.test.tsx",
            "pkg/src/risk/risk.rule.table.test.tsx"
        ]
    );
}

#[test]
fn bound_import_that_is_exported_again_is_a_barrel() {
    let map = build(&[
        ("src/a.ts", "export const A = 1;"),
        ("src/index.ts", "import { A } from './a';\nexport { A };"),
        ("src/user.ts", "import { A } from './index';"),
    ]);
    assert_eq!(
        importers(&map, "src/a.ts"),
        vec!["src/index.ts", "src/user.ts"]
    );
}

#[test]
fn jsx_component_import_type_import_and_mocks_are_edges() {
    let map = build(&[
        (
            "ui/InlineSelect.tsx",
            "export const InlineSelect = () => null;",
        ),
        ("ui/types.ts", "export type T = string;"),
        ("ui/real.ts", "export const real = 1;"),
        (
            "ui/Form.tsx",
            "import { InlineSelect } from './InlineSelect';\nimport type { T } from './types';\nexport const F = () => <InlineSelect />;",
        ),
        (
            "ui/Form.test.tsx",
            "import { vi } from 'vitest';\nvi.mock('./InlineSelect', () => ({}));\nconst actual = await vi.importActual('./real');",
        ),
    ]);
    assert_eq!(importers(&map, "ui/InlineSelect.tsx"), vec!["ui/Form.tsx"]);
    assert_eq!(importers(&map, "ui/types.ts"), vec!["ui/Form.tsx"]);
    assert_eq!(
        tests_of(&map, "ui/InlineSelect.tsx"),
        vec!["ui/Form.test.tsx"]
    );
    assert_eq!(tests_of(&map, "ui/real.ts"), vec!["ui/Form.test.tsx"]);
}

#[test]
fn require_dynamic_import_and_js_to_ts_extension_mapping() {
    let map = build(&[
        ("lib/a.ts", "export const a = 1;"),
        ("lib/b.ts", "export const b = 1;"),
        ("lib/c.cjs", "module.exports = 1;"),
        (
            "lib/main.ts",
            "import { a } from './a.js';\nconst lazy = () => import('./b');\nconst c = require('./c.cjs');\n// import './commented'\nconst s = \"import './stringy'\";",
        ),
    ]);
    for target in ["lib/a.ts", "lib/b.ts", "lib/c.cjs"] {
        assert_eq!(importers(&map, target), vec!["lib/main.ts"], "{target}");
    }
    let main = &map.files[map.file_index("lib/main.ts").unwrap()];
    assert!(
        main.refs
            .iter()
            .all(|r| !r.spec.contains("commented") && !r.spec.contains("stringy"))
    );
}

#[test]
fn tsconfig_paths_with_extends_and_workspace_package_exports() {
    let map = build(&[
        (
            "tsconfig.base.json",
            "{ // comment\n \"compilerOptions\": { \"baseUrl\": \".\", \"paths\": { \"@lib/*\": [\"packages/lib/src/*\"], }, } }",
        ),
        (
            "apps/web/tsconfig.json",
            "{ \"extends\": \"../../tsconfig.base.json\" }",
        ),
        (
            "apps/web/src/page.ts",
            "import { util } from '@lib/util';\nimport { core } from '@acme/core';\nimport { sub } from '@acme/core/sub';",
        ),
        ("packages/lib/src/util.ts", "export const util = 1;"),
        (
            "packages/core/package.json",
            "{ \"name\": \"@acme/core\", \"exports\": { \".\": { \"import\": \"./dist/index.js\", \"types\": \"./dist/index.d.ts\" }, \"./sub\": \"./dist/sub.js\" } }",
        ),
        ("packages/core/src/index.ts", "export const core = 1;"),
        ("packages/core/src/sub.ts", "export const sub = 1;"),
    ]);
    assert_eq!(
        importers(&map, "packages/lib/src/util.ts"),
        vec!["apps/web/src/page.ts"]
    );
    assert_eq!(
        importers(&map, "packages/core/src/index.ts"),
        vec!["apps/web/src/page.ts"]
    );
    assert_eq!(
        importers(&map, "packages/core/src/sub.ts"),
        vec!["apps/web/src/page.ts"]
    );
}

#[test]
fn python_absolute_relative_package_and_function_local_imports() {
    let map = build(&[
        ("backend/manage.py", ""),
        ("backend/core/__init__.py", ""),
        ("backend/core/email_lifecycle.py", "def send(): pass"),
        ("backend/core/state.py", "X = 1"),
        (
            "backend/core/views.py",
            "from core.email_lifecycle import send\nfrom . import state\nimport core.state as st\n",
        ),
        (
            "backend/core/worker.py",
            "def run():\n    from core.email_lifecycle import send\n    return send()\n",
        ),
        (
            "backend/core/tests/test_email_lifecycle.py",
            "from core import email_lifecycle\n",
        ),
        ("backend/core/tests/__init__.py", ""),
        (
            "backend/core/tests/test_worker.py",
            "from ..worker import run\n",
        ),
    ]);
    assert_eq!(
        importers(&map, "backend/core/email_lifecycle.py"),
        vec!["backend/core/views.py", "backend/core/worker.py"]
    );
    // The direct test, and the test of the worker that imports it (two hops).
    assert_eq!(
        tests_of(&map, "backend/core/email_lifecycle.py"),
        vec![
            "backend/core/tests/test_email_lifecycle.py",
            "backend/core/tests/test_worker.py"
        ]
    );
    assert_eq!(
        importers(&map, "backend/core/state.py"),
        vec!["backend/core/views.py"]
    );
    assert_eq!(
        tests_of(&map, "backend/core/worker.py"),
        vec!["backend/core/tests/test_worker.py"]
    );
    let worker = &map.files[map.file_index("backend/core/worker.py").unwrap()];
    assert_eq!(worker.refs[0].kind, EdgeKind::PyLocal);
}

#[test]
fn markdown_links_and_backticked_paths_are_doc_edges() {
    let map = build(&[
        (
            "docs/audit.md",
            "See [machine](../backend/core/state.py#L3) and `backend/core/state.py` and [web](https://x.y/z.py).",
        ),
        ("backend/core/state.py", "X = 1"),
    ]);
    let related = map.query().related("backend/core/state.py");
    assert_eq!(related.docs.len(), 1);
    assert_eq!(related.docs[0].path, "docs/audit.md");
}

#[test]
fn incremental_build_rereads_only_changed_files_and_matches_a_full_build() {
    let base = [
        ("src/a.ts", "export const a = 1;"),
        ("src/b.ts", "import { a } from './a';"),
        ("src/c.ts", "export const c = 1;"),
    ];
    let (tree, mut reader) = fixture(&base);
    let (first, _) = build_import_map(tree, None, &BuildOptions::default(), &mut reader).unwrap();

    // b now imports c as well, and a new file d imports a.
    let next = [
        ("src/a.ts", "export const a = 1;"),
        (
            "src/b.ts",
            "import { a } from './a';\nimport { c } from './c';",
        ),
        ("src/c.ts", "export const c = 1;"),
        ("src/d.ts", "import { a } from './a';"),
    ];
    let (tree, mut reader) = fixture(&next);
    let (incremental, stats) =
        build_import_map(tree, Some(&first), &BuildOptions::default(), &mut reader).unwrap();
    assert!(stats.incremental);
    assert_eq!(stats.files_reparsed, 2, "only b and d are new blobs");
    assert_eq!(reader.served, 2);
    assert_eq!(incremental, build(&next));

    // A deleted target: b's import of c no longer resolves, without re-reading b.
    let after_delete = [
        ("src/a.ts", "export const a = 1;"),
        (
            "src/b.ts",
            "import { a } from './a';\nimport { c } from './c';",
        ),
        ("src/d.ts", "import { a } from './a';"),
    ];
    let (tree, mut reader) = fixture(&after_delete);
    let (deleted, stats) = build_import_map(
        tree,
        Some(&incremental),
        &BuildOptions::default(),
        &mut reader,
    )
    .unwrap();
    assert_eq!(stats.files_reparsed, 0);
    assert_eq!(reader.served, 0);
    assert_eq!(deleted, build(&after_delete));
    assert!(importers(&deleted, "src/a.ts").contains(&"src/b.ts".to_string()));
}

#[test]
fn a_changed_tsconfig_forces_a_full_rebuild() {
    let one = [
        (
            "tsconfig.json",
            "{\"compilerOptions\":{\"baseUrl\":\"src\"}}",
        ),
        ("src/a.ts", "export const a = 1;"),
        ("src/b.ts", "import { a } from 'a';"),
    ];
    let (tree, mut reader) = fixture(&one);
    let (first, _) = build_import_map(tree, None, &BuildOptions::default(), &mut reader).unwrap();
    assert_eq!(importers(&first, "src/a.ts"), vec!["src/b.ts"]);
    let two = [
        ("tsconfig.json", "{\"compilerOptions\":{}}"),
        ("src/a.ts", "export const a = 1;"),
        ("src/b.ts", "import { a } from 'a';"),
    ];
    let (tree, mut reader) = fixture(&two);
    let (second, stats) =
        build_import_map(tree, Some(&first), &BuildOptions::default(), &mut reader).unwrap();
    assert!(!stats.incremental);
    assert_eq!(stats.full_reason, Some("resolution inputs changed"));
    assert!(importers(&second, "src/a.ts").is_empty());
}

#[test]
fn unparseable_files_yield_no_edges_instead_of_failing() {
    let map = build(&[
        ("a.py", "def broken(:\n    import os\n"),
        ("b.ts", "import {{{ from"),
        ("c.ts", "export const c = 1;"),
    ]);
    assert_eq!(map.files.len(), 3);
}

#[test]
fn naming_siblings_are_tests_without_an_import() {
    let map = build(&[
        ("src/util.ts", "export const u = 1;"),
        ("src/util.test.ts", "// no import"),
        ("pkg/mod.py", "x = 1"),
        ("pkg/tests/test_mod.py", "pass"),
    ]);
    assert_eq!(tests_of(&map, "src/util.ts"), vec!["src/util.test.ts"]);
    assert_eq!(tests_of(&map, "pkg/mod.py"), vec!["pkg/tests/test_mod.py"]);
}

#[test]
fn tsconfig_extends_fan_out_and_cycles_are_loaded_once_and_terminate() {
    use std::collections::HashMap;
    // Five levels, each extending the next level eight times, would cost 8^5
    // loads without memoisation; a and b extend each other.
    let mut configs: HashMap<String, Vec<u8>> = HashMap::new();
    for level in 0..5 {
        let next = format!("\"./l{}.json\"", level + 1);
        let list = vec![next; 8].join(", ");
        configs.insert(
            format!("l{level}.json"),
            format!("{{ \"extends\": [{list}] }}").into_bytes(),
        );
    }
    configs.insert(
        "l5.json".into(),
        b"{ \"compilerOptions\": { \"baseUrl\": \".\" } }".to_vec(),
    );
    configs.insert("a.json".into(), b"{ \"extends\": \"./b.json\" }".to_vec());
    configs.insert("b.json".into(), b"{ \"extends\": \"./a.json\" }".to_vec());
    let mut loader = super::TsConfigLoader::new(&configs);
    let config = loader.load("l0.json").expect("loads");
    assert_eq!(config.base_url.as_deref(), Some(""));
    assert!(loader.load("a.json").is_some());
    assert!(loader.load("b.json").is_some());
    assert!(
        loader.loads <= 8,
        "each config is loaded once: {}",
        loader.loads
    );

    // Entries beyond the per-file cap are ignored, not loaded.
    let mut many: HashMap<String, Vec<u8>> = HashMap::new();
    let parents: Vec<String> = (0..100)
        .map(|index| format!("\"./p{index}.json\""))
        .collect();
    many.insert(
        "root.json".into(),
        format!("{{ \"extends\": [{}] }}", parents.join(",")).into_bytes(),
    );
    for index in 0..100 {
        many.insert(format!("p{index}.json"), b"{}".to_vec());
    }
    let mut loader = super::TsConfigLoader::new(&many);
    loader.load("root.json");
    assert!(loader.loads <= 1 + super::MAX_EXTENDS_PER_FILE);
}

#[test]
fn deeply_nested_sources_are_skipped_and_do_not_stop_the_build() {
    let deep = format!(
        "import {{ a }} from './a';\nexport const x = {}0{};",
        "[".repeat(200_000),
        "]".repeat(200_000)
    );
    assert!(super::extract_refs("deep.ts", super::Lang::TypeScript, deep.as_bytes()).is_empty());
    let deep_python = format!(
        "import os\nx = {}1{}\n",
        "(".repeat(100_000),
        ")".repeat(100_000)
    );
    assert!(super::extract_refs("deep.py", super::Lang::Python, deep_python.as_bytes()).is_empty());
    let map = build(&[
        ("src/deep.ts", deep.as_str()),
        ("src/a.ts", "export const a = 1;"),
        ("src/b.ts", "import { a } from './a';"),
    ]);
    assert_eq!(importers(&map, "src/a.ts"), vec!["src/b.ts"]);
    // Nesting well within the limit still parses.
    let ok = format!(
        "import {{ a }} from './a';\nexport const y = {}0{};",
        "[".repeat(100),
        "]".repeat(100)
    );
    assert_eq!(
        super::extract_refs("ok.ts", super::Lang::TypeScript, ok.as_bytes()).len(),
        1
    );
}

#[test]
fn oversized_specifiers_are_dropped_and_package_lookup_tests_only_real_names() {
    let long = "a/".repeat(200_000);
    let source = format!("import x from '{long}';\nimport y from '@acme/core';");
    let refs = super::extract_refs("src/p.ts", super::Lang::TypeScript, source.as_bytes());
    assert_eq!(refs.len(), 1);
    assert_eq!(refs[0].spec, "@acme/core");
    let map = build(&[
        (
            "packages/core/package.json",
            "{ \"name\": \"@acme/core\", \"main\": \"./src/index.ts\" }",
        ),
        ("packages/core/src/index.ts", "export const core = 1;"),
        ("src/p.ts", source.as_str()),
    ]);
    assert_eq!(
        importers(&map, "packages/core/src/index.ts"),
        vec!["src/p.ts"]
    );
}

#[test]
fn a_barrel_with_a_type_only_and_a_value_re_export_stays_transparent() {
    let map = build(&[
        (
            "pkg/menu/Menu.tsx",
            "export const Menu = 1;\nexport type MenuProps = {};",
        ),
        (
            "pkg/menu/index.ts",
            "export type { MenuProps } from './Menu';\nexport { Menu } from './Menu';",
        ),
        ("pkg/public.ts", "export * from './menu';"),
        ("pkg/index.ts", "export * from './public';"),
        ("app/View.tsx", "import { Menu } from '../pkg';"),
    ]);
    let found = importers(&map, "pkg/menu/Menu.tsx");
    assert!(found.contains(&"app/View.tsx".to_string()), "{found:?}");
}

fn oid_of(content: &str) -> [u8; 20] {
    let mut oid = [0_u8; 20];
    oid.copy_from_slice(&blake3::hash(content.as_bytes()).as_bytes()[..20]);
    oid
}

/// Edges as `(path, spec, kind, target paths)`, so maps with different file
/// numbering compare equal.
fn edges(map: &ImportMap) -> Vec<(String, String, String, Vec<String>)> {
    let mut found = Vec::new();
    for file in &map.files {
        for reference in &file.refs {
            let mut targets: Vec<String> = reference
                .targets
                .iter()
                .map(|target| map.files[*target as usize].path.clone())
                .collect();
            targets.sort();
            found.push((
                file.path.clone(),
                reference.spec.clone(),
                format!("{:?}", reference.kind),
                targets,
            ));
        }
    }
    found.sort();
    found
}

#[test]
fn an_overlay_equals_a_full_build_of_the_later_tree() {
    let before = [
        ("src/a.ts", "export const a = 1;"),
        (
            "src/b.ts",
            "import { a } from './a';\nimport { z } from './z';",
        ),
        ("src/c.ts", "import { q } from './dir';"),
        ("src/dir/q.ts", "export const q = 1;"),
        ("src/d.test.ts", "import { a } from './a';"),
        ("py/m.py", "from pkg import helper\n"),
        ("py/pkg/__init__.py", ""),
        ("README.md", "see `src/a.ts`"),
    ];
    let after = [
        // modified
        ("src/a.ts", "export const a = 2;"),
        // z is added: b's earlier unresolved import now resolves
        (
            "src/b.ts",
            "import { a } from './a';\nimport { z } from './z';",
        ),
        ("src/z.ts", "export const z = 1;"),
        // dir/index.ts is added and shadows nothing but is now importable
        ("src/c.ts", "import { q } from './dir';"),
        ("src/dir/q.ts", "export const q = 1;"),
        ("src/dir/index.ts", "export * from './q';"),
        // d.test.ts deleted; e.test.ts added
        ("src/e.test.ts", "import { a } from './a';"),
        ("py/m.py", "from pkg import helper\n"),
        ("py/pkg/__init__.py", ""),
        ("py/pkg/helper.py", "x = 1\n"),
        ("README.md", "see `src/a.ts` and `src/z.ts`"),
    ];
    let previous = build(&before);
    let expected = build(&after);

    let mut blobs = HashMap::new();
    for (_, content) in after {
        blobs.insert(oid_of(content), content.as_bytes().to_vec());
    }
    let mut reader = Fixture { blobs, served: 0 };
    let changes = vec![
        TreeChange::Upsert {
            path: "src/a.ts".into(),
            oid: oid_of("export const a = 2;"),
            size: 1,
        },
        TreeChange::Upsert {
            path: "src/z.ts".into(),
            oid: oid_of("export const z = 1;"),
            size: 1,
        },
        TreeChange::Upsert {
            path: "src/dir/index.ts".into(),
            oid: oid_of("export * from './q';"),
            size: 1,
        },
        TreeChange::Delete {
            path: "src/d.test.ts".into(),
        },
        TreeChange::Upsert {
            path: "src/e.test.ts".into(),
            oid: oid_of("import { a } from './a';"),
            size: 1,
        },
        TreeChange::Upsert {
            path: "py/pkg/helper.py".into(),
            oid: oid_of("x = 1\n"),
            size: 1,
        },
        TreeChange::Upsert {
            path: "README.md".into(),
            oid: oid_of("see `src/a.ts` and `src/z.ts`"),
            size: 1,
        },
    ];
    let (patched, stats) = overlay_import_map(
        previous,
        changes,
        &HashMap::new(),
        &BuildOptions::default(),
        &mut reader,
    )
    .unwrap();
    assert_eq!(stats.files_reparsed, 6, "{stats:?}");
    assert_eq!(stats.added, 4);
    assert_eq!(stats.deleted, 1);
    assert_eq!(
        patched.files.iter().map(|f| &f.path).collect::<Vec<_>>(),
        expected.files.iter().map(|f| &f.path).collect::<Vec<_>>()
    );
    assert_eq!(edges(&patched), edges(&expected));
    assert_eq!(
        tests_of(&patched, "src/a.ts"),
        tests_of(&expected, "src/a.ts")
    );
}

#[test]
fn an_overlay_extracts_on_the_large_stack_and_skips_oversized_blobs() {
    // A single changed file used to be parsed on the calling thread. Run the
    // overlay on a thread with a small stack and feed it deep nesting.
    let deep = format!("{}1{}", "(".repeat(50_000), ")".repeat(50_000));
    let mut blobs = HashMap::new();
    blobs.insert(oid_of(&deep), deep.as_bytes().to_vec());
    let handle = std::thread::Builder::new()
        .stack_size(256 * 1024)
        .spawn(move || {
            let mut reader = Fixture { blobs, served: 0 };
            let previous = build(&[("src/a.ts", "export const a = 1;")]);
            let changes = vec![
                TreeChange::Upsert {
                    path: "src/a.ts".into(),
                    oid: oid_of(&deep),
                    size: deep.len() as u64,
                },
                TreeChange::Upsert {
                    path: "src/big.ts".into(),
                    oid: [9; 20],
                    size: MAX_PARSE_BYTES + 1,
                },
            ];
            let result = overlay_import_map(
                previous,
                changes,
                &HashMap::new(),
                &BuildOptions::default(),
                &mut reader,
            );
            (result.is_ok(), reader.served)
        })
        .unwrap();
    let (ok, served) = handle.join().expect("no stack overflow");
    assert!(ok);
    assert_eq!(served, 1, "the oversized blob is never requested");
}

fn data_edges_of(map: &ImportMap, path: &str) -> Vec<(String, String)> {
    let mut found: Vec<(String, String)> = map
        .files
        .iter()
        .filter(|file| file.path == path)
        .flat_map(|file| &file.refs)
        .filter(|reference| reference.kind == EdgeKind::DataRef)
        .flat_map(|reference| {
            reference.targets.iter().map(|target| {
                (
                    reference.spec.clone(),
                    map.files[*target as usize].path.clone(),
                )
            })
        })
        .collect();
    found.sort();
    found
}

#[test]
fn json_imports_and_data_path_literals_are_edges_to_tracked_files() {
    let map = build(&[
        ("config/budgets.json", "{}"),
        ("config/quality/baseline.json", "{}"),
        ("src/data/table.json", "{}"),
        ("src/data/other.yaml", "a: 1"),
        ("py/pkg/rules.json", "{}"),
        (
            "src/imports.ts",
            "import budgets from '../config/budgets.json' with { type: 'json' };\nexport default budgets;",
        ),
        (
            "src/requires.cjs",
            "const t = require('./data/table.json');\nmodule.exports = t;",
        ),
        (
            "scripts/reads.test.mjs",
            "import fs from 'node:fs';\nconst a = JSON.parse(fs.readFileSync('config/quality/baseline.json', 'utf8'));\nconst b = new URL('../src/data/other.yaml', import.meta.url);\nconst c = `config/budgets.json`;\n",
        ),
        (
            "py/pkg/loader.py",
            "from pathlib import Path\nRULES = Path(__file__).parent / 'rules.json'\nOTHER = open('config/budgets.json')\n",
        ),
    ]);
    // `import ... from './x.json'` and `require('./x.json')` resolve as imports.
    assert_eq!(
        importers(&map, "config/budgets.json"),
        vec!["py/pkg/loader.py", "src/imports.ts"]
    );
    assert!(importers(&map, "src/data/table.json").contains(&"src/requires.cjs".to_string()));
    // String literals resolve from the repository root or beside the file.
    assert_eq!(
        data_edges_of(&map, "scripts/reads.test.mjs"),
        vec![
            (
                "../src/data/other.yaml".into(),
                "src/data/other.yaml".into()
            ),
            ("config/budgets.json".into(), "config/budgets.json".into()),
            (
                "config/quality/baseline.json".into(),
                "config/quality/baseline.json".into()
            ),
        ]
    );
    assert_eq!(
        data_edges_of(&map, "py/pkg/loader.py"),
        vec![
            ("config/budgets.json".into(), "config/budgets.json".into()),
            ("rules.json".into(), "py/pkg/rules.json".into()),
        ]
    );
    // The reading test is a direct hit of the data file; tests of the code
    // that reads it are two hops away.
    let related = map.query().related("config/quality/baseline.json");
    let hit = related
        .tests
        .iter()
        .find(|hit| hit.path == "scripts/reads.test.mjs")
        .expect("the reading test");
    assert_eq!(hit.reason, "data");
    // A JSON import is an import edge, not a duplicate data edge.
    assert!(data_edges_of(&map, "src/imports.ts").is_empty());
}

#[test]
fn data_path_literals_that_do_not_resolve_to_a_tracked_file_make_no_edge() {
    let map = build(&[
        ("config/real.json", "{}"),
        (
            "src/a.ts",
            "const x = ['config/missing.json', 'https://x.test/config/real.json', 'config/*.json', `config/${name}.json`, '/etc/real.json', 'real.json', 'notes.md'];\n",
        ),
        (
            "src/b.py",
            "x = 'config/missing.json'\ny = 'real.json'\nz = f'config/{n}.json'\n",
        ),
    ]);
    assert!(data_edges_of(&map, "src/a.ts").is_empty());
    assert!(data_edges_of(&map, "src/b.py").is_empty());
    // An unresolved data path is not an "unresolved local reference".
    assert_eq!(map.unresolved_local_count(), 0);
}

#[test]
fn a_hub_reading_a_data_file_reaches_its_importers_tests_by_two_hops() {
    let map = build(&[
        ("config/x.json", "{}"),
        (
            "src/hub.ts",
            "import fs from 'fs';\nfs.readFileSync('config/x.json');\nexport const hub = 1;",
        ),
        ("src/hub.test.ts", "import { hub } from './hub';"),
        ("src/user.test.ts", "import { hub } from './hub';"),
    ]);
    let related = map.query().related("config/x.json");
    assert_eq!(
        related
            .importers
            .iter()
            .map(|h| h.reason.as_str())
            .collect::<Vec<_>>(),
        vec!["data"]
    );
    let tests: Vec<(&str, &str)> = related
        .tests
        .iter()
        .map(|h| (h.path.as_str(), h.reason.as_str()))
        .collect();
    assert_eq!(
        tests,
        vec![
            ("src/hub.test.ts", "two_hop"),
            ("src/user.test.ts", "two_hop")
        ]
    );
    assert!(related.tests.iter().all(|hit| hit.reached == "data_2hop"));
    assert_eq!(related.importers[0].reached, "data");
}

#[test]
fn an_overlay_adding_a_data_file_resolves_the_literals_that_name_it() {
    let before = [
        ("src/reader.test.ts", "readFileSync('config/late.json');"),
        ("README.md", "x"),
    ];
    let after = [
        ("src/reader.test.ts", "readFileSync('config/late.json');"),
        ("config/late.json", "{}"),
        ("README.md", "x"),
    ];
    let previous = build(&before);
    assert!(data_edges_of(&previous, "src/reader.test.ts").is_empty());
    let expected = build(&after);
    let mut reader = Fixture {
        blobs: HashMap::from([(oid_of("{}"), b"{}".to_vec())]),
        served: 0,
    };
    let (patched, _) = overlay_import_map(
        previous,
        vec![TreeChange::Upsert {
            path: "config/late.json".into(),
            oid: oid_of("{}"),
            size: 2,
        }],
        &HashMap::new(),
        &BuildOptions::default(),
        &mut reader,
    )
    .unwrap();
    assert_eq!(edges(&patched), edges(&expected));
    assert_eq!(
        data_edges_of(&patched, "src/reader.test.ts"),
        vec![("config/late.json".into(), "config/late.json".into())]
    );
}

#[test]
fn import_reached_tests_come_before_data_readers_and_win_a_tie() {
    let map = build(&[
        ("config/x.json", "{}"),
        // Reads the data and is imported by tests: they reach it by two hops.
        (
            "src/reader.ts",
            "readFileSync('config/x.json');\nexport const r = 1;",
        ),
        ("src/aa.test.ts", "readFileSync('config/x.json');"),
        ("src/mm.test.ts", "import { r } from './reader';"),
        (
            "pkg/cfg.ts",
            "import x from '../config/x.json';\nexport default x;",
        ),
        ("pkg/cfg.test.ts", "import c from './cfg';"),
        // Reads the data itself and imports the reader: credited to imports.
        (
            "src/zz.test.ts",
            "import { r } from './reader';\nimport x from '../config/x.json';",
        ),
    ]);
    let related = map.query().related("config/x.json");
    let order: Vec<(&str, &str)> = related
        .tests
        .iter()
        .map(|hit| (hit.path.as_str(), hit.reached.as_str()))
        .collect();
    assert_eq!(
        order,
        vec![
            ("src/zz.test.ts", "import"),
            ("pkg/cfg.test.ts", "import"),
            ("src/aa.test.ts", "data"),
            ("src/mm.test.ts", "data_2hop"),
        ]
    );
}

#[test]
fn a_test_is_found_through_a_chain_of_importers_of_any_length() {
    // leaf <- a <- b <- c <- d <- chain.test: four importers deep, the way a
    // runner's "related" selection follows imports.
    let map = build(&[
        ("src/leaf.ts", "export const leaf = 1;"),
        (
            "src/a.ts",
            "import { leaf } from './leaf';\nexport const a = leaf;",
        ),
        ("src/b.ts", "import { a } from './a';\nexport const b = a;"),
        ("src/c.ts", "import { b } from './b';\nexport const c = b;"),
        ("src/d.ts", "import { c } from './c';\nexport const d = c;"),
        ("src/near.test.ts", "import { a } from './a';"),
        ("src/chain.test.ts", "import { d } from './d';"),
        ("src/unrelated.ts", "export const other = 1;"),
        (
            "src/unrelated.test.ts",
            "import { other } from './unrelated';",
        ),
    ]);
    let related = map.query().related("src/leaf.ts");
    let tests: Vec<(&str, &str)> = related
        .tests
        .iter()
        .map(|hit| (hit.path.as_str(), hit.reason.as_str()))
        .collect();
    assert_eq!(
        tests,
        vec![
            ("src/near.test.ts", "two_hop"),
            ("src/chain.test.ts", "transitive")
        ]
    );
    assert!(related.tests.iter().all(|hit| hit.reached == "import"));
}

#[test]
fn an_import_cycle_does_not_stop_the_transitive_walk() {
    let map = build(&[
        ("src/leaf.ts", "export const leaf = 1;"),
        (
            "src/a.ts",
            "import { b } from './b';\nimport { leaf } from './leaf';\nexport const a = leaf;",
        ),
        ("src/b.ts", "import { a } from './a';\nexport const b = a;"),
        ("src/c.ts", "import { b } from './b';\nexport const c = b;"),
        ("src/c.test.ts", "import { c } from './c';"),
    ]);
    assert_eq!(tests_of(&map, "src/leaf.ts"), vec!["src/c.test.ts"]);
}

#[test]
fn python_tests_stay_at_two_hops() {
    let map = build(&[
        ("pkg/leaf.py", "VALUE = 1\n"),
        ("pkg/mid.py", "from pkg.leaf import VALUE\n"),
        ("pkg/top.py", "from pkg.mid import VALUE\n"),
        ("tests/test_mid.py", "from pkg.mid import VALUE\n"),
        ("tests/test_top.py", "from pkg.top import VALUE\n"),
    ]);
    assert_eq!(tests_of(&map, "pkg/leaf.py"), vec!["tests/test_mid.py"]);
}
