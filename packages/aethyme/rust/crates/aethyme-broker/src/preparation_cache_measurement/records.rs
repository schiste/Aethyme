//! Reading and writing the stored measurement records.

use super::*;

impl Broker {
    pub(super) fn read_measurement_request(
        &self,
    ) -> (Option<String>, Option<SharedCacheMeasurementRequest>) {
        let raw = self.store_ref().meta_get(REQUEST_KEY).ok().flatten();
        let request = parse(raw.as_deref());
        (raw, request)
    }

    pub(super) fn read_measurement_result(
        &self,
    ) -> (Option<String>, Option<SharedCacheMeasurement>) {
        let raw = self.store_ref().meta_get(RESULT_KEY).ok().flatten();
        let result = parse(raw.as_deref());
        (raw, result)
    }

    pub(super) fn read_deadline_wait(&self, cache_root_key: &str) -> Option<DeadlineWait> {
        parse(
            self.store_ref()
                .meta_get(&deadline_wait_key(cache_root_key))
                .ok()
                .flatten()
                .as_deref(),
        )
    }

    pub(super) fn write_deadline_wait(
        &mut self,
        cache_root_key: &str,
        wait: Option<&DeadlineWait>,
    ) {
        let written = serde_json::to_string(&wait)
            .map_err(|error| error.to_string())
            .and_then(|value| {
                self.store()
                    .meta_set(&deadline_wait_key(cache_root_key), &value)
                    .map_err(|error| error.to_string())
            });
        crate::warn_unrecorded("record the measurement's wait after a deadline", written);
    }
}
