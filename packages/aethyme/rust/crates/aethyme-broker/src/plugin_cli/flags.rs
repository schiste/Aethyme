//! Reading the plugin command's flags.

use super::*;

pub(super) fn selected_surfaces(args: &[String]) -> Result<Vec<Surface>, String> {
    let Some(value) = flag_value(args, "--surface") else {
        return Ok(Surface::ALL.to_vec());
    };
    if value == "all" {
        return Ok(Surface::ALL.to_vec());
    }
    Surface::parse(&value)
        .map(|surface| vec![surface])
        .ok_or_else(|| format!("unknown surface '{value}'; expected codex, claude, or all"))
}

pub(super) fn flag_value(args: &[String], flag: &str) -> Option<String> {
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == flag {
            return iter.next().cloned();
        }
        if let Some(value) = arg.strip_prefix(&format!("{flag}=")) {
            return Some(value.to_string());
        }
    }
    None
}

pub(super) fn has_flag(args: &[String], flag: &str) -> bool {
    args.iter().any(|arg| arg == flag)
}
