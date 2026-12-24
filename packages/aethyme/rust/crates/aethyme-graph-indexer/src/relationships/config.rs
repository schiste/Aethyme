//! References found in configuration files.

use super::*;

mod json;
mod values;

pub(in crate::relationships) use json::json_scalars;
pub(in crate::relationships) use values::toml_scalars;
pub(in crate::relationships) use values::yaml_scalars;

/// A configuration value names a symbol only when it is qualified:
/// `package.module.name`, `module:name` or `path/to/module.py#name`. A bare
/// word is a value, not a reference.
pub(in crate::relationships) fn config_target(value: &str) -> Option<SymbolRef> {
    let value = value.trim();
    if value.contains("://") {
        return None;
    }
    if let Some((path, anchor)) = value.rsplit_once('#') {
        if !(path.contains('/') || path.contains('.')) || !is_identifier(anchor) {
            return None;
        }
        // The module is the file stem of a path, or the last dotted segment.
        let file = path.rsplit('/').next().unwrap_or(path);
        let module = if path.contains('/') {
            file.split('.').next().unwrap_or(file)
        } else {
            file.rsplit('.').next().unwrap_or(file)
        };
        if !is_identifier(module) {
            return None;
        }
        return Some(SymbolRef {
            name: anchor.to_owned(),
            scope: Scope::Qualifier(module.to_owned()),
        });
    }
    let reference = qualified_ref(value.split(['.', ':']).filter(|part| !part.is_empty()))?;
    matches!(reference.scope, Scope::Qualifier(_)).then_some(reference)
}

pub(in crate::relationships) fn add_config(
    repo: &str,
    indexed: &IndexedFile,
    owner: &NodeId,
    scalar: ConfigScalar,
    pending: &mut PendingNonCode,
) {
    let Ok(range) = SourceRange::new(scalar.line, scalar.line) else {
        return;
    };
    let hash = blake3::hash(scalar.value.as_bytes()).to_hex().to_string();
    let Ok(value) = ConfigValue::new(
        repo,
        &indexed.source_path,
        &scalar.path,
        &hash,
        range,
        owner.clone(),
    ) else {
        return;
    };
    let id = value.id().clone();
    pending.nodes.push(Node::ConfigValue(value));
    pending.edges.push(Edge::new(
        owner.clone(),
        id.clone(),
        EdgeAttributes::Contains,
        Source::Structure,
        Confidence::FULL,
    ));
    if let Some(target) = config_target(&scalar.value) {
        pending.references.push(PendingReference {
            source: id,
            target,
            attributes: EdgeAttributes::References {
                kind_hint: ReferenceKindHint::Mentions,
            },
        });
    }
}

pub(in crate::relationships) fn config_key(raw: &str) -> Option<String> {
    let key = raw.trim();
    let key = if key.len() >= 2
        && ((key.starts_with('"') && key.ends_with('"'))
            || (key.starts_with('\'') && key.ends_with('\'')))
    {
        &key[1..key.len() - 1]
    } else {
        key
    };
    (!key.is_empty()).then(|| key.to_owned())
}
