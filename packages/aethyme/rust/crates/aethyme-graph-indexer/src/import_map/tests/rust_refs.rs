//! Paths in code, dependency renames, unresolved-local references, stack
//! safety, and PHP class names in code.

use std::collections::BTreeSet;

use super::*;

fn reaches(map: &ImportMap, path: &str) -> BTreeSet<String> {
    let file = &map.files[map.file_index(path).expect("file in the map")];
    file.refs
        .iter()
        .flat_map(|reference| reference.targets.iter())
        .map(|target| map.files[*target as usize].path.clone())
        .collect()
}

fn flagged(map: &ImportMap, path: &str) -> Vec<String> {
    let file = &map.files[map.file_index(path).expect("file in the map")];
    file.refs
        .iter()
        .filter(|reference| reference.names.iter().any(|name| name == UNRESOLVED_LOCAL))
        .map(|reference| reference.spec.clone())
        .collect()
}

fn set(paths: &[&str]) -> BTreeSet<String> {
    paths.iter().map(|path| (*path).to_string()).collect()
}

const APP: &str = "[package]\nname = \"app\"\n\n[dependencies]\nserde = \"1\"\n\
    renamed = { package = \"my-core\", path = \"../core\" }\n\
    shared = { workspace = true }\n";
const ROOT: &str = "[workspace]\nmembers = [\"crates/*\"]\n\n[workspace.dependencies]\n\
    shared = { package = \"my-util\", path = \"crates/util\" }\n";

fn tree(lib: &str) -> ImportMap {
    build(&[
        ("Cargo.toml", ROOT),
        ("crates/app/Cargo.toml", APP),
        ("crates/core/Cargo.toml", "[package]\nname = \"my-core\"\n"),
        ("crates/util/Cargo.toml", "[package]\nname = \"my-util\"\n"),
        ("crates/app/src/lib.rs", lib),
        ("crates/app/src/beta.rs", "pub fn val() {}\n"),
        ("crates/app/src/shared.rs", "pub fn val() {}\n"),
        ("crates/core/src/lib.rs", "pub mod engine;\n"),
        ("crates/core/src/engine.rs", "pub fn run() {}\n"),
        ("crates/util/src/lib.rs", "pub fn u() {}\n"),
    ])
}

#[test]
fn paths_in_code_types_and_macros_are_references() {
    let map = tree(
        "mod beta;\nfn f() { crate::beta::val(); }\n\
         struct S { e: renamed::engine::Eng }\n\
         fn g() { println!(\"{}\", crate::beta::val()); }\n",
    );
    assert_eq!(
        reaches(&map, "crates/app/src/lib.rs"),
        set(&["crates/app/src/beta.rs", "crates/core/src/engine.rs"])
    );
    // A path that stops at an item of the root file names that file itself.
    let own = tree("fn f() { let _ = crate::beta::val(); }\n");
    assert!(reaches(&own, "crates/app/src/lib.rs").is_empty());
}

#[test]
fn dependency_renames_and_workspace_entries_resolve_to_workspace_crates() {
    let map = tree("use renamed::engine::Eng;\nuse shared::u;\nuse serde::Serialize;\n");
    assert_eq!(
        reaches(&map, "crates/app/src/lib.rs"),
        set(&["crates/core/src/engine.rs", "crates/util/src/lib.rs"])
    );
    assert!(flagged(&map, "crates/app/src/lib.rs").is_empty());
}

#[test]
fn extern_crate_aliases_resolve_and_are_recorded() {
    let map =
        tree("extern crate my_core as engine_crate;\nfn f() { engine_crate::engine::run(); }\n");
    assert_eq!(
        reaches(&map, "crates/app/src/lib.rs"),
        set(&["crates/core/src/engine.rs", "crates/core/src/lib.rs"])
    );
}

#[test]
fn a_path_root_nothing_declares_is_unresolved_local() {
    let map = tree(
        "use mystery::Thing;\nuse std::fmt;\nuse serde::Serialize;\nmod ghost;\n\
         #[path = \"../../../outside.rs\"]\nmod far;\ninclude!(\"../../gen.rs\");\n",
    );
    let mut found = flagged(&map, "crates/app/src/lib.rs");
    found.sort();
    assert_eq!(
        found,
        vec![
            "include ../../gen.rs",
            "mod far",
            "mod ghost",
            "mystery::Thing"
        ]
    );
}

