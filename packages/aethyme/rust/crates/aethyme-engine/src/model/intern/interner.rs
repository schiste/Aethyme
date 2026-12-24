//! Conversions between interned and shared strings.

use super::*;

impl ArcInterner {
    pub fn new() -> Self {
        Self {
            table: HashSet::new(),
        }
    }

    /// Return the canonical `Arc<str>` for `value`, allocating a new heap
    /// buffer only the first time `value` is seen.
    pub fn intern(&mut self, value: &str) -> Arc<str> {
        if let Some(existing) = self.table.get(value) {
            return Arc::clone(existing);
        }
        let arc: Arc<str> = Arc::from(value);
        self.table.insert(Arc::clone(&arc));
        arc
    }

    /// Same as `intern` but for `Option<&str>`. Returns `None` if input is `None`.
    pub fn intern_opt(&mut self, value: Option<&str>) -> Option<Arc<str>> {
        value.map(|v| self.intern(v))
    }
}
