//! Object construction and lookup.

use super::*;

impl Object {
    /// Build an object, refusing duplicate keys. Input order does not matter.
    pub fn new(mut members: Vec<(String, Value)>) -> Result<Self, CanonicalJsonError> {
        members.sort_by(|a, b| utf16_order(&a.0, &b.0));
        if let Some(pair) = members.windows(2).find(|pair| pair[0].0 == pair[1].0) {
            return Err(CanonicalJsonError::DuplicateKey {
                key: pair[0].0.clone(),
            });
        }
        Ok(Self { members })
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.members
            .binary_search_by(|(k, _)| utf16_order(k, key))
            .ok()
            .map(|index| &self.members[index].1)
    }

    /// Members in canonical order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.members.iter().map(|(k, v)| (k.as_str(), v))
    }

    pub fn len(&self) -> usize {
        self.members.len()
    }
}
