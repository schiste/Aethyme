//! Rust and PHP references: module trees, workspace crates, PSR-4, includes.

use std::collections::BTreeSet;

use super::*;

/// The files `path` reaches, sorted.
fn reaches(map: &ImportMap, path: &str) -> BTreeSet<String> {
    let file = &map.files[map.file_index(path).expect("file in the map")];
    file.refs
        .iter()
        .flat_map(|reference| reference.targets.iter())
        .map(|target| map.files[*target as usize].path.clone())
        .collect()
}

fn set(paths: &[&str]) -> BTreeSet<String> {
    paths.iter().map(|path| (*path).to_string()).collect()
}

const WORKSPACE: &str = "[workspace]\nmembers = [\"crates/*\"]\n";
const APP_TOML: &str = "[package]\nname = \"my-app\"\n\n[dependencies]\nserde = \"1\"\n";
const CORE_TOML: &str = "[package]\nname = \"my-core\"\n";

fn rust_tree() -> ImportMap {
    build(&[
        ("Cargo.toml", WORKSPACE),
        ("crates/app/Cargo.toml", APP_TOML),
        ("crates/core/Cargo.toml", CORE_TOML),
        (
            "crates/app/src/lib.rs",
            "mod alpha;\nmod beta;\n#[path = \"custom/gamma_impl.rs\"]\nmod gamma;\n\
             mod inline {\n    mod deep;\n}\n\
             use serde::Serialize;\nuse my_core::engine::Engine;\n\
             use crate::{alpha::sub::S, beta::{self, leaf::L}};\n\
             // use crate::missing::Gone;\n",
        ),
        (
            "crates/app/src/alpha.rs",
            "mod sub;\nuse super::beta::Thing;\nuse crate::gamma::G;\nuse self::sub::S;\n",
        ),
        ("crates/app/src/alpha/sub.rs", "pub struct S;\n"),
        (
            "crates/app/src/beta/mod.rs",
            "pub mod leaf;\nuse super::alpha;\n",
        ),
        ("crates/app/src/beta/leaf.rs", "pub struct L;\n"),
        ("crates/app/src/custom/gamma_impl.rs", "pub struct G;\n"),
        ("crates/app/src/inline/deep.rs", "pub fn deep() {}\n"),
        (
            "crates/app/src/ghost.rs",
            "// use crate::alpha;\n/* use crate::beta; */\nfn f() { let _s = \"use crate::gamma;\"; }\n",
        ),
        ("crates/core/src/lib.rs", "pub mod engine;\n"),
        ("crates/core/src/engine.rs", "pub struct Engine;\n"),
    ])
}

#[test]
fn rust_mod_declarations_follow_2018_rules_and_path_attributes() {
    let map = rust_tree();
    assert_eq!(
        reaches(&map, "crates/app/src/lib.rs"),
        set(&[
            "crates/app/src/alpha.rs",
            "crates/app/src/alpha/sub.rs",
            "crates/app/src/beta/leaf.rs",
            "crates/app/src/beta/mod.rs",
            "crates/app/src/custom/gamma_impl.rs",
            "crates/app/src/inline/deep.rs",
            "crates/core/src/engine.rs",
        ])
    );
    // `mod sub;` in a non-mod-rs `alpha.rs` lives in `alpha/`; `mod leaf;` in
    // `beta/mod.rs` lives next to it.
    assert!(reaches(&map, "crates/app/src/alpha.rs").contains("crates/app/src/alpha/sub.rs"));
    assert!(reaches(&map, "crates/app/src/beta/mod.rs").contains("crates/app/src/beta/leaf.rs"));
}

#[test]
fn rust_use_resolves_crate_super_self_and_grouped_paths() {
    let map = rust_tree();
    assert_eq!(
        reaches(&map, "crates/app/src/alpha.rs"),
        set(&[
            "crates/app/src/alpha/sub.rs",
            "crates/app/src/beta/mod.rs",
            "crates/app/src/custom/gamma_impl.rs",
        ])
    );
    // `use super::alpha;` from `beta/mod.rs` names the sibling module's file.
    assert_eq!(
        reaches(&map, "crates/app/src/beta/mod.rs"),
        set(&["crates/app/src/alpha.rs", "crates/app/src/beta/leaf.rs"])
    );
}

#[test]
fn rust_workspace_crates_resolve_and_external_crates_give_no_edge() {
    let map = rust_tree();
    let lib = reaches(&map, "crates/app/src/lib.rs");
    assert!(lib.contains("crates/core/src/engine.rs"));
    let index = map.file_index("crates/app/src/lib.rs").unwrap();
    let serde = map.files[index]
        .refs
        .iter()
        .find(|reference| reference.spec == "serde::Serialize")
        .expect("the reference is recorded");
    assert!(serde.targets.is_empty());
}

#[test]
fn rust_comments_and_strings_make_no_edges() {
    let map = rust_tree();
    assert!(reaches(&map, "crates/app/src/ghost.rs").is_empty());
    let index = map.file_index("crates/app/src/ghost.rs").unwrap();
    assert!(map.files[index].refs.is_empty());
    let lib = map.file_index("crates/app/src/lib.rs").unwrap();
    assert!(
        map.files[lib]
            .refs
            .iter()
            .all(|reference| !reference.spec.contains("missing"))
    );
}

