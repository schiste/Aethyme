use super::*;

impl Default for Recorder {
    fn default() -> Self {
        Self::with_latency_attribution(crate::latency_attribution::enabled())
    }
}

impl Recorder {
    pub(super) fn with_latency_attribution(enabled: bool) -> Self {
        let accumulated = Accumulated {
            latency_enabled: enabled,
            ..Accumulated::default()
        };
        Self(Arc::new(Mutex::new(accumulated)), None)
    }

    pub(super) fn parent_for_current_thread(&self) -> Option<u64> {
        let Ok(mut accumulated) = self.0.lock() else {
            return self.1;
        };
        if !accumulated.latency_enabled {
            return self.1;
        }
        let thread_id = accumulated.thread_key(std::thread::current().id());
        accumulated.parent_for_thread(thread_id).or(self.1)
    }
}
