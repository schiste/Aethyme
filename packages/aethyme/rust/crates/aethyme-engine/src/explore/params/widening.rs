//! Widening parameters for detail and disclosure levels.

use super::*;

impl Detail {
    /// Apply detail-level overrides to params. Standard widens caps
    /// roughly 2x; Full widens 4x. Compact uses the user-provided
    /// (or default) values unchanged.
    ///
    /// We widen the *existing* evidence caps rather than emitting
    /// new fields (the way Python's `--detail standard` does with
    /// `output_adapters` etc.) because the agent flow rarely needs
    /// the verbose envelope — what helps is more candidates to
    /// triage. Output_adapters and observability stay compact-shaped.
    ///
    /// Why 2x (not Python's ~5x) at standard: the predecessor Python
    /// `_task_localization_detail_defaults` jumped `max_answer_items`
    /// from 5 (compact) to 24 (standard) — a 4.8x widening. We picked
    /// 2x because the 2026-05-07 evals (GRC + MediaWiki bug-fix-1)
    /// showed agents triage well with 10 candidates at standard;
    /// pushing to ~22 inflates response tokens without observable
    /// quality gain. Callers needing the wider pool can ask for
    /// `--detail full` (4x) or set `--max-answer-items` explicitly.
    /// This is a deliberate divergence from the Python predecessor,
    /// not an oversight (cleanup ladder #5 / project_native_explore_parity_2026_05_07.md).
    pub fn apply_param_widening(&self, params: &mut ExploreParams) {
        let factor: usize = match self {
            Detail::Compact => return,
            Detail::Standard => 2,
            Detail::Full => 4,
        };
        params.max_answer_items = params.max_answer_items.saturating_mul(factor);
        params.max_symbol_queries = params.max_symbol_queries.saturating_mul(factor);
        params.max_symbol_results = params.max_symbol_results.saturating_mul(factor);
        params.max_symbol_files = params.max_symbol_files.saturating_mul(factor);
        params.max_text_files = params.max_text_files.saturating_mul(factor);
        params.max_text_line_refs = params.max_text_line_refs.saturating_mul(factor);
        params.max_filename_hints = params.max_filename_hints.saturating_mul(factor);
    }
}

impl ExploreParams {
    /// Apply the disclosure-level table to the existing param fields.
    ///
    /// When `depth` is `Some(N)` (0..=3), this reads
    /// `DISCLOSURE_LEVELS[N]` and writes the corresponding caps into
    /// `max_answer_items`, `max_text_line_refs`, and the deeper
    /// per-knob fields. Existing non-cap fields (callsite, filename
    /// hints) are scaled proportionally so a depth=0 call doesn't
    /// pay for a wide callsite expansion that contradicts its budget.
    ///
    /// `depth` values outside 0..=3 are clamped to the nearest valid
    /// rung so callers can pass user-supplied integers without an
    /// explicit validation step. The clamping is silent because the
    /// CLI binary validates earlier; this method's robustness is
    /// belt-and-braces for embedded callers (Python via PyO3, future
    /// MCP wiring).
    pub fn apply_disclosure_level(&mut self) {
        let Some(raw_depth) = self.depth else {
            return;
        };
        let depth = (raw_depth as usize).min(DISCLOSURE_LEVELS.len() - 1);
        let level = DISCLOSURE_LEVELS[depth];

        self.max_answer_items = level.max_items;

        // Snippet inclusion gates `max_text_line_refs`. Levels without
        // snippets get 0 line_refs (no excerpts in evidence); levels
        // with snippets get a proportional cap (1 ref at depth=1
        // signature-only, more at higher rungs).
        if level.include_snippets {
            self.max_text_line_refs = match raw_depth {
                2 => 4,
                3 => 10,
                _ => 2,
            };
        } else {
            // depth=0 strips line_refs entirely (just paths/names).
            // depth=1 keeps 1 line_ref to surface the signature
            // line — that's the "+ signatures" promise.
            self.max_text_line_refs = if level.include_signatures { 1 } else { 0 };
        }

        // Cap downstream knobs so they don't crowd the budget.
        // Symbol files / filename hints / callsite expansion all
        // contribute to answer fan-out; scale them down at low depth.
        self.max_symbol_files = self.max_symbol_files.min(level.max_items);
        self.max_text_files = self.max_text_files.min(level.max_items);
        self.max_filename_hints = match raw_depth {
            0 => 0,
            1 => 2,
            _ => self.max_filename_hints,
        };

        // Callsite expansion is deeper than the depth 0/1 contract and
        // only meaningful when the agent is actively closing a loop.
        // Disable below depth=2.
        if raw_depth < 2 {
            self.max_callsite_symbols = 0;
            self.max_callsite_results = 0;
        }
    }
}