#[test]
fn an_include_that_cannot_be_followed_makes_the_file_incomplete() {
    let source = "include!(concat!(env!(\"OUT_DIR\"), \"/x.rs\"));\n";
    let (_, incomplete) = extract_refs_checked("a.rs", Lang::Rust, source.as_bytes());
    assert!(incomplete);
    let (_, fine) = extract_refs_checked("a.rs", Lang::Rust, b"use a::b;\n");
    assert!(!fine);
}

#[test]
fn deeply_nested_rust_is_read_without_overflowing_the_stack() {
    let nested = format!("fn f() {}{}\n", "{ ".repeat(200), "} ".repeat(200));
    let source = format!("use crate::a::b;\n{nested}");
    let refs = std::thread::Builder::new()
        .stack_size(1 << 20)
        .spawn(move || extract_refs("a.rs", Lang::Rust, source.as_bytes()))
        .unwrap()
        .join()
        .unwrap();
    assert!(refs.iter().any(|reference| reference.spec == "crate::a::b"));
    let too_deep = format!("fn f() {}{}\n", "{ ".repeat(5000), "} ".repeat(5000));
    let (_, incomplete) = extract_refs_checked("a.rs", Lang::Rust, too_deep.as_bytes());
    assert!(incomplete);
}

const COMPOSER: &str = "{\"autoload\": {\"psr-4\": {\"App\\\\\": \"src/\"}}}";
const PAGE: &str = "<?php\nnamespace App\\Web;\n\
    use App\\Models\\User as Person;\nuse function App\\helpers\\boot;\n\
    class Page extends Base implements \\App\\Contracts\\Renderable {\n\
        public function show(Person $p, ?Config $c): Result {\n\
            try { $x = new Widget(); Util::run(); if ($p instanceof Person) {} }\n\
            catch (Problem | \\App\\Errors\\Other $e) {}\n\
        }\n}\n";

fn php_tree(page: &str) -> ImportMap {
    build(&[
        ("composer.json", COMPOSER),
        ("src/Web/Page.php", page),
        ("src/Web/Base.php", "<?php\n"),
        ("src/Web/Config.php", "<?php\n"),
        ("src/Web/Result.php", "<?php\n"),
        ("src/Web/Widget.php", "<?php\n"),
        ("src/Web/Util.php", "<?php\n"),
        ("src/Web/Problem.php", "<?php\n"),
        ("src/Models/User.php", "<?php\n"),
        ("src/Contracts/Renderable.php", "<?php\n"),
        ("src/Errors/Other.php", "<?php\n"),
    ])
}

#[test]
fn php_class_names_in_code_resolve_through_namespace_aliases_and_psr4() {
    let map = php_tree(PAGE);
    assert_eq!(
        reaches(&map, "src/Web/Page.php"),
        set(&[
            "src/Contracts/Renderable.php",
            "src/Errors/Other.php",
            "src/Models/User.php",
            "src/Web/Base.php",
            "src/Web/Config.php",
            "src/Web/Problem.php",
            "src/Web/Result.php",
            "src/Web/Util.php",
            "src/Web/Widget.php",
        ])
    );
    // `use function` is recorded; no file defines it, so it is unresolved.
    assert_eq!(
        flagged(&map, "src/Web/Page.php"),
        vec!["App\\helpers\\boot"]
    );
}

#[test]
fn php_dynamic_includes_and_variable_classes_make_the_file_incomplete() {
    for source in [
        "<?php\nrequire $path;\n",
        "<?php\nrequire __DIR__ . \"/{$name}.php\";\n",
        "<?php\n$o = new $class();\n",
    ] {
        let (_, incomplete) = extract_refs_checked("a.php", Lang::Php, source.as_bytes());
        assert!(incomplete, "{source}");
    }
    let (_, fine) =
        extract_refs_checked("a.php", Lang::Php, b"<?php\nrequire __DIR__ . '/a.php';\n");
    assert!(!fine);
}

fn signature(manifest: &str) -> Option<String> {
    manifest_signature("crates/app/Cargo.toml", manifest.as_bytes())
}

