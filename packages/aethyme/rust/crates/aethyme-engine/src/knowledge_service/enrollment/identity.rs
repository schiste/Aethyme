use super::*;

fn entropy() -> Option<[u8; 10]> {
    #[cfg(unix)]
    {
        use std::io::Read;
        let mut bytes = [0; 10];
        std::fs::File::open("/dev/urandom")
            .ok()?
            .read_exact(&mut bytes)
            .ok()?;
        Some(bytes)
    }
    #[cfg(not(unix))]
    {
        None
    }
}

pub(in crate::knowledge_service) fn allocate(
    kind: Kind,
    slug: &str,
    used: &mut BTreeSet<String>,
) -> Result<String, &'static str> {
    domains::allocate(kind, slug, used, entropy)
        .map(|(id, _)| id)
        .map_err(|e| {
            if e == domains::Error::Invalid {
                "invalid"
            } else {
                "unavailable"
            }
        })
}
