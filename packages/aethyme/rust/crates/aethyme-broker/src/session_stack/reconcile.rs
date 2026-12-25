//! Re-reading the parents of stacked sessions.

use super::*;

impl Broker {
    /// Re-read one stacked session's parent and act on what changed. `Ok(None)`
    /// when the session is not stacked or nothing changed.
    pub(crate) fn refresh_session_stack(
        &mut self,
        session_id: i64,
        reader: &dyn PullRequestReader,
    ) -> Result<Option<String>, String> {
        let Some(stack) = self
            .store_ref()
            .session_stack(session_id)
            .map_err(|error| error.to_string())?
        else {
            return Ok(None);
        };
        self.reconcile_stacked_child(&stack, reader)
    }

    /// Re-read the parent of every open child of `parent_session_id`.
    /// Returns one line per failure.
    pub(crate) fn reconcile_stack_children(
        &mut self,
        parent_session_id: i64,
        reader: &dyn PullRequestReader,
    ) -> Vec<String> {
        let children = match self.store_ref().session_stack_children(parent_session_id) {
            Ok(children) => children,
            Err(error) => return vec![error.to_string()],
        };
        self.reconcile_stacks(children, reader)
    }

    /// Re-read the parent of every open stacked session still on its parent
    /// branch: the background worker's pass. Returns one line per failure.
    pub(crate) fn reconcile_open_session_stacks(
        &mut self,
        reader: &dyn PullRequestReader,
    ) -> Vec<String> {
        let stacks = match self.store_ref().open_session_stacks() {
            Ok(stacks) => stacks,
            Err(error) => return vec![error.to_string()],
        };
        self.reconcile_stacks(stacks, reader)
    }

    fn reconcile_stacks(
        &mut self,
        stacks: Vec<SessionStack>,
        reader: &dyn PullRequestReader,
    ) -> Vec<String> {
        let mut failures = Vec::new();
        for stack in stacks {
            let open = self
                .store_ref()
                .session(stack.session_id)
                .is_ok_and(|session| !session.status.is_closed());
            if !open || stack.base_branch != stack.parent_branch {
                continue;
            }
            if let Err(error) = self.reconcile_stacked_child(&stack, reader) {
                failures.push(format!("session {}: {error}", stack.session_id));
            }
        }
        failures
    }
}