#[test]
fn manifest_signatures_are_parsed_values_not_text() {
    let base = "[package]\nname = \"app\"\nversion = \"1.0.0\"\n";
    // Version, comments and dependencies are not resolution inputs.
    let bumped =
        "# note\n[package]\nname = \"app\"\nversion = \"2.0.0\"\n\n[dependencies]\nx = \"1\"\n";
    assert_eq!(signature(base), signature(bumped));
    // A quoted `]` and a header-looking string inside a value hide nothing.
    let quoted = "[package]\nname = \"app\"\n[workspace]\nmembers = [\"a]b\", \"c\"]\n[lib]\npath = \"src/a.rs\"\n";
    let moved = "[package]\nname = \"app\"\n[workspace]\nmembers = [\"a]b\", \"c\"]\n[lib]\npath = \"src/b.rs\"\n";
    assert_ne!(signature(quoted), signature(moved));
    let other_members = quoted.replace("\"c\"", "\"d\"");
    assert_ne!(signature(quoted), signature(&other_members));
    let described =
        "[package]\nname = \"app\"\ndescription = \"\"\"\n[lib]\npath = 'x.rs'\n\"\"\"\n";
    let reworded =
        "[package]\nname = \"app\"\ndescription = \"\"\"\n[lib]\npath = 'y.rs'\n\"\"\"\n";
    assert_eq!(signature(described), signature(reworded));
    // Renames and members are inputs; an unparseable file has no signature.
    assert_ne!(
        signature("[package]\nname = \"a\"\n[dependencies]\nx = { package = \"p\" }\n"),
        signature("[package]\nname = \"a\"\n[dependencies]\nx = { package = \"q\" }\n")
    );
    assert_eq!(signature("[package\nname = 1"), None);
    assert_eq!(manifest_signature("composer.json", b"{not json"), None);
}

#[test]
fn a_path_only_inside_a_macro_argument_is_still_a_reference() {
    let map = tree("fn g() { let _ = vec![renamed::engine::run()]; }\n");
    assert_eq!(
        reaches(&map, "crates/app/src/lib.rs"),
        set(&["crates/core/src/engine.rs"])
    );
}

fn depth_incomplete(source: &str, bound: usize) -> bool {
    use super::super::{DROPPED_LONG_SPEC, rust_extract::extract_to_depth};
    DROPPED_LONG_SPEC.with(|dropped| dropped.set(false));
    extract_to_depth(source, bound);
    DROPPED_LONG_SPEC.with(|dropped| dropped.replace(false))
}

#[test]
fn a_node_past_the_depth_bound_marks_the_file_incomplete() {
    let nested = format!("fn f() {}{}\n", "{ ".repeat(40), "} ".repeat(40));
    assert!(depth_incomplete(&nested, 8));
    assert!(!depth_incomplete(&nested, 200));
}

#[test]
fn a_long_php_include_concatenation_does_not_overflow_the_stack() {
    let chain = vec!["'a'"; 20000].join(" . ");
    let source = format!("<?php\nrequire __DIR__ . {chain};\n");
    let refs = std::thread::Builder::new()
        .stack_size(1 << 20)
        .spawn(move || extract_refs("a.php", Lang::Php, source.as_bytes()))
        .unwrap()
        .join()
        .unwrap();
    assert!(refs.len() <= 1);
}

#[test]
fn a_leading_double_colon_skips_local_modules_and_reaches_the_dependency() {
    // `mod shared;` is a local module named like the workspace dependency.
    let map = tree("mod shared;\nuse ::shared::u;\nuse shared::val;\nfn f() { ::shared::u(); }\n");
    let lib = "crates/app/src/lib.rs";
    assert!(reaches(&map, lib).contains("crates/util/src/lib.rs"));
    let krate = tree("mod shared;\nextern crate shared;\nfn g() { vec![::shared::u()]; }\n");
    assert!(reaches(&krate, lib).contains("crates/util/src/lib.rs"));
    // Only the plain `use shared::val` may name the local module.
    let local = tree("mod shared;\nuse shared::val;\n");
    assert!(!reaches(&local, lib).contains("crates/util/src/lib.rs"));
    // `::name` with no such dependency is unresolved, even beside `mod name;`.
    let unknown = tree("mod beta;\nuse ::beta::val;\nfn f() { ::beta::val(); }\n");
    assert!(flagged(&unknown, lib).contains(&"::beta::val".to_string()));
}

