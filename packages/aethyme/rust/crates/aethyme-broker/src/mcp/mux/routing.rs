use super::*;

impl Router {
    pub fn new() -> Self {
        Self {
            next: HUB_INITIALIZE_ID + 1,
            ..Self::default()
        }
    }

    pub(super) fn allocate(&mut self) -> u64 {
        let id = self.next;
        self.next += 1;
        id
    }

    /// Client requests waiting for the upstream.
    pub fn in_flight(&self) -> usize {
        self.pending.len()
    }

    /// This client's requests waiting for the upstream.
    pub fn client_in_flight(&self, client: ClientId) -> usize {
        self.per_client.get(&client).copied().unwrap_or(0)
    }
}
