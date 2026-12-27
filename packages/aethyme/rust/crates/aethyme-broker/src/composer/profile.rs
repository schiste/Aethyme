//! The merge profile a composition runs under.

use super::*;

impl MergeProfile<'_> {
    pub(super) fn name(&self) -> &'static str {
        if self.engine.is_some() {
            structural::HTML_PROFILE
        } else if self.accepted_baseline.is_some() {
            "aethyme.compose.git-merge-file/accepted-baseline-v0"
        } else {
            PROVISIONAL_TEXT_PROFILE
        }
    }

    pub(super) fn mode(&self) -> CompositionMode {
        let structural = self
            .observations
            .iter()
            .filter(|o| {
                matches!(
                    o.method,
                    MergeMethod::StructuredResolution | MergeMethod::FullyStructured
                )
            })
            .count();
        if structural == 0 {
            CompositionMode::Text
        } else if self.text_merges > 0 || structural < self.observations.len() {
            CompositionMode::Hybrid
        } else {
            CompositionMode::Structural
        }
    }
}

pub fn compose_structural(
    store: &mut CollaborationStore,
    repo: &Path,
    request: &CompositionRequest,
    engine: &MergirafEngine,
) -> Result<StructuralComposition, ComposeError> {
    let mut profile = MergeProfile {
        engine: Some(engine),
        observations: Vec::new(),
        text_merges: 0,
        accepted_baseline: None,
    };
    let composition = compose_inner(
        store,
        repo,
        request,
        CompositionInputs {
            deliveries: &request.deliveries,
            recomposition: None,
            revision_bindings: None,
            seeded_conflict: None,
        },
        None,
        &mut profile,
    )?;
    Ok(StructuralComposition {
        composition,
        observations: profile.observations,
    })
}

/// Capture the exact provisional text profile and engine versions used by
/// Local when it freezes the immutable source for a conflict request.
pub(crate) fn provisional_text_profile_pins() -> Result<ProvisionalTextProfilePins, ComposeError> {
    Ok(ProvisionalTextProfilePins {
        profile: PROVISIONAL_TEXT_PROFILE.into(),
        engine: "git merge-file".into(),
        version: git_version()?,
        diff: DIFF_ENGINE.into(),
        move_window: MOVE_WINDOW,
    })
}
