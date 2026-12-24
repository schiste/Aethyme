use super::*;

pub(super) struct Session {
    pub(super) id: Option<String>,
    pub(super) protocol: Option<String>,
}

pub(super) struct Shared {
    pub(super) target: Target,
    pub(super) token: Option<String>,
    pub(super) idle: Duration,
    pub(super) output: Output,
    pub(super) session: Mutex<Session>,
    /// Requests sent and not yet answered, by their id's JSON text.
    pub(super) pending: Mutex<HashMap<String, Value>>,
    pub(super) lost: Mutex<Option<String>>,
    /// Once set nothing more is written (the bridge has answered for itself).
    pub(super) ended: AtomicBool,
}

pub(super) fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    pub(super) fn emit(&self, message: &Value) {
        let mut output = lock(&self.output);
        if self.ended.load(Ordering::Acquire) {
            return;
        }
        if let Some(id) = message.get("id")
            && message.get("method").is_none()
        {
            lock(&self.pending).remove(&id.to_string());
        }
        let _written = output
            .write_all(&jsonrpc::encode(message))
            .and_then(|()| output.flush());
    }
}
