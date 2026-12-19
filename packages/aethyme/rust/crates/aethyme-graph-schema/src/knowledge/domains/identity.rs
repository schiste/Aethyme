use super::{BTreeSet, Error};
use crate::knowledge::Kind;

const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

fn prefix(kind: Kind, slug: &str) -> Option<String> {
    if slug.len() > 80
        || !slug.split('-').all(|word| {
            !word.is_empty()
                && word
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
    {
        return None;
    }
    let name = match kind {
        Kind::Domain => "domain",
        Kind::Concept => "concept",
        Kind::Capability => "capability",
        Kind::Requirement => "requirement",
        Kind::Decision => "decision",
        Kind::Component => "component",
        Kind::Document => "document",
        Kind::Section => "section",
        Kind::Symbol => "symbol",
        Kind::Test => "test",
        Kind::Configuration => "configuration",
        Kind::Event => "event",
        Kind::Evidence => "evidence",
    };
    Some(format!("{name}_{slug}_"))
}

pub fn valid_id(kind: Kind, id: &str) -> bool {
    let Some((head, suffix)) = id.rsplit_once('_') else {
        return false;
    };
    let Some((_, slug)) = head.split_once('_') else {
        return false;
    };
    prefix(kind, slug).is_some_and(|p| id.starts_with(&p))
        && suffix.len() == 10
        && suffix.bytes().all(|b| ALPHABET.contains(&b))
}

/// Supply ten independent uniform bytes from the host RNG per attempt.
/// The pure schema crate deliberately has no I/O. Return ID and retry count.
pub fn allocate(
    kind: Kind,
    slug: &str,
    used: &mut BTreeSet<String>,
    mut entropy: impl FnMut() -> Option<[u8; 10]>,
) -> Result<(String, usize), Error> {
    let p = prefix(kind, slug).ok_or(Error::Invalid)?;
    for retries in 0..8 {
        let mut id = p.clone();
        id.extend(
            entropy()
                .ok_or(Error::Entropy)?
                .map(|b| char::from(ALPHABET[usize::from(b & 31)])),
        );
        if used.insert(id.clone()) {
            return Ok((id, retries));
        }
    }
    Err(Error::Collision)
}

/// Validate concurrent creations relative to a common base. Never silently
/// coalesce identical-looking creations or partially apply a rejected batch.
pub fn merge_created(
    used: &mut BTreeSet<String>,
    created: impl IntoIterator<Item = (Kind, String)>,
) -> Result<(), Error> {
    let mut additions = BTreeSet::new();
    for (kind, id) in created {
        if !valid_id(kind, &id) {
            return Err(Error::Invalid);
        }
        if used.contains(&id) || !additions.insert(id) {
            return Err(Error::Collision);
        }
    }
    used.append(&mut additions);
    Ok(())
}
