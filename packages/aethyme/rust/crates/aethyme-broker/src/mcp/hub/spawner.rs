use super::*;

/// Spawns every upstream from one long-lived thread, so Linux's
/// parent-death signal (tied to the spawning thread) fires only when the
/// hub process itself dies.
pub(super) struct Spawner {
    pub(super) requests: Mutex<Sender<(Command, Sender<io::Result<Child>>)>>,
}

impl Spawner {
    pub(super) fn start() -> io::Result<Self> {
        let (requests, receiver) = channel::<(Command, Sender<io::Result<Child>>)>();
        thread::Builder::new()
            .name("mcp-hub-spawner".into())
            .spawn(move || {
                for (mut command, reply) in receiver {
                    let _sent = reply.send(command.spawn());
                }
            })?;
        Ok(Self {
            requests: Mutex::new(requests),
        })
    }

    pub(super) fn spawn(&self, command: Command) -> io::Result<Child> {
        let (reply, answer) = channel();
        lock(&self.requests)
            .send((command, reply))
            .map_err(|_| io::Error::other("the MCP hub spawner stopped"))?;
        answer
            .recv()
            .map_err(|_| io::Error::other("the MCP hub spawner stopped"))?
    }
}

/// Runs in an upstream child between fork and exec: unblock the signals the
/// hub blocks for its signal thread and, on Linux, die with the hub (and
/// refuse to start if the hub is already gone).
pub(super) fn upstream_child_setup(parent: libc::pid_t) -> io::Result<()> {
    // SAFETY: called in the forked child before exec, where only
    // async-signal-safe functions may run: sigemptyset, sigaddset,
    // sigprocmask, prctl and getppid are. `set` is a local, fully
    // initialized by sigemptyset before use.
    let orphaned = unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            libc::sigaddset(&mut set, signal);
        }
        libc::sigprocmask(libc::SIG_UNBLOCK, &set, std::ptr::null_mut());
        #[cfg(any(target_os = "linux", target_os = "android"))]
        libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
        libc::getppid() != parent
    };
    if orphaned {
        return Err(io::Error::other(
            "the MCP hub exited before its upstream started",
        ));
    }
    Ok(())
}

pub(super) fn send_signal(process_group: u32, signal: libc::c_int) {
    let Ok(group) = libc::pid_t::try_from(process_group) else {
        return;
    };
    if group <= 1 {
        return;
    }
    // SAFETY: killpg takes no pointers; `group` is a process group this hub
    // created for its own upstream child (process_group(0) at spawn), or one
    // recorded by an earlier hub whose leader's pid and start time matched.
    let _signalled = unsafe { libc::killpg(group, signal) };
}
