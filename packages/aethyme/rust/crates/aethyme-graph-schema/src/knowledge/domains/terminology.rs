use super::{BTreeMap, BTreeSet, Error, Terms};

#[derive(Debug, Eq, PartialEq)]
pub enum Lookup {
    Unresolved,
    Unique(String),
    Ambiguous(BTreeSet<String>),
}

/// Scope must be pre-filtered by access checks. No implicit global fallback.
pub fn lookup(
    catalog: &BTreeMap<String, Terms>,
    scope: &BTreeSet<String>,
    language: &str,
    term: &str,
) -> Lookup {
    let mut matches = BTreeSet::new();
    for id in scope {
        let Some(t) = catalog.get(id) else {
            continue;
        };
        if t.preferred.get(language).is_some_and(|s| s == term)
            || t.aliases.contains(term)
            || t.historical.contains(term)
            || t.external.contains(term)
        {
            matches.insert(id.clone());
        }
    }
    match matches.len() {
        0 => Lookup::Unresolved,
        1 => Lookup::Unique(matches.pop_first().expect("single match")),
        _ => Lookup::Ambiguous(matches),
    }
}

impl Terms {
    pub fn rename(&mut self, language: String, label: String) -> Result<(), Error> {
        if language.trim().is_empty() || label.trim().is_empty() {
            return Err(Error::Invalid);
        }
        if let Some(old) = self.preferred.insert(language, label.clone())
            && old != label
        {
            self.historical.insert(old);
        }
        Ok(())
    }
}
