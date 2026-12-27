//! The marker-delimited shell shim the managed hooks carry.

use super::*;

/// The marker-delimited shim for one hook. Embeds the aethyme binary's
/// absolute path (captured at install time). The pre-commit shim blocks
/// on failure but degrades to warn-and-pass when the binary moved —
/// hooks must never brick commits. The post-commit shim is purely
/// informational and swallows everything.
/// POSIX-quote a value for embedding in the generated shims: single
/// quotes, with embedded single quotes as `'\''`. Every other byte is
/// inert — `$`, backticks, double quotes, and backslashes in an install
/// path must never be shell-expanded when the hook runs.
pub(super) fn sh_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

pub(super) fn hook_parts(hook: &str) -> Result<(&'static str, Vec<String>, bool), HooksError> {
    match hook {
        "pre-commit" => Ok(("broker hooks", vec!["pre-commit".into()], false)),
        "post-commit" => Ok(("broker hooks", vec!["post-commit".into()], false)),
        "pre-push" => Ok(("broker hooks", vec!["pre-push".into()], true)),
        other => Err(HooksError::InvalidHook {
            hook: other.to_string(),
        }),
    }
}

/// The command body shared by the installed marker and an external snippet.
/// Keeping this as one renderer makes the invocation line a contract rather
/// than two templates that can drift apart.
pub(super) fn hook_invocation(hook: &str) -> Result<String, HooksError> {
    hook_parts(hook)?;
    Ok(match hook {
        "pre-commit" => {
            "if [ -x \"$AETHYME\" ]; then\n    \
             \"$AETHYME\" broker hooks pre-commit || exit $?\n\
         else\n    \
             echo \"aethyme hooks: $AETHYME missing — skipping pre-commit gates\" >&2\n\
         fi"
            .to_string()
        }
        "pre-push" => {
            "if [ -x \"$AETHYME\" ]; then\n    \
             \"$AETHYME\" broker hooks pre-push \"$@\" || exit $?\n\
         else\n    \
             echo \"aethyme hooks: $AETHYME missing — refusing protected push until the paired binary is restored\" >&2\n    \
             exit 1\n\
         fi"
            .to_string()
        }
        "post-commit" => {
            "if [ -x \"$AETHYME\" ]; then\n    \
                 \"$AETHYME\" broker hooks post-commit || true\n\
             fi"
            .to_string()
        }
        _ => unreachable!("hook_parts validated the hook"),
    })
}

pub(super) fn hook_block(hook: &str, binary: &Path) -> Result<String, HooksError> {
    let bin = sh_quote(&binary.display().to_string());
    let invoke = hook_invocation(hook)?;
    Ok(format!(
        "{MARKER_BEGIN}\n\
         # Managed by `aethyme broker advanced hooks install` — edits inside the markers are overwritten.\n\
         AETHYME={bin}\n\
         {invoke}\n\
         {MARKER_END}\n"
    ))
}
