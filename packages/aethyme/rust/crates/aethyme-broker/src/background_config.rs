//! Optional background jobs default to enabled. A bad switch must never
//! start a job or turn a successful foreground operation into a failure.
use std::ffi::OsStr;

fn parse(value: Option<&OsStr>) -> Option<bool> {
    let Some(value) = value else {
        return Some(true);
    };
    match value.to_str()?.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "on" => Some(true),
        "0" | "false" | "off" => Some(false),
        _ => None,
    }
}

pub(crate) fn enabled(name: &str) -> bool {
    parse(std::env::var_os(name).as_deref()).unwrap_or_else(|| {
        eprintln!(
            "warning: invalid {name}, expected 0/1, false/true or off/on. Skipping background work."
        );
        false
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn background_switches_are_explicit() {
        assert_eq!(parse(None), Some(true));
        for value in ["1", "TRUE", " on "] {
            assert_eq!(parse(Some(OsStr::new(value))), Some(true));
        }
        for value in ["0", "False", " off "] {
            assert_eq!(parse(Some(OsStr::new(value))), Some(false));
        }
        for value in ["", "2", "maybe"] {
            assert_eq!(parse(Some(OsStr::new(value))), None);
        }
    }

    #[cfg(unix)]
    #[test]
    fn non_unicode_does_not_enable_a_job() {
        use std::os::unix::ffi::OsStrExt;
        assert_eq!(parse(Some(OsStr::from_bytes(&[255]))), None);
    }
}
