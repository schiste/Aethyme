use super::*;

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.file.display())?;
        if let Some(entry) = &self.entry {
            write!(f, ": [{entry}]")?;
        }
        if let Some(field) = self.field {
            write!(f, " {field}")?;
        }
        write!(f, ": {} ({})", self.message, self.code)
    }
}

impl Loaded {
    /// The entry called `name`. A host entry always wins; a repository entry
    /// of the same name was already dropped into `shadowed`.
    pub fn find(&self, name: &str) -> Option<&Entry> {
        self.entries.iter().find(|entry| entry.name == name)
    }

    /// Refusals that concern `name` (or whole files).
    pub fn errors_for<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a ConfigError> {
        self.errors
            .iter()
            .filter(move |error| error.entry.as_deref().is_none_or(|entry| entry == name))
    }
}
