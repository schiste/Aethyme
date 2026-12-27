//! Flag parsing for `explore`.

// Minimal flag helpers, local to this module so both binaries share one
// parsing behavior for explore without depending on bin-side helpers.

pub(super) fn read_option(args: &[String], flag: &str) -> Result<String, String> {
    args.windows(2)
        .find(|pair| pair[0] == flag)
        .map(|pair| pair[1].clone())
        .ok_or_else(|| format!("missing required option: {flag}"))
}

pub(super) fn read_options(args: &[String], flag: &str) -> Vec<String> {
    args.windows(2)
        .filter(|pair| pair[0] == flag)
        .map(|pair| pair[1].clone())
        .collect()
}

pub(super) fn has_flag(args: &[String], flag: &str) -> bool {
    args.iter().any(|arg| arg == flag)
}

pub(super) fn has_flag_value(args: &[String], flag: &str) -> bool {
    read_option(args, flag).is_ok()
}
