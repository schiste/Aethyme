//! The shape and order rules of source changes.

use super::*;

pub(super) fn validate_changes(changes: &[Value]) -> Result<(), ContributionRevisionError> {
    let mut previous: Option<Vec<u8>> = None;
    for value in changes {
        let Value::Object(object) = value else {
            return Err(ContributionRevisionError::InvalidSourceChange);
        };
        const CHANGE_FIELDS: &[&str] = &[
            "before",
            "after",
            "relation",
            "derived_from",
            "possible_sources",
        ];
        if object
            .iter()
            .any(|(name, _)| !CHANGE_FIELDS.contains(&name))
        {
            return Err(ContributionRevisionError::InvalidSourceChange);
        }
        let relation_text = object_string(object, "relation")?;
        let relation = match relation_text {
            "same_path" => IdentityRelation::SamePath,
            "explicit_rename" => IdentityRelation::ExplicitRename,
            "explicit_copy" => IdentityRelation::ExplicitCopy,
            "explicit_split" => IdentityRelation::ExplicitSplit,
            "new" => IdentityRelation::New,
            "removed" => IdentityRelation::Removed,
            "uncertain_rename" => IdentityRelation::UncertainRename,
            _ => return Err(ContributionRevisionError::InvalidSourceChange),
        };
        let before = object_state(object, "before")?;
        let after = object_state(object, "after")?;
        let sources = object_ids(object, "derived_from")?;
        let possible = object_ids(object, "possible_sources")?;
        let shape_ok = match relation {
            IdentityRelation::SamePath => {
                matches!((&before, &after), (Some((before_path, _, before_id)), Some((after_path, _, after_id))) if before_path == after_path && before_id == after_id)
                    && sources.is_empty()
                    && possible.is_empty()
            }
            IdentityRelation::ExplicitRename => {
                matches!((&before, &after), (Some((before_path, _, before_id)), Some((after_path, _, after_id))) if before_path != after_path && before_id == after_id)
                    && sources.is_empty()
                    && possible.is_empty()
            }
            IdentityRelation::ExplicitCopy | IdentityRelation::ExplicitSplit => {
                before.is_none()
                    && after
                        .as_ref()
                        .is_some_and(|(_, _, after_id)| !sources.contains(after_id))
                    && !sources.is_empty()
                    && (relation != IdentityRelation::ExplicitCopy || sources.len() == 1)
                    && possible.is_empty()
            }
            IdentityRelation::New => {
                before.is_none() && after.is_some() && sources.is_empty() && possible.is_empty()
            }
            IdentityRelation::Removed => {
                before.is_some() && after.is_none() && sources.is_empty() && possible.is_empty()
            }
            IdentityRelation::UncertainRename => {
                before.is_none() && after.is_some() && sources.is_empty() && !possible.is_empty()
            }
        };
        if !shape_ok {
            return Err(ContributionRevisionError::InvalidSourceChange);
        }
        let path = after
            .as_ref()
            .or(before.as_ref())
            .expect("valid relations always contain a side")
            .0
            .clone();
        if previous.as_ref().is_some_and(|last| last >= &path) {
            return Err(ContributionRevisionError::NonCanonicalChangeOrder);
        }
        previous = Some(path);
    }
    Ok(())
}
