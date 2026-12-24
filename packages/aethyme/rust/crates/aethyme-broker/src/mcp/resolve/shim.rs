use super::*;

/// What a pnpm-style shim runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShimTarget {
    pub target: PathBuf,
    pub node_path: Option<String>,
}

/// Read a package-manager shell shim (the shape pnpm writes into
/// `node_modules/.bin`) to its target. `None` for anything that is not
/// exactly that shape: such a shim is kept and run as it is.
pub fn parse_node_shim(text: &str, shim_dir: &Path) -> Option<ShimTarget> {
    if text.len() > 16 * 1024 {
        return None;
    }
    // `"$basedir/<relative>" "$@"`: the script both exec lines run.
    let script_of = |rest: &str| -> Option<String> {
        let words: Vec<&str> = rest.split_whitespace().collect();
        let [script, "\"$@\""] = words.as_slice() else {
            return None;
        };
        let relative = script
            .strip_prefix("\"$basedir/")
            .and_then(|value| value.strip_suffix('"'))?;
        let safe = !relative.contains('$')
            && !relative.contains('`')
            && !relative.contains('\\')
            && valid_shim_relative(relative);
        safe.then(|| relative.to_string())
    };
    let mut node_target: Option<String> = None;
    let mut local_target: Option<String> = None;
    let mut node_path = None;
    for (index, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if index == 0 && line.starts_with("#!") {
            continue;
        }
        if line.is_empty()
            || line.starts_with('#')
            || line.starts_with("basedir=")
            || line.starts_with("case ")
            || line == "esac"
            || (line.starts_with('*') && line.ends_with(";;"))
            || line.starts_with("if [ ")
            || line == "else"
            || line == "fi"
        {
            continue;
        }
        if let Some(value) = line.strip_prefix("export NODE_PATH=") {
            let value = value.trim_matches('"');
            if node_path.is_none() {
                // The first form is the one used when the caller has none.
                if value.contains('$') || value.contains('`') {
                    return None;
                }
                node_path = Some(value.to_string());
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("exec \"$basedir/node\" ") {
            if local_target.is_some() {
                return None;
            }
            local_target = Some(script_of(rest)?);
            continue;
        }
        if let Some(rest) = line.strip_prefix("exec node ") {
            if node_target.is_some() {
                return None;
            }
            node_target = Some(script_of(rest)?);
            continue;
        }
        return None;
    }
    let relative = node_target?;
    // Both branches must run the same script.
    if local_target.is_some_and(|local| local != relative) {
        return None;
    }
    let target = shim_dir.join(&relative);
    // The script must stay inside the node_modules directory holding the shim.
    let modules = shim_dir.parent()?.canonicalize().ok()?;
    let resolved = target.canonicalize().ok()?;
    (resolved.is_file() && resolved.starts_with(&modules))
        .then_some(ShimTarget { target, node_path })
}

/// A shim's script path: exactly one leading `../` (out of `.bin` into
/// `node_modules`), then plain components with no `..`.
pub(super) fn valid_shim_relative(relative: &str) -> bool {
    let Some(rest) = relative.strip_prefix("../") else {
        return false;
    };
    !rest.is_empty()
        && rest
            .split('/')
            .all(|part| !part.is_empty() && part != ".." && part != ".")
}
