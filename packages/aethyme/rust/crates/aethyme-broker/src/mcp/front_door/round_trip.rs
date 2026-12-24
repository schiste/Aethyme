use super::*;

/// Send one request and wait for the reply with the same id.
pub(super) fn round_trip(
    session: &Arc<StdioSession>,
    body: &[u8],
    id: &Value,
) -> Result<Vec<u8>, String> {
    let key = id.to_string();
    let (sender, receiver) = channel();
    {
        let mut waiters = lock(&session.waiters);
        if session.closed.load(Ordering::Acquire) {
            return Err("the session ended".into());
        }
        if waiters.contains_key(&key) {
            return Err("a request with this id is already in flight".into());
        }
        waiters.insert(key.clone(), sender);
    }
    if write_line(session, body).is_err() {
        lock(&session.waiters).remove(&key);
        session.close();
        return Err("the upstream connection closed".into());
    }
    let outcome = receiver.recv_timeout(REQUEST_TIMEOUT);
    lock(&session.waiters).remove(&key);
    outcome.map_err(|error| match error {
        RecvTimeoutError::Timeout => "the upstream did not answer in time".to_string(),
        RecvTimeoutError::Disconnected => "the upstream connection closed".to_string(),
    })
}
