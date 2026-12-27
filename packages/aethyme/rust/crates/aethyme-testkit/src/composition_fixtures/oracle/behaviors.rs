//! Checking one stated behavior against a candidate tree.

use std::collections::BTreeSet;
use std::path::Path;

use super::Behavior;
use super::calls::{call_arities, definition_arity};
use super::comments::strip_comments;
use super::lookups::{bindings, contains_word, id_refs, listener_arguments};
use crate::composition_fixtures::html::Html;

impl Behavior {
    pub(super) fn check(&self, dir: &Path) -> Result<(), String> {
        let read = |file: &str| {
            std::fs::read_to_string(dir.join(file)).map_err(|error| format!("{file}: {error}"))
        };
        let script = |file: &str| read(file).map(|source| strip_comments(&source));
        let html = |file: &str| -> Result<Html, String> {
            Html::parse(&read(file)?).map_err(|error| format!("{file}: {error}"))
        };
        let one = |doc: &Html, file: &str, selector: &str| -> Result<usize, String> {
            match doc.select(selector).as_slice() {
                [node] => Ok(*node),
                found => Err(format!(
                    "{file}: {selector:?} matches {} elements, expected 1",
                    found.len()
                )),
            }
        };
        match self {
            Self::Text {
                file,
                selector,
                equals,
            } => {
                let doc = html(file)?;
                let text = doc.text(one(&doc, file, selector)?);
                (&text == equals).then_some(()).ok_or_else(|| {
                    format!("{file}: {selector:?} text is {text:?}, required {equals:?}")
                })
            }
            Self::Attr {
                file,
                selector,
                name,
                equals,
            } => {
                let doc = html(file)?;
                let value = doc.nodes[one(&doc, file, selector)?].attr(name);
                (value == Some(equals.as_str()))
                    .then_some(())
                    .ok_or_else(|| {
                        format!("{file}: {selector:?} {name} is {value:?}, required {equals:?}")
                    })
            }
            Self::AttrAbsent {
                file,
                selector,
                name,
            } => {
                let doc = html(file)?;
                let found = doc.select(selector);
                if found.is_empty() {
                    return Err(format!("{file}: {selector:?} matches nothing"));
                }
                match found
                    .iter()
                    .find(|node| doc.nodes[**node].attr(name).is_some())
                {
                    Some(_) => Err(format!("{file}: {selector:?} must not carry {name}")),
                    None => Ok(()),
                }
            }
            Self::Count {
                file,
                selector,
                equals,
            } => {
                let count = html(file)?.select(selector).len();
                (count == *equals).then_some(()).ok_or_else(|| {
                    format!("{file}: {selector:?} matches {count}, required {equals}")
                })
            }
            Self::Inside {
                file,
                selector,
                ancestor,
            }
            | Self::NotInside {
                file,
                selector,
                ancestor,
            } => {
                let doc = html(file)?;
                let node = one(&doc, file, selector)?;
                let ancestors: BTreeSet<usize> = doc.select(ancestor).into_iter().collect();
                let inside = doc.ancestors(node).any(|node| ancestors.contains(&node));
                let wanted = matches!(self, Self::Inside { .. });
                (inside == wanted).then_some(()).ok_or_else(|| {
                    let relation = if wanted { "inside" } else { "outside" };
                    format!("{file}: {selector:?} must be {relation} {ancestor:?}")
                })
            }
            Self::Contains { file, text } => script(file)?
                .contains(text.as_str())
                .then_some(())
                .ok_or_else(|| format!("{file}: does not contain {text:?}")),
            Self::CallArity {
                file,
                function,
                consumers,
            } => {
                let source = script(file)?;
                let declared = definition_arity(&source, function)
                    .ok_or_else(|| format!("{file}: no definition of {function}"))?;
                let mut calls = 0;
                for consumer in consumers {
                    for arity in call_arities(&script(consumer)?, function) {
                        calls += 1;
                        if arity != declared {
                            return Err(format!(
                                "{consumer}: calls {function} with {arity} arguments; {file} declares {declared}"
                            ));
                        }
                    }
                }
                (calls > 0)
                    .then_some(())
                    .ok_or_else(|| format!("no call of {function} in {consumers:?}"))
            }
            Self::IdRefsResolve { file, html: page } => {
                let doc = html(page)?;
                let ids: BTreeSet<&str> = doc
                    .nodes
                    .iter()
                    .filter_map(|node| node.attr("id"))
                    .collect();
                let refs = id_refs(&script(file)?);
                if refs.is_empty() {
                    return Err(format!("{file}: no element lookup"));
                }
                match refs.iter().find(|id| !ids.contains(id.as_str())) {
                    Some(id) => Err(format!("{file}: looks up #{id}, which is not in {page}")),
                    None => Ok(()),
                }
            }
            Self::ListenerReferences { file, event, id } => {
                let source = script(file)?;
                let bound = bindings(&source, id);
                let found = listener_arguments(&source, event).iter().any(|arguments| {
                    id_refs(arguments).iter().any(|found| found == id)
                        || bound.iter().any(|name| contains_word(arguments, name))
                });
                found
                    .then_some(())
                    .ok_or_else(|| format!("{file}: no {event:?} listener looks up #{id}"))
            }
        }
    }
}
