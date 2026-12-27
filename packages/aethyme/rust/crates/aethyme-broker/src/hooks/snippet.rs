//! The hook-manager fragment, and reading an invocation back from hook text.

use super::*;

/// Render the same invocation used by an installed hook without the ownership
/// markers. The resulting fragment can be pasted into Husky, lefthook, or a
/// similar manager; its runtime entry point retains the normal no-op behavior
/// when the checkout has no broker state.
pub fn snippet(hook: &str, binary: &Path) -> Result<HookSnippet, HooksError> {
    let (subcommand, arguments, forwards_hook_arguments) = hook_parts(hook)?;
    let binary_text = binary.display().to_string();
    let assignment = format!("AETHYME={}\n", sh_quote(&binary_text));
    let invoke = hook_invocation(hook)?;
    Ok(HookSnippet {
        schema_version: HOOK_SNIPPET_SCHEMA_VERSION,
        hook: hook.to_string(),
        snippet: format!("{assignment}{invoke}\n"),
        binary: binary_text,
        subcommand,
        arguments,
        forwards_hook_arguments,
    })
}

/// Extract the assignment emitted by [`snippet`]. This is deliberately a
/// narrow parser: status should only call a snippet stale when it can prove
/// which embedded binary it names, not when an arbitrary external shell file
/// happens to mention Aethyme.
pub(super) fn assigned_binary(text: &str) -> Option<PathBuf> {
    let value = text
        .lines()
        .map(str::trim)
        .find_map(|line| line.strip_prefix("AETHYME="))?
        .trim();
    if let Some(value) = value.strip_prefix('\'') {
        let mut output = String::new();
        let mut chars = value.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '\'' {
                if chars.peek() == Some(&'\\') {
                    chars.next();
                    if chars.next() == Some('\'') {
                        output.push('\'');
                        continue;
                    }
                }
                return Some(PathBuf::from(output));
            }
            output.push(ch);
        }
        return None;
    }
    value
        .split_whitespace()
        .next()
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

pub(super) fn contains_hook_invocation(text: &str, hook: &str) -> bool {
    let invocation = format!("broker hooks {hook}");
    text.lines().any(|line| {
        let trimmed = line.trim_start();
        !trimmed.starts_with('#') && trimmed.contains(&invocation)
    })
}
