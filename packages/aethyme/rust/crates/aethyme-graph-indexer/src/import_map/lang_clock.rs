//! Time spent on the Rust and PHP passes, summed over every thread that ran
//! one, for the `import_map_rust` and `import_map_php` spans.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use aethyme_graph_storage::main_graph::Lang;

#[derive(Default)]
pub(super) struct LangClock {
    rust: AtomicU64,
    php: AtomicU64,
}

impl LangClock {
    /// Run `work`, charging its time to `lang` when it is Rust or PHP.
    pub(super) fn time<T>(&self, lang: Lang, work: impl FnOnce() -> T) -> T {
        let slot = match lang {
            Lang::Rust => &self.rust,
            Lang::Php => &self.php,
            _ => return work(),
        };
        let started = Instant::now();
        let result = work();
        slot.fetch_add(started.elapsed().as_nanos() as u64, Ordering::Relaxed);
        result
    }

    /// `(rust, php)` totals so far.
    pub(super) fn totals(&self) -> (Duration, Duration) {
        (
            Duration::from_nanos(self.rust.load(Ordering::Relaxed)),
            Duration::from_nanos(self.php.load(Ordering::Relaxed)),
        )
    }
}
