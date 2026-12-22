//! Logical module selectors remain stable across file moves.
use super::Shape;
use std::collections::BTreeSet;

#[derive(Debug)]
pub struct Component {
    pub id: String,
    pub modules: Vec<String>,
    pub allowed: BTreeSet<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Boundary {
    Unowned,
    Ambiguous,
    Undeclared(String),
    Partial,
}

// Match Rust segments, so a selector for cart never claims cartography.
fn owner<'a>(module: &str, components: &'a [Component]) -> Result<&'a Component, Boundary> {
    let mut found = components.iter().filter(|component| {
        component.modules.iter().any(|prefix| {
            !prefix.is_empty()
                && (module == prefix
                    || module
                        .strip_prefix(prefix)
                        .is_some_and(|s| s.starts_with("::")))
        })
    });
    let first = found.next().ok_or(Boundary::Unowned)?;
    if found.next().is_some() {
        return Err(Boundary::Ambiguous);
    }
    Ok(first)
}

pub fn check(module: &str, shape: &Shape, components: &[Component]) -> Vec<Boundary> {
    if shape.partial {
        return vec![Boundary::Partial];
    }
    let source = match owner(module, components) {
        Ok(component) => component,
        Err(e) => return vec![e],
    };
    shape
        .crate_imports
        .iter()
        .filter_map(|path| match owner(path, components) {
            Ok(target) if target.id == source.id || source.allowed.contains(&target.id) => None,
            Ok(target) => Some(Boundary::Undeclared(target.id.clone())),
            Err(error) => Some(error),
        })
        .collect()
}

#[test]
fn rust_shape_boundaries_distinguish_siblings_and_ambiguity() {
    let component = |name: &str| Component {
        id: name.into(),
        modules: vec![name.into()],
        allowed: BTreeSet::new(),
    };
    let mut components = vec![component("cart"), component("cartography")];
    let shape = super::measure("use crate::cartography::Point;");
    assert_eq!(
        check("cart::checkout", &shape, &components),
        [Boundary::Undeclared("cartography".into())]
    );
    components[0].allowed.insert("cartography".into());
    assert!(check("cart::checkout", &shape, &components).is_empty());
    components.push(component("cart"));
    assert_eq!(
        check("cart::checkout", &shape, &components),
        [Boundary::Ambiguous]
    );
}