/// Whether `lib` makes `crates/app/src/lib.rs` hold a reference to `spec`.
fn names_ref(lib: &str, spec: &str) -> bool {
    let map = tree(lib);
    let file = &map.files[map.file_index("crates/app/src/lib.rs").unwrap()];
    file.refs.iter().any(|reference| reference.spec == spec)
}

#[test]
fn a_derive_path_is_a_reference() {
    assert!(names_ref(
        "#[derive(crate::Foo)]\nstruct A;\n",
        "crate::Foo"
    ));
}

#[test]
fn a_serde_string_path_is_a_reference() {
    assert!(names_ref(
        "#[serde(with = \"crate::x\")]\nstruct A;\n",
        "crate::x"
    ));
}

#[test]
fn a_custom_attribute_path_and_argument_are_references() {
    assert!(names_ref("#[crate::marker]\nstruct A;\n", "crate::marker"));
    assert!(names_ref("#[my_attr(crate::y)]\nstruct A;\n", "crate::y"));
    // An unknown root in an attribute is unresolved-local, so never Clean.
    let map = tree("#[my_attr(mystery::y)]\nstruct A;\n");
    assert_eq!(flagged(&map, "crates/app/src/lib.rs"), vec!["mystery::y"]);
}

#[test]
fn tool_and_builtin_attributes_name_no_import() {
    let lib = "#[allow(clippy::too_many_arguments)]\n#[cfg(feature = \"a::b\")]\n\
        #[rustfmt::skip]\n#[derive(Debug, Clone)]\n#[doc = \"see crate::x\"]\n\
        #[deprecated(note = \"use crate::y\")]\n#[repr(C)]\nstruct A;\n";
    let map = tree(lib);
    let file = &map.files[map.file_index("crates/app/src/lib.rs").unwrap()];
    assert!(file.refs.is_empty(), "{:?}", file.refs);
}

fn php_incomplete(body: &str) -> bool {
    let source = format!("<?php\n{body}\n");
    extract_refs_checked("a.php", Lang::Php, source.as_bytes()).1
}

#[test]
fn php_dynamic_scopes_make_the_file_incomplete() {
    for body in [
        "$c::f();",
        "(get())::f();",
        "$c::K;",
        "(get())::K;",
        "$o::$p;",
        "$a instanceof $b;",
        "$a instanceof (get());",
    ] {
        assert!(php_incomplete(body), "{body}");
    }
}

#[test]
fn php_named_scopes_stay_complete() {
    for body in [
        "A::f();",
        "self::f();",
        "static::K;",
        "parent::f();",
        "\\N\\A::$p;",
        "$a instanceof A;",
        "$a instanceof \\N\\A;",
        "class_exists('A\\\\B');",
        "is_a($o, 'A');",
        "call_user_func([$this, 'm']);",
        "call_user_func('strlen', 'x');",
        "new \\ReflectionClass('A\\\\B');",
    ] {
        assert!(!php_incomplete(body), "{body}");
    }
}

#[test]
fn php_class_strings_that_are_not_literals_make_the_file_incomplete() {
    for body in [
        "class_exists($x);",
        "is_subclass_of($o, $parent);",
        "is_a($o, \"A{$n}\");",
        "call_user_func($cb);",
        "call_user_func_array([$obj, 'm'], []);",
        "new ReflectionClass($x);",
    ] {
        assert!(php_incomplete(body), "{body}");
    }
}

#[test]
fn php_literal_class_strings_are_references_to_resolve() {
    let map = php_tree(
        "<?php\nnamespace App\\Web;\nclass_exists('App\\\\Models\\\\User');\n\
         is_subclass_of($o, '\\\\App\\\\Contracts\\\\Renderable');\n\
         is_a($o, 'App\\\\Errors\\\\Other');\n\
         call_user_func('App\\\\Web\\\\Util::run');\n\
         call_user_func_array(['App\\\\Web\\\\Config', 'm'], []);\n\
         $r = new \\ReflectionClass('App\\\\Web\\\\Base');\n",
    );
    assert_eq!(
        reaches(&map, "src/Web/Page.php"),
        set(&[
            "src/Contracts/Renderable.php",
            "src/Errors/Other.php",
            "src/Models/User.php",
            "src/Web/Base.php",
            "src/Web/Config.php",
            "src/Web/Util.php",
        ])
    );
}
