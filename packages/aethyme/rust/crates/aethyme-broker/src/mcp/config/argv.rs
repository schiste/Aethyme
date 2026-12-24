use super::*;

/// Why `argv` does not satisfy `required` (`require_argv`): an element
/// missing, or turned back off by a later element. `None` when it does.
pub fn required_argv_problem(
    argv: &[String],
    required: &[String],
) -> Option<(&'static str, String)> {
    if let Some(missing) = required.iter().find(|element| !argv.contains(element)) {
        return Some((
            "missing_required_argument",
            format!(
                "argv must contain {missing:?} (listed in require_argv); it was removed or \
                 changed, so the server would no longer run as its owner requires"
            ),
        ));
    }
    for element in required {
        let position = argv.iter().position(|candidate| candidate == element);
        let contradicted = position.and_then(|position| {
            argv[position + 1..]
                .iter()
                .find(|later| contradicts(element, later))
        });
        if let Some(contradiction) = contradicted {
            return Some((
                "contradicted_required_argument",
                format!(
                    "argv contains {element:?} (listed in require_argv) but later turns it off \
                     with {contradiction:?}"
                ),
            ));
        }
    }
    None
}

/// A later element of `argv` that switches a required `--flag` back off.
pub(super) fn contradicts(required: &str, element: &str) -> bool {
    let Some(name) = required.strip_prefix("--") else {
        return false;
    };
    if element == format!("--no-{name}") {
        return true;
    }
    element
        .strip_prefix(required)
        .and_then(|rest| rest.strip_prefix('='))
        .is_some_and(|value| {
            matches!(
                value.to_ascii_lowercase().as_str(),
                "false" | "0" | "no" | "off"
            )
        })
}

/// Path-like values in `argv`: absolute elements, relative ones containing a
/// `/` (resolved against `base`), and the value of `--option=<path>`.
pub fn path_like_arguments(argv: &[String], base: Option<&Path>) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for element in argv {
        let mut values = vec![element.as_str()];
        if element.starts_with('-')
            && let Some((_, value)) = element.split_once('=')
        {
            values.push(value);
        }
        for value in values {
            let path = Path::new(value);
            if path.is_absolute() {
                found.push(canonical_or_lexical(path));
            } else if value.contains('/')
                && !value.starts_with('-')
                && let Some(base) = base
            {
                found.push(canonical_or_lexical(&base.join(path)));
            }
        }
    }
    found
}
