//! The catalogue store times itself; fold its totals into the command's spans.
use super::RECORDED;
use aethyme_graph_storage::knowledge as store;

pub(crate) fn catalogue() {
    RECORDED.with_borrow_mut(|recorded| recorded.extend(store::take_timings()));
}
