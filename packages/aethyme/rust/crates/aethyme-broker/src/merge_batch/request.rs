//! Parsing a batch request.

use super::*;

pub(super) fn object_id(value: &str) -> bool {
    matches!(value.len(), 40 | 64) && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

impl BatchRequest {
    pub(crate) fn parse(base: &str, members: &[String]) -> Option<Self> {
        if !object_id(base) || !(2..=MAX_BATCH_MEMBERS).contains(&members.len()) {
            return None;
        }
        let mut ids = BTreeSet::new();
        let mut heads = BTreeSet::new();
        let members = members
            .iter()
            .map(|value| {
                let (id, head) = value.split_once('=')?;
                let id: i64 = id.parse().ok()?;
                let head = head.to_ascii_lowercase();
                (id > 0 && object_id(&head) && ids.insert(id) && heads.insert(head.clone()))
                    .then_some(BatchMember {
                        session_id: id,
                        head,
                    })
            })
            .collect::<Option<_>>()?;
        Some(Self {
            base: base.to_ascii_lowercase(),
            members,
        })
    }
}