const COMPOSER: &str = "{\"autoload\": {\"psr-4\": {\"App\\\\\": \"src/\", \
    \"Lib\\\\\": [\"lib/\", \"lib2/\"]}}, \"autoload-dev\": {\"psr-4\": {\"Tests\\\\\": \"tests/\"}}}";

const CONTROLLER: &str = "<?php\nnamespace App;\n\
    use App\\Models\\User;\n\
    use Lib\\{Helper, Deep\\Thing};\n\
    use Vendor\\Pkg\\External;\n\
    use function App\\helpers\\foo;\n\
    require_once __DIR__ . '/bootstrap.php';\n\
    include 'inc/config.php';\n\
    require dirname(__DIR__) . '/lib/Boot.php';\n\
    // require 'src/commented.php';\n\
    $f = $_GET['f'];\nrequire $f;\nrequire __DIR__ . \"/{$f}.php\";\n";

fn php_tree() -> ImportMap {
    build(&[
        ("composer.json", COMPOSER),
        ("src/Controller.php", CONTROLLER),
        (
            "src/Models/User.php",
            "<?php\nnamespace App\\Models;\nclass User {}\n",
        ),
        ("src/bootstrap.php", "<?php\n"),
        ("src/inc/config.php", "<?php\n"),
        ("lib/Helper.php", "<?php\n"),
        ("lib2/Deep/Thing.php", "<?php\n"),
        ("lib/Boot.php", "<?php\n"),
        ("src/commented.php", "<?php\n"),
        ("tests/UserTest.php", "<?php\nuse App\\Models\\User;\n"),
    ])
}

#[test]
fn php_psr4_group_use_and_constant_includes_resolve() {
    let map = php_tree();
    assert_eq!(
        reaches(&map, "src/Controller.php"),
        set(&[
            "lib/Boot.php",
            "lib/Helper.php",
            "lib2/Deep/Thing.php",
            "src/Models/User.php",
            "src/bootstrap.php",
            "src/inc/config.php",
        ])
    );
    assert_eq!(
        reaches(&map, "tests/UserTest.php"),
        set(&["src/Models/User.php"])
    );
}

#[test]
fn php_dynamic_includes_and_external_classes_give_no_edge() {
    let map = php_tree();
    let index = map.file_index("src/Controller.php").unwrap();
    let specs: Vec<&str> = map.files[index]
        .refs
        .iter()
        .map(|reference| reference.spec.as_str())
        .collect();
    assert!(specs.contains(&"Vendor\\Pkg\\External"));
    assert!(!specs.iter().any(|spec| spec.contains("$f")));
    assert!(!specs.iter().any(|spec| spec.contains("commented")));
    let external = map.files[index]
        .refs
        .iter()
        .find(|reference| reference.spec == "Vendor\\Pkg\\External")
        .unwrap();
    assert!(external.targets.is_empty());
}

#[test]
fn an_overlay_adding_rust_and_php_files_equals_a_full_build() {
    let common: [(&str, &str); 6] = [
        ("Cargo.toml", WORKSPACE),
        ("crates/app/Cargo.toml", APP_TOML),
        ("crates/app/src/lib.rs", "mod alpha;\nmod beta;\n"),
        (
            "crates/app/src/alpha.rs",
            "use super::beta::Thing;\nuse crate::beta::leaf::L;\n",
        ),
        ("composer.json", COMPOSER),
        (
            "src/Controller.php",
            "<?php\nuse App\\Models\\User;\nrequire __DIR__ . '/boot.php';\n",
        ),
    ];
    let added: [(&str, &str); 4] = [
        ("crates/app/src/beta/mod.rs", "pub mod leaf;\n"),
        (
            "crates/app/src/beta/leaf.rs",
            "pub struct L;\nuse crate::alpha;\n",
        ),
        ("src/Models/User.php", "<?php\nnamespace App\\Models;\n"),
        ("src/boot.php", "<?php\n"),
    ];
    let before = build(&common);
    let all: Vec<(&str, &str)> = common.iter().chain(added.iter()).copied().collect();
    let expected = build(&all);

    let blobs = all
        .iter()
        .map(|(_, content)| (oid_of(content), content.as_bytes().to_vec()))
        .collect();
    let mut reader = Fixture { blobs, served: 0 };
    let configs: HashMap<String, Vec<u8>> = before.config_blobs.iter().cloned().collect();
    let changes = added
        .iter()
        .map(|(path, content)| TreeChange::Upsert {
            path: (*path).to_string(),
            oid: oid_of(content),
            size: content.len() as u64,
        })
        .collect();
    let (patched, _) = overlay_import_map(
        before,
        changes,
        &configs,
        &BuildOptions::default(),
        &mut reader,
    )
    .unwrap();
    assert_eq!(edges(&patched), edges(&expected));
    assert!(reaches(&patched, "crates/app/src/alpha.rs").contains("crates/app/src/beta/leaf.rs"));
    assert!(reaches(&patched, "src/Controller.php").contains("src/Models/User.php"));
}
