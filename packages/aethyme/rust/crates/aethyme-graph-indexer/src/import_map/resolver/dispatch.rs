//! Choosing the resolution for a reference.

use super::*;

impl<'a> Resolver<'a> {
    /// [`Self::resolve`], and whether the reference should have named a file of
    /// this repository and found none (see [`UNRESOLVED_LOCAL`]).
    pub(in crate::import_map) fn resolve_flagged(
        &self,
        from: &str,
        lang: Lang,
        reference: &RawRef,
    ) -> (Vec<u32>, bool) {
        let (found, flag) = match lang {
            Lang::Rust => self.clock.time(lang, || {
                self.rust.resolve(&|path| self.file(path), from, reference)
            }),
            Lang::Php => self.clock.time(lang, || {
                let (found, flag) = self.php.resolve(&|path| self.file(path), from, reference);
                (found.into_iter().collect(), flag)
            }),
            _ => return (self.resolve(from, lang, reference), false),
        };
        let own = self.index.get(from).copied();
        (
            found.into_iter().filter(|f| Some(*f) != own).collect(),
            flag,
        )
    }

    fn resolve(&self, from: &str, lang: Lang, reference: &RawRef) -> Vec<u32> {
        if reference.kind == EdgeKind::DataRef {
            return self
                .resolve_data(from, &reference.spec)
                .filter(|found| Some(*found) != self.index.get(from).copied())
                .into_iter()
                .collect();
        }
        let found = match lang {
            Lang::TypeScript | Lang::JavaScript => {
                self.resolve_ts(from, &reference.spec).into_iter().collect()
            }
            Lang::Python => self.resolve_python(from, &reference.spec, &reference.names),
            Lang::Rust | Lang::Php => Vec::new(),
            Lang::Markdown => self
                .resolve_doc(from, &reference.spec)
                .into_iter()
                .collect(),
            Lang::Unparsed => Vec::new(),
        };
        let own = self.index.get(from).copied();
        found
            .into_iter()
            .filter(|found| Some(*found) != own)
            .collect()
    }
}
