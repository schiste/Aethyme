//! Finding the indexer of a language.

use super::*;

impl LanguageRegistry {
    pub fn get(&self, language: &str) -> Option<&dyn LanguageIndexer> {
        self.indexers.get(language).map(|b| &**b)
    }

    pub fn parser_for(&self, language: &str) -> Option<&'static str> {
        self.get(language).map(LanguageIndexer::parser)
    }

    pub fn languages(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.indexers.keys().copied()
    }
}
