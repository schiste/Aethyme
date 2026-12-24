//! Reading decision files and brief records.

use super::*;

impl Brief {
    /// Read an agent's decision file. Unknown members are refused.
    pub fn from_decision_file(input: &[u8]) -> Result<Self, BriefErrors> {
        let object = match canonical_json::parse(input) {
            Ok(Value::Object(object)) => object,
            Ok(_) => return Err(BriefError::at("", BriefErrorKind::NotAnObject).into()),
            Err(error) => return Err(BriefError::at("", BriefErrorKind::Json(error)).into()),
        };
        let mut errors = Vec::new();
        for (name, _) in object.iter() {
            if name != "intent" && name != "decisions" && !LIST_FIELDS.contains(&name) {
                errors.push(BriefError::at(name, BriefErrorKind::UnknownField));
            }
        }
        let brief = read_fields(|name| object.get(name), false, &mut errors);
        finish(brief, errors)
    }

    /// Read a brief record, checking the record rules, the token profile and
    /// every brief rule. Returns the brief and the record's ID.
    pub fn from_record(input: &[u8]) -> Result<(Self, RecordId), BriefErrors> {
        if input.len() > MAX_BRIEF_RECORD_BYTES {
            return Err(BriefError::at("", BriefErrorKind::RecordTooLarge).into());
        }
        let record = Record::decode(input, &[&BRIEF_SCHEMA])
            .map_err(|error| BriefError::at("", BriefErrorKind::Record(error)))?;
        match record.get("token_profile") {
            Some(Value::String(profile)) if profile == TOKEN_PROFILE => {}
            other => {
                let profile = match other {
                    Some(Value::String(profile)) => profile.clone(),
                    _ => String::new(),
                };
                return Err(BriefError::at(
                    "token_profile",
                    BriefErrorKind::UnsupportedProfile { profile },
                )
                .into());
            }
        }
        let mut errors = Vec::new();
        let brief = read_fields(|name| record.get(name), true, &mut errors);
        finish(brief, errors).map(|brief| (brief, record.id()))
    }
}

fn finish(brief: Brief, mut errors: Vec<BriefError>) -> Result<Brief, BriefErrors> {
    // Shape errors first; content rules only make sense on a well-formed brief.
    if errors.is_empty() {
        errors = brief.validate();
    }
    if errors.is_empty() {
        Ok(brief)
    } else {
        Err(BriefErrors(errors))
    }
}
