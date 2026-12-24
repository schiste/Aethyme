//! Widening parameters for detail and disclosure levels.

use super::*;

impl Intent {
    pub fn as_str(&self) -> &'static str {
        match self {
            Intent::TaskLocalization => "task_localization_query",
            Intent::BehaviorLocalization => "behavior_localization_query",
        }
    }

    /// Apply intent-specific overrides to params. behavior_localization
    /// widens the search: more text candidates, more callsite breadth.
    /// Mirrors Python's behavior_params dict in cli.py:432-436.
    pub fn apply_param_defaults(&self, params: &mut ExploreParams) {
        match self {
            Intent::TaskLocalization => {}
            Intent::BehaviorLocalization => {
                if params.max_text_files < 10 {
                    params.max_text_files = 10;
                }
                if params.max_filename_hints < 5 {
                    params.max_filename_hints = 5;
                }
                // Also expand symbol coverage — change tasks need to
                // see more candidate sites.
                if params.max_symbol_files < 12 {
                    params.max_symbol_files = 12;
                }
            }
        }
    }

    /// Heuristic intent selection from request text.
    ///
    /// Returns `BehaviorLocalization` when the request opens with a
    /// change-task verb ("add", "implement", "fix", etc.) within the
    /// first 10 tokens — that's where intent verbs front-load.
    /// Otherwise returns `TaskLocalization`.
    ///
    /// Cost asymmetry: this heuristic intentionally leans toward
    /// `BehaviorLocalization` when uncertain. Picking behavior when
    /// the user wanted task only costs a slightly wider search;
    /// picking task when the user wanted behavior costs missed
    /// candidate sites — a real quality regression. The signal-set
    /// is conservative (only confident change-verbs) but the bias
    /// is to surface change-shape evidence when it's plausible.
    ///
    /// Currently opt-in via `--intent auto` from the CLI; the
    /// default stays at `TaskLocalization` for back-compat. Once
    /// evals validate the heuristic's hit rate on real requests,
    /// this can become the default.
    pub fn auto_select(request: &str) -> Self {
        const CHANGE_VERBS: &[&str] = &[
            // Additive
            "add",
            "adds",
            "adding",
            "implement",
            "implements",
            "implementing",
            "introduce",
            "introduces",
            "introducing",
            "create",
            "creates",
            "creating",
            "build",
            "builds",
            "building",
            "wire",
            "wires",
            "wiring",
            // Modifying
            "modify",
            "modifies",
            "modifying",
            "edit",
            "edits",
            "editing",
            "change",
            "changes",
            "changing",
            "update",
            "updates",
            "updating",
            "tweak",
            "tweaks",
            // Restructuring
            "refactor",
            "refactors",
            "refactoring",
            "restructure",
            "restructures",
            "restructuring",
            "rewrite",
            "rewrites",
            "rewriting",
            "rename",
            "renames",
            "renaming",
            "extract",
            "extracts",
            "extracting",
            // Fixing
            "fix",
            "fixes",
            "fixing",
            "repair",
            "repairs",
            "repairing",
            "resolve",
            "resolves",
            "resolving",
            "patch",
            "patches",
            "patching",
            // Removing
            "remove",
            "removes",
            "removing",
            "delete",
            "deletes",
            "deleting",
            "drop",
            "drops",
            "dropping",
            "deprecate",
            "deprecates",
            "deprecating",
            "retire",
            "retires",
            "retiring",
            // Migrating
            "migrate",
            "migrates",
            "migrating",
            "port",
            "ports",
            "porting",
            "convert",
            "converts",
            "converting",
        ];
        let lower = request.to_ascii_lowercase();
        // Look only at the first ~10 tokens — verbs front-load.
        let token_iter = lower
            .split(|c: char| {
                c.is_whitespace() || matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | '"' | '\'')
            })
            .filter(|s| !s.is_empty())
            .take(10);
        for token in token_iter {
            if CHANGE_VERBS.contains(&token) {
                return Intent::BehaviorLocalization;
            }
        }
        Intent::TaskLocalization
    }
}
