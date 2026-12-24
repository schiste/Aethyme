//! Parsing the arguments of `contribution revise`.

use super::*;

pub(super) struct ParsedArgs<'a> {
    pub(super) operation_id: OperationId,
    pub(super) brief_file: Option<&'a str>,
    pub(super) file_operations: Option<&'a str>,
    pub(super) depends_on: Option<Vec<RecordId>>,
}

pub(super) fn parse_args<'a>(rest: &'a [&'a str]) -> Result<ParsedArgs<'a>, Failure> {
    let mut operation = None;
    let mut brief_file = None;
    let mut file_operations = None;
    let mut depends_on = Vec::new();
    let mut clear_dependencies = false;
    let mut index = 0;

    while index < rest.len() {
        let flag = rest[index];
        match flag {
            "--operation" => {
                if operation.is_some() {
                    return Err(Failure::usage("duplicate --operation"));
                }
                let value = argument_value(rest, &mut index, flag)?;
                operation =
                    Some(OperationId::parse(value).map_err(|error| {
                        Failure::usage(format!("invalid --operation: {error}"))
                    })?);
            }
            "--brief-file" => {
                if brief_file.is_some() {
                    return Err(Failure::usage("duplicate --brief-file"));
                }
                brief_file = Some(argument_value(rest, &mut index, flag)?);
            }
            "--file-operations" => {
                if file_operations.is_some() {
                    return Err(Failure::usage("duplicate --file-operations"));
                }
                file_operations = Some(argument_value(rest, &mut index, flag)?);
            }
            "--depends-on" => {
                if depends_on.len() >= MAX_DEPENDENCIES {
                    return Err(Failure::usage("too many --depends-on values"));
                }
                let value = argument_value(rest, &mut index, flag)?;
                let record_id = RecordId::parse(value).map_err(|error| {
                    Failure::refused(
                        "invalid_record_id",
                        format!("{value}: {error}"),
                        "pass a valid immutable dependency RecordId",
                    )
                })?;
                if depends_on
                    .iter()
                    .any(|existing: &RecordId| existing == &record_id)
                {
                    return Err(Failure::usage(format!(
                        "duplicate --depends-on value {value}"
                    )));
                }
                depends_on.push(record_id);
            }
            "--clear-dependencies" => {
                if clear_dependencies {
                    return Err(Failure::usage("duplicate --clear-dependencies"));
                }
                clear_dependencies = true;
                index += 1;
            }
            unexpected if unexpected.starts_with("--") => {
                return Err(Failure::usage(format!("unknown flag {unexpected}")));
            }
            _ => return Err(Failure::usage("unexpected positional argument")),
        }
    }

    if clear_dependencies && !depends_on.is_empty() {
        return Err(Failure::usage(
            "--clear-dependencies cannot be combined with --depends-on",
        ));
    }
    let operation_id = operation.ok_or_else(|| Failure::usage("--operation <id> is required"))?;
    let depends_on = if clear_dependencies {
        Some(Vec::new())
    } else if depends_on.is_empty() {
        None
    } else {
        Some(depends_on)
    };
    Ok(ParsedArgs {
        operation_id,
        brief_file,
        file_operations,
        depends_on,
    })
}

fn argument_value<'a>(rest: &'a [&str], index: &mut usize, flag: &str) -> Result<&'a str, Failure> {
    let value = rest
        .get(*index + 1)
        .copied()
        .filter(|value| !value.starts_with("--"))
        .ok_or_else(|| Failure::usage(format!("{flag} needs a value")))?;
    *index += 2;
    Ok(value)
}

pub(super) fn read_brief(path: &str) -> Result<Brief, Failure> {
    let bytes =
        super::super::read_capped(path, super::super::MAX_BRIEF_FILE_BYTES, "decision file")?;
    Brief::from_decision_file(&bytes).map_err(|errors| {
        Failure::refused(
            "invalid_brief",
            format!("{path}: {errors}"),
            "fix the decision file; the message lists every problem",
        )
    })
}
