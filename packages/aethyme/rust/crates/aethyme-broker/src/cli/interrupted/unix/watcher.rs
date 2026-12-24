//! The watcher thread and the pipe that wakes it.

use super::*;

fn set_cloexec(fd: libc::c_int, nonblocking: bool) -> bool {
    // SAFETY: `fcntl` on a descriptor this module owns, with integer
    // arguments only.
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFD);
        if flags < 0 || libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) < 0 {
            return false;
        }
        if nonblocking {
            let status = libc::fcntl(fd, libc::F_GETFL);
            if status < 0 || libc::fcntl(fd, libc::F_SETFL, status | libc::O_NONBLOCK) < 0 {
                return false;
            }
        }
    }
    true
}

/// Start the watcher thread once per process; whether it runs.
pub(super) fn ensure_watcher() -> bool {
    *WATCHER.get_or_init(|| {
        let mut fds: [libc::c_int; 2] = [0; 2];
        // SAFETY: `fds` is a live two-element array `pipe` fills.
        if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
            return false;
        }
        let [read, write] = fds;
        if !set_cloexec(read, false) || !set_cloexec(write, true) {
            // SAFETY: both descriptors were just created here.
            unsafe {
                libc::close(read);
                libc::close(write);
            }
            return false;
        }
        let spawned = std::thread::Builder::new()
            .name("aethyme-interrupt-watcher".into())
            .spawn(move || watch(read));
        if spawned.is_err() {
            // SAFETY: as above; the thread that would own them never ran.
            unsafe {
                libc::close(read);
                libc::close(write);
            }
            return false;
        }
        PIPE_WRITE.store(write, Ordering::SeqCst);
        true
    })
}

fn signal_set() -> libc::sigset_t {
    // SAFETY: `sigset_t` is plain data; `sigemptyset` initialises it and
    // `sigaddset` adds valid signal numbers.
    unsafe {
        let mut set = std::mem::zeroed::<libc::sigset_t>();
        libc::sigemptyset(&mut set);
        for signal in SIGNALS {
            libc::sigaddset(&mut set, signal);
        }
        set
    }
}

fn watch(read: libc::c_int) {
    // The handler must never run here: a thread that blocks these signals
    // itself relies on the process having no other thread that takes them.
    let set = signal_set();
    // SAFETY: `set` is a live, initialised signal set; only this thread's
    // mask changes.
    unsafe {
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
    }
    let interval = super::super::heartbeat_interval();
    let mut next_heartbeat = Instant::now() + interval;
    loop {
        let timeout = next_heartbeat
            .saturating_duration_since(Instant::now())
            .as_millis()
            .min(i32::MAX as u128) as libc::c_int;
        let mut poll = libc::pollfd {
            fd: read,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: `poll` is one live, initialised `pollfd`.
        let ready = unsafe { libc::poll(&mut poll, 1, timeout) };
        if ready > 0 {
            let mut byte = 0u8;
            // SAFETY: reads at most one byte into a live local.
            unsafe {
                libc::read(read, (&raw mut byte).cast(), 1);
            }
            let signal = CAUGHT.load(Ordering::SeqCst);
            if signal != 0 {
                interrupted(signal);
            }
        } else if ready == 0 {
            super::super::write_heartbeat();
            next_heartbeat = Instant::now() + interval;
        }
    }
}
