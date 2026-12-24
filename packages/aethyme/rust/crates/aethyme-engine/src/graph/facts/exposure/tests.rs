//! Which functions count as public, and what kind of thing an id refers to.

use super::*;
use crate::model::class::ClassNode;
use crate::model::config::ConfigNode;
use crate::model::doc::DocNode;
use crate::model::file::FileNode;
use crate::model::function::FunctionNode;

fn function(language: &str, name: &str, signature: &str, member: bool) -> FunctionNode {
    FunctionNode::new(
        "r",
        "file:r:a".into(),
        "a".into(),
        None,
        member.then(|| "class:r:a:C@1".into()),
        language.into(),
        name.into(),
        1,
        signature.into(),
    )
}

#[test]
fn exposure_depends_on_the_receiver_the_modifier_and_the_name() {
    use ExposureKind::{ExportedTopLevel, PublicMethod};
    // language, name, signature, member, without methods, with methods
    let rows = [
        (
            "python",
            "f",
            "def f()",
            false,
            Some(ExportedTopLevel),
            Some(ExportedTopLevel),
        ),
        ("python", "_f", "def _f()", false, None, None),
        (
            "python",
            "f",
            "def f(self)",
            false,
            None,
            Some(PublicMethod),
        ),
        (
            "python",
            "f",
            "def f(cls, x)",
            false,
            None,
            Some(PublicMethod),
        ),
        ("python", "_f", "def _f(self)", true, None, None),
        ("rust", "f", "fn f(&self)", false, None, None),
        ("rust", "f", "fn f(&mut self)", false, None, None),
        ("rust", "f", "fn f(self)", false, None, None),
        (
            "rust",
            "f",
            "fn f(x: u8)",
            false,
            Some(ExportedTopLevel),
            Some(ExportedTopLevel),
        ),
        (
            "java",
            "f",
            "public void f()",
            false,
            None,
            Some(PublicMethod),
        ),
        ("java", "f", "private void f()", false, None, None),
        ("java", "f", "protected void f()", false, None, None),
        ("c_sharp", "f", "internal void f()", false, None, None),
        ("javascript", "f", "f() {", false, None, Some(PublicMethod)),
        (
            "typescript",
            "f",
            "function f()",
            false,
            Some(ExportedTopLevel),
            Some(ExportedTopLevel),
        ),
        (
            "typescript",
            "f",
            "export function f()",
            false,
            Some(ExportedTopLevel),
            Some(ExportedTopLevel),
        ),
        (
            "typescript",
            "f",
            "export async function f()",
            false,
            Some(ExportedTopLevel),
            Some(ExportedTopLevel),
        ),
        (
            "typescript",
            "f",
            "async function f()",
            false,
            Some(ExportedTopLevel),
            Some(ExportedTopLevel),
        ),
        (
            "typescript",
            "f",
            "const f = (x) => x",
            false,
            Some(ExportedTopLevel),
            Some(ExportedTopLevel),
        ),
        (
            "go",
            "f",
            "func f()",
            false,
            Some(ExportedTopLevel),
            Some(ExportedTopLevel),
        ),
    ];
    for (language, name, signature, member, plain, with_methods) in rows {
        let node = function(language, name, signature, member);
        assert_eq!(classify_exposure(&node, false), plain, "{signature}");
        assert_eq!(classify_exposure(&node, true), with_methods, "{signature}");
    }
}

#[test]
fn ids_resolve_to_code_paths_or_document_references() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.py"), "def a():\n    pass\n").unwrap();
    let (mut map, _) = RepositoryMap::build_from_fragments(dir.path()).unwrap();
    let file = |path: &str, role| FileNode::new("r", path, None, role, 1, 1, false, None);
    map.files = vec![
        file("src.py", FileRole::Source),
        file("t.py", FileRole::Test),
        file("notes.md", FileRole::Doc),
        file("x.toml", FileRole::Config),
        file("logo.png", FileRole::Asset),
    ];
    map.functions = vec![function("python", "f", "def f()", false)];
    map.classes = vec![ClassNode::new(
        "r",
        "file:r:c".into(),
        "c.py".into(),
        None,
        "python".into(),
        "C".into(),
        1,
        "class C".into(),
    )];
    map.docs = vec![DocNode::new("r", "file:r:d", "d.md", "D", "guide", None)];
    map.configs = vec![ConfigNode::new("r", "file:r:k", "k.yaml", "yaml", None)];

    let code = |id: &str| source_code_path_for_id(&map, id);
    let docs = |id: &str| docs_config_reference_for_id(&map, id).map(|(label, _)| label);
    let function_id = map.functions[0].id.to_string();
    let class_id = map.classes[0].id.to_string();
    assert_eq!(code(&function_id).as_deref(), Some("a"));
    assert_eq!(code(&class_id).as_deref(), Some("c.py"));
    assert_eq!(code("file:r:src.py").as_deref(), Some("src.py"));
    assert_eq!(code("file:r:t.py").as_deref(), Some("t.py"));
    assert_eq!(code("file:r:notes.md"), None);
    assert_eq!(code("absent"), None);
    assert_eq!(docs("doc:r:d.md").as_deref(), Some("doc:d.md"));
    assert_eq!(docs("config:r:k.yaml").as_deref(), Some("config:k.yaml"));
    assert_eq!(docs("file:r:notes.md").as_deref(), Some("doc:notes.md"));
    assert_eq!(docs("file:r:x.toml").as_deref(), Some("config:x.toml"));
    assert_eq!(docs("file:r:logo.png"), None);
    assert_eq!(docs("absent"), None);
}
