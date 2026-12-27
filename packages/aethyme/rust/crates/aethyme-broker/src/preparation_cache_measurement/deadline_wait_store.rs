//! Beginning and ending the recorded deadline wait of a store.

use super::*;

impl Broker {
    /// The deadline record of the live store at `cache_root`/`repository`,
    /// whether or not its wait is over.
    pub(super) fn deadline_wait_of_store(
        &self,
        repository: &str,
        cache_root: &Path,
    ) -> Option<DeadlineWait> {
        let key = cache_root_key(cache_root);
        let wait = self.read_deadline_wait(&key)?;
        let store_identity = identity_digest(&cache_root.join(repository))?;
        wait.is_for(repository, &key, &store_identity)
            .then_some(wait)
    }

    /// Whether `request` waits after a deadline of a store that another one
    /// has replaced since. An absent or unreadable store is not another one.
    pub(super) fn deadline_wait_is_obsolete(
        &self,
        request: &SharedCacheMeasurementRequest,
        cache_root: &Path,
    ) -> bool {
        self.read_deadline_wait(&request.cache_root_key)
            .is_some_and(|wait| {
                request.retry_after_ms == Some(wait.until_ms)
                    && wait.repository == request.repository
                    && wait.cache_root_key == request.cache_root_key
                    && identity_digest(&cache_root.join(&request.repository))
                        .is_some_and(|live| live != wait.store_identity)
            })
    }

    /// A walk of `store_identity` reached its deadline at `now`: record and
    /// return how long the store waits.
    pub(super) fn begin_deadline_wait(
        &mut self,
        request: &SharedCacheMeasurementRequest,
        store_identity: &str,
        now: i64,
    ) -> i64 {
        let consecutive = self
            .read_deadline_wait(&request.cache_root_key)
            .filter(|wait| {
                wait.is_for(&request.repository, &request.cache_root_key, store_identity)
            })
            .map_or(1, |wait| wait.consecutive.saturating_add(1));
        let delay = deadline_wait_ms(consecutive);
        let wait = DeadlineWait {
            repository: request.repository.clone(),
            cache_root_key: request.cache_root_key.clone(),
            store_identity: store_identity.to_string(),
            consecutive,
            until_ms: now.saturating_add(delay),
        };
        self.write_deadline_wait(&request.cache_root_key, Some(&wait));
        crate::phase_telemetry::add(
            "preparation_cache_measurement_deadline_wait_set",
            Duration::ZERO,
        );
        delay
    }

    /// The store `store_identity` under the cache root was rotated away or
    /// measured: its wait is over and its next deadline a first one. A wait
    /// of another repository, root or store stays.
    pub(in super::super) fn end_deadline_wait(
        &mut self,
        repository: &str,
        cache_root_key: &str,
        store_identity: Option<&str>,
    ) {
        let ended = store_identity.is_some_and(|identity| {
            self.read_deadline_wait(cache_root_key)
                .is_some_and(|wait| wait.is_for(repository, cache_root_key, identity))
        });
        if ended {
            self.write_deadline_wait(cache_root_key, None);
        }
    }
}
