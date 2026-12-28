//! Parsing the command line.

use super::*;

mod empty;
mod limit_values;
mod operation_values;
mod review_values;
mod session_values;
mod switches;

use empty::empty_parsed;
use limit_values::{cleanup_limit, report_limit};
use operation_values::{chain_value, operation_value, request_value, watch_value};
use review_values::{file_value, issue_value, review_value, revision_value};
use session_values::{note_value, session_description, session_target};
use switches::{check_switch, cleanup_switch, output_switch, session_switch};

pub(super) fn parse(args: &[String]) -> Result<Parsed, UsageError> {
    let mut parsed = empty_parsed();
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg.starts_with('-') {
            parsed.given_flags.push(arg.clone());
        }
        match arg.as_str() {
            "--" => {
                parsed.exec_command = iter.cloned().collect();
                break;
            }
            "-h" | "--help" => return Err(UsageError::Help),
            flag if switch(&mut parsed, flag) => {}
            flag if value_flag(&mut parsed, flag, &mut iter)? => {}
            other if other.starts_with('-') => {
                return Err(UsageError::Message(format!("unknown flag {other}")));
            }
            positional => parsed.positional.push(positional.to_string()),
        }
    }
    Ok(parsed)
}

/// Set a flag that takes no value. False when `arg` is not one.
fn switch(parsed: &mut Parsed, arg: &str) -> bool {
    output_switch(parsed, arg)
        || session_switch(parsed, arg)
        || cleanup_switch(parsed, arg)
        || check_switch(parsed, arg)
}

/// Read a flag and its value. False, with nothing consumed, when `arg` is
/// not one.
fn value_flag(
    parsed: &mut Parsed,
    arg: &str,
    iter: &mut std::slice::Iter<'_, String>,
) -> Result<bool, UsageError> {
    Ok(session_target(parsed, arg, iter)?
        || session_description(parsed, arg, iter)?
        || note_value(parsed, arg, iter)?
        || operation_value(parsed, arg, iter)?
        || watch_value(parsed, arg, iter)?
        || chain_value(parsed, arg, iter)?
        || request_value(parsed, arg, iter)?
        || review_value(parsed, arg, iter)?
        || issue_value(parsed, arg, iter)?
        || revision_value(parsed, arg, iter)?
        || file_value(parsed, arg, iter)?
        || cleanup_limit(parsed, arg, iter)?
        || report_limit(parsed, arg, iter)?)
}

#[cfg(test)]
mod tests;
