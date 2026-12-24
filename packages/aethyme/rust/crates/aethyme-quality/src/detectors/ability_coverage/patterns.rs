//! Route and permission patterns.

use regex::Regex;
use std::sync::OnceLock;

pub(super) struct Patterns {
    pub(super) auth: Vec<Regex>,
    pub(super) permission: Vec<Regex>,
}

pub(super) fn patterns() -> &'static Patterns {
    static CELL: OnceLock<Patterns> = OnceLock::new();
    CELL.get_or_init(|| Patterns {
        auth: vec![
            Regex::new(r"@router\.(post|put|delete|patch)").unwrap(),
            Regex::new(r"Depends\(get_current_user\)").unwrap(),
            Regex::new(r"@require_auth").unwrap(),
            Regex::new(r"@login_required").unwrap(),
        ],
        permission: vec![
            Regex::new(r"can\(").unwrap(),
            Regex::new(r"check_permission").unwrap(),
            Regex::new(r"require_permission").unwrap(),
            Regex::new(r"@permission_required").unwrap(),
            Regex::new(r"has_permission").unwrap(),
            Regex::new(r"authorize\(").unwrap(),
        ],
    })
}
