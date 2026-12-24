//! Recognising browsers and the orphans tools leave.

use super::*;

/// Chrome, Chromium and "Chrome for Testing" processes, including helpers.
pub(crate) fn is_browser(command: &str) -> bool {
    let lower = command.to_ascii_lowercase();
    lower.contains("google chrome")
        || lower.contains("chromium")
        || lower.contains("chrome for testing")
        || lower.contains("headless_shell")
        || lower.contains("chrome-headless-shell")
        || lower.contains("chrome_crashpad_handler")
}

/// A browser that only an MCP browser tool would have started.
pub(super) fn is_tool_browser_orphan(command: &str) -> bool {
    let lower = command.to_ascii_lowercase();
    is_browser(command)
        && (lower.contains("ms-playwright")
            || lower.contains("chrome for testing")
            || lower.contains("headless_shell")
            || lower.contains("chrome-devtools-mcp")
            || lower.contains("mcp-chrome"))
}
