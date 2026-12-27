//! Only a clean source with a matching pinned range can clear a draft reminder.
use super::*;

pub(crate) struct Reader<'a> {
    root: &'a Path,
    head: Option<String>,
    cache: BTreeMap<String, Vec<u8>>,
    clean: BTreeMap<String, bool>,
}

impl<'a> Reader<'a> {
    pub(crate) fn new(root: &'a Path) -> Self {
        Self {
            root,
            head: None,
            cache: BTreeMap::new(),
            clean: BTreeMap::new(),
        }
    }

    pub(crate) fn matches(&mut self, entry: &store::Entry) -> Option<bool> {
        if !eligible(entry) {
            return None;
        }
        let s = entry.node.source.as_ref()?;
        let r = entry.resource.as_ref()?;
        if self.head.is_none() {
            self.head = Some(source::head(self.root).ok()?);
        }
        let head = self.head.as_deref()?;
        if !self.clean.contains_key(&s.path) {
            if self.clean.len() >= 16 {
                return None;
            }
            self.clean.insert(s.path.clone(), false);
            // Validate the literal source path and size before probing its checkout state.
            let body = source::range(
                self.root,
                head,
                &s.path,
                s.start_line,
                s.end_line,
                &mut self.cache,
            )
            .map_err(|_| limits::take())
            .ok()?;
            if !source::git(
                self.root,
                &[
                    "status",
                    "--porcelain=v1",
                    "--untracked-files=no",
                    "--",
                    &s.path,
                ],
            )
            .ok()?
            .is_empty()
            {
                return None;
            }
            self.clean.insert(s.path.clone(), true);
            return Some(body == r.editions[0].body);
        }
        if !self.clean[&s.path] {
            return None;
        }
        Some(
            source::range(
                self.root,
                head,
                &s.path,
                s.start_line,
                s.end_line,
                &mut self.cache,
            )
            .map_err(|_| limits::take())
            .ok()?
                == r.editions[0].body,
        )
    }
}

pub(crate) fn eligible(e: &store::Entry) -> bool {
    let (Some(s), Some(r)) = (&e.node.source, &e.resource) else {
        return false;
    };
    !e.node.partial
        && e.terms.is_none()
        && e.governance.is_none()
        && r.lifecycle.visibility == Visibility::Public
        && r.lifecycle.authority == Authority::Advisory
        && r.lifecycle.applicability == Applicability::Current
        && matches!(
            r.lifecycle.editorial,
            Editorial::Draft | Editorial::InReview
        )
        && r.lifecycle.implementation == Implementation::NotApplicable
        && r.profiles.is_empty()
        && r.evidence.is_empty()
        && r.editions.len() == 1
        && r.editions[0].edition == "source"
        && r.provenance.source == s.path
        && r.provenance.source_revision == s.revision
        && r.provenance.actor == Actor::Automation
        && r.provenance.rationale == "Selected public document excerpt"
}
