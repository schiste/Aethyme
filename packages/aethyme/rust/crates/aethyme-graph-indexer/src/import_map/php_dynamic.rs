//! PHP class references the grammar does not name: a scope that is an
//! expression (`$c::f()`, `(expr)::K`, `$x instanceof $y`) and a class given
//! as a string to `class_exists`, `is_a`, `call_user_func`, `new
//! ReflectionClass` and the like. A literal is a reference to resolve; a
//! computed value cannot be followed, so the file is marked incomplete.

use aethyme_graph_storage::main_graph::{EdgeKind, RawRef};
use tree_sitter::Node;

use super::{note_incomplete, push_ref};

/// Whether `node` reaches a class through an expression: a static call,
/// constant or property access whose scope, or an `instanceof` whose right
/// side, is not a class name (`self`, `static` and `parent` are names).
pub(super) fn dynamic_scope(node: Node<'_>, text: &str) -> bool {
    let target = match node.kind() {
        "binary_expression" => {
            let operator = node
                .child_by_field_name("operator")
                .and_then(|operator| operator.utf8_text(text.as_bytes()).ok());
            if operator.map(str::to_ascii_lowercase).as_deref() != Some("instanceof") {
                return false;
            }
            node.child_by_field_name("right")
        }
        _ => node
            .child_by_field_name("scope")
            .or_else(|| node.named_child(0)),
    };
    target.is_some_and(|target| {
        !matches!(
            target.kind(),
            "name" | "qualified_name" | "relative_name" | "relative_scope"
        )
    })
}

/// A string literal's value, with `\\` unescaped; `None` for anything else.
fn literal(node: Node<'_>, text: &str) -> Option<String> {
    let plain = node.kind() == "string"
        || (node.kind() == "encapsed_string"
            && (0..node.named_child_count())
                .filter_map(|i| node.named_child(i))
                .all(|part| matches!(part.kind(), "string_content" | "escape_sequence")));
    let raw = node.utf8_text(text.as_bytes()).ok()?;
    let inner = raw.get(1..raw.len().checked_sub(1)?)?;
    plain.then(|| {
        inner
            .replace("\\\\", "\\")
            .trim_start_matches('\\')
            .to_string()
    })
}

/// The class a `call_user_func` callable names: `'A::m'` or `['A', 'm']`.
/// `Some(None)` is a callable that names no class (a function name, `$this`,
/// `A::class`); `None` is one that cannot be read.
fn callable_class(arg: Node<'_>, text: &str) -> Option<Option<String>> {
    if arg.kind() == "array_creation_expression" {
        let first = arg.named_child(0)?.named_child(0)?;
        return match first.kind() {
            "class_constant_access_expression" => Some(None),
            "variable_name" if first.utf8_text(text.as_bytes()) == Ok("$this") => Some(None),
            _ => literal(first, text).map(Some),
        };
    }
    let value = literal(arg, text)?;
    Some(value.split_once("::").map(|(class, _)| class.to_string()))
}

/// Resolve or mark incomplete the class a string-taking call or `new
/// ReflectionClass` names; other nodes are left alone.
pub(super) fn string_class_refs(node: Node<'_>, text: &str, refs: &mut Vec<RawRef>) {
    let (callee, args) = match node.kind() {
        "function_call_expression" => (
            node.child_by_field_name("function"),
            node.child_by_field_name("arguments"),
        ),
        _ => (
            node.named_child(0),
            node.child_by_field_name("arguments")
                .or_else(|| node.named_child(1)),
        ),
    };
    let name = callee
        .and_then(|callee| callee.utf8_text(text.as_bytes()).ok())
        .map(|name| name.trim_start_matches('\\').to_ascii_lowercase());
    let arg = |index: &usize| {
        let at = args?.named_child(*index)?;
        at.named_child(at.named_child_count().checked_sub(1)?)
    };
    // (argument holding the class, whether a value we cannot read there
    // makes the file incomplete)
    let slots: &[(usize, bool)] = match (node.kind(), name.as_deref()) {
        ("function_call_expression", Some("class_exists")) => &[(0, true)],
        ("function_call_expression", Some("is_a" | "is_subclass_of")) => &[(0, false), (1, true)],
        ("function_call_expression", Some("call_user_func" | "call_user_func_array")) => {
            &[(0, true)]
        }
        ("object_creation_expression", Some("reflectionclass")) => &[(0, true)],
        _ => return,
    };
    let callable = name
        .as_deref()
        .is_some_and(|name| name.starts_with("call_user"));
    for (index, required) in slots {
        let Some(arg) = arg(index) else { continue };
        let class = if callable {
            callable_class(arg, text)
        } else {
            literal(arg, text).map(Some)
        };
        match class {
            Some(Some(class)) if !class.is_empty() => {
                push_ref(refs, EdgeKind::Import, &class, Vec::new());
            }
            None if *required => note_incomplete(),
            _ => {}
        }
    }
}
