//! Paging through closed sessions.

use super::*;

/// One complete circular lap, fetched in bounded pages. Querying the next page
/// is deferred until the caller has checked its deadline. The durable cursor
/// advances only when a candidate is actually taken by the caller.
pub(in super::super) struct ClosedSessionPages {
    pub(in super::super) start: i64,
    pub(in super::super) after: i64,
    pub(in super::super) wrapped: bool,
    pub(in super::super) only: Option<i64>,
    pub(in super::super) high_water: Option<i64>,
    pub(in super::super) done: bool,
}

impl ClosedSessionPages {
    pub(in super::super) fn new(cursor: i64, only: Option<i64>) -> Self {
        let start = cursor.max(0);
        Self {
            start,
            after: only.map_or(start, |id| id.saturating_sub(1)),
            wrapped: only.is_some(),
            only,
            high_water: None,
            done: false,
        }
    }

    pub(in super::super) fn next_page(
        &mut self,
        store: &crate::BrokerStore,
    ) -> Result<Vec<crate::Session>, crate::BrokerError> {
        if self.done {
            return Ok(Vec::new());
        }
        let high_water = match self.high_water {
            Some(id) => id,
            None => {
                let id = match self.only {
                    Some(id) => id,
                    None => store.cleaned_session_max_id()?,
                };
                self.high_water = Some(id);
                id
            }
        };
        loop {
            let through = self.only.unwrap_or(if self.wrapped {
                self.start.min(high_water)
            } else {
                high_water
            });
            let page = store.cleaned_session_page(self.after, Some(through), 32)?;
            if let Some(last) = page.last() {
                self.after = last.id;
                return Ok(page);
            }
            if self.wrapped || self.start == 0 {
                self.done = true;
                return Ok(Vec::new());
            }
            self.wrapped = true;
            self.after = 0;
        }
    }
}
