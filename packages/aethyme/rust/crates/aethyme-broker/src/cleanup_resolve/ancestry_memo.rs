//! Ancestry answers remembered while planning.

use super::*;

/// A memo scoped to one captured retirement-planning context. Its keys are
/// exact commit IDs, so results cannot leak across plans or changing refs.
/// Apply-time validation deliberately uses the uncached Git helper below.
#[derive(Default)]
pub(crate) struct PlanAncestryMemo {
    pub(super) delivery_targets: Vec<String>,
    pub(super) deadline: Option<Instant>,
    pub(super) results: RefCell<HashMap<(String, String), bool>>,
}

impl PlanAncestryMemo {
    pub(super) fn for_delivery_targets(
        delivery_targets: &[String],
        deadline: Option<Instant>,
    ) -> Self {
        Self {
            delivery_targets: delivery_targets.to_vec(),
            deadline,
            results: RefCell::default(),
        }
    }

    pub(crate) fn check(
        &self,
        repository: &GitRepo,
        ancestor: &str,
        descendant: &str,
    ) -> Result<bool, String> {
        self.check_until(repository, ancestor, descendant, None)
    }

    pub(crate) fn check_until(
        &self,
        repository: &GitRepo,
        ancestor: &str,
        descendant: &str,
        deadline: Option<Instant>,
    ) -> Result<bool, String> {
        let deadline = match (self.deadline, deadline) {
            (Some(context), Some(call)) => Some(context.min(call)),
            (Some(context), None) => Some(context),
            (None, Some(call)) => Some(call),
            (None, None) => None,
        };
        if deadline.is_some_and(|deadline| Instant::now() >= deadline)
            || !self
                .delivery_targets
                .iter()
                .any(|target| target == descendant)
        {
            return repository
                .is_ancestor_checked(ancestor, descendant)
                .map_err(|error| error.to_string());
        }
        self.check_with(ancestor, descendant, || {
            repository
                .is_ancestor_checked(ancestor, descendant)
                .map_err(|error| error.to_string())
        })
    }

    pub(super) fn check_with(
        &self,
        ancestor: &str,
        descendant: &str,
        check: impl FnOnce() -> Result<bool, String>,
    ) -> Result<bool, String> {
        let key = (ancestor.to_owned(), descendant.to_owned());
        if let Some(result) = self.results.borrow().get(&key) {
            return Ok(*result);
        }

        match check() {
            Ok(result) => {
                self.results.borrow_mut().insert(key, result);
                Ok(result)
            }
            Err(error) => Err(error),
        }
    }
}
