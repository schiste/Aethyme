//! Blast radius and activation.

use super::*;

pub(super) fn file_content(fc: &FileContent) -> String {
    format!(
        "{{\"path\":{},\"content\":{},\"start_line\":{},\"end_line\":{},\"total_lines\":{},\"reason\":{}}}",
        string(&fc.path),
        string(&fc.content),
        fc.start_line,
        fc.end_line,
        fc.total_lines,
        string(&fc.reason)
    )
}

pub(super) fn risk_flag(flag: &RiskFlag) -> String {
    format!(
        "{{\"scope\":{},\"area\":{},\"level\":{},\"reason\":{}}}",
        string(&flag.scope),
        string(&risk_area(&flag.area)),
        string(risk_level(&flag.level)),
        string(&flag.reason)
    )
}
