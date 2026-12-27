//! Reading input and options.

use super::*;

pub(super) fn read_input(from: &str) -> Result<String, VerifyTargetsError> {
    if from == "-" {
        let mut input = String::new();
        std::io::stdin()
            .read_to_string(&mut input)
            .map_err(|error| VerifyTargetsError::Failed(format!("read stdin: {error}")))?;
        return Ok(input);
    }
    fs::read_to_string(from)
        .map_err(|error| VerifyTargetsError::Failed(format!("read --from {from}: {error}")))
}

pub(super) fn read_usize_option(
    args: &[String],
    flag: &str,
    default: usize,
) -> Result<usize, VerifyTargetsError> {
    match read_option(args, flag) {
        Ok(raw) => raw.parse::<usize>().map_err(|error| {
            VerifyTargetsError::BadUsage(format!("{flag} must be a number: {error}"))
        }),
        Err(_) => Ok(default),
    }
}

pub(super) fn read_option(args: &[String], flag: &str) -> Result<String, String> {
    args.windows(2)
        .find(|pair| pair[0] == flag)
        .map(|pair| pair[1].clone())
        .ok_or_else(|| format!("missing required option: {flag}"))
}

pub(super) fn contains_any(haystack: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| haystack.contains(needle))
}
