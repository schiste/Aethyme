use super::*;

/// A bounded queue, by messages and by bytes, with its writer's counter.
#[derive(Clone)]
pub(super) struct Outbox {
    pub(super) queue: SyncSender<Vec<u8>>,
    pub(super) bytes: Arc<AtomicUsize>,
    pub(super) cap: usize,
}

impl Outbox {
    pub(super) fn new(count: usize, cap: usize) -> (Self, Receiver<Vec<u8>>) {
        let (queue, receiver) = sync_channel(count);
        (
            Self {
                queue,
                bytes: Arc::new(AtomicUsize::new(0)),
                cap,
            },
            receiver,
        )
    }

    /// Queue `message`; false when either bound is reached (never blocks).
    pub(super) fn offer(&self, message: Vec<u8>) -> bool {
        let length = message.len();
        let before = self.bytes.fetch_add(length, Ordering::AcqRel);
        if before.saturating_add(length) > self.cap || self.queue.try_send(message).is_err() {
            self.bytes.fetch_sub(length, Ordering::AcqRel);
            return false;
        }
        true
    }

    /// The writer took `length` bytes off the queue.
    pub(super) fn written(bytes: &AtomicUsize, length: usize) {
        bytes.fetch_sub(length, Ordering::AcqRel);
    }
}
