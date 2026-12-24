//! One bounded scan of every provider.

use super::*;

/// Every transcript of the enabled providers. Reads directories only; opens
/// no file.
pub(crate) fn scan(layout: &Layout, providers: &[Provider]) -> Scan {
    let mut scan = Scan::default();
    let mut walker = Walker {
        scan: &mut scan,
        visited: 0,
    };
    for provider in providers {
        match provider {
            Provider::Codex => {
                if let (Some(sessions), Some(archived)) =
                    (layout.codex_sessions(), layout.codex_archived())
                {
                    walker.codex_sessions(&sessions, &archived, 0);
                    walker.codex_archived(&archived);
                }
            }
            Provider::Claude => {
                if let Some(projects) = layout.claude_projects() {
                    let archive = layout.claude_archive();
                    walker.claude_projects(&projects, &archive);
                    walker.claude_archive_temps(&archive);
                }
            }
        }
    }
    scan
}
