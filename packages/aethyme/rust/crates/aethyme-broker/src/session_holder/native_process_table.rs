mod arguments;
mod listing;
mod start_time_locale;

pub(super) use arguments::args;
pub(super) use listing::{own_start_seconds, snapshot};

pub(super) use super::NativeListingFailure as Failure;

/// `struct kinfo_proc` from `<sys/sysctl.h>` (LP64: x86_64 and arm64),
/// which `libc` does not expose. Only `p_starttime`, `p_pid`, `p_comm`
/// and `e_ppid` are read; every other field is mirrored so the compiler
/// lays the struct out exactly as the kernel does, and the size is
/// checked below.
#[repr(C)]
#[derive(Clone, Copy)]
#[allow(dead_code)] // mirrored for layout; only a few fields are read
struct ExternProc {
    p_starttime: libc::timeval,
    p_vmspace: usize,
    p_sigacts: usize,
    p_flag: i32,
    p_stat: i8,
    p_pid: i32,
    p_oppid: i32,
    p_dupfd: i32,
    user_stack: usize,
    exit_thread: usize,
    p_debugger: i32,
    sigwait: i32,
    p_estcpu: u32,
    p_cpticks: i32,
    p_pctcpu: u32,
    p_wchan: usize,
    p_wmesg: usize,
    p_swtime: u32,
    p_slptime: u32,
    p_realtimer: [libc::timeval; 2],
    p_rtime: libc::timeval,
    p_uticks: u64,
    p_sticks: u64,
    p_iticks: u64,
    p_traceflag: i32,
    p_tracep: usize,
    p_siglist: i32,
    p_textvp: usize,
    p_holdcnt: i32,
    p_sigmask: u32,
    p_sigignore: u32,
    p_sigcatch: u32,
    p_priority: u8,
    p_usrpri: u8,
    p_nice: i8,
    p_comm: [u8; libc::MAXCOMLEN + 1],
    p_pgrp: usize,
    p_addr: usize,
    p_xstat: u16,
    p_acflag: u16,
    p_ru: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
#[allow(dead_code)] // mirrored for layout; only a few fields are read
struct Pcred {
    pc_lock: [i8; 72],
    pc_ucred: usize,
    p_ruid: u32,
    p_svuid: u32,
    p_rgid: u32,
    p_svgid: u32,
    p_refcnt: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
#[allow(dead_code)] // mirrored for layout; only a few fields are read
struct Ucred {
    cr_ref: i32,
    cr_uid: u32,
    cr_ngroups: i16,
    cr_groups: [u32; 16],
}

#[repr(C)]
#[derive(Clone, Copy)]
#[allow(dead_code)] // mirrored for layout; only a few fields are read
struct Vmspace {
    dummy: i32,
    dummy2: usize,
    dummy3: [i32; 5],
    dummy4: [usize; 3],
}

#[repr(C)]
#[derive(Clone, Copy)]
#[allow(dead_code)] // mirrored for layout; only a few fields are read
struct Eproc {
    e_paddr: usize,
    e_sess: usize,
    e_pcred: Pcred,
    e_ucred: Ucred,
    e_vm: Vmspace,
    e_ppid: i32,
    e_pgid: i32,
    e_jobc: i16,
    e_tdev: i32,
    e_tpgid: i32,
    e_tsess: usize,
    e_wmesg: [u8; 8],
    e_xsize: i32,
    e_xrssize: i16,
    e_xccount: i16,
    e_xswrss: i16,
    e_flag: i32,
    e_login: [u8; 12],
    e_spare: [i32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
#[allow(dead_code)] // mirrored for layout; only a few fields are read
struct KinfoProc {
    kp_proc: ExternProc,
    kp_eproc: Eproc,
}

// The kernel's `sizeof(struct kinfo_proc)` on LP64 macOS. A layout
// mistake fails the build here instead of misreading the table.
const _: () = assert!(std::mem::size_of::<KinfoProc>() == 648);

const _: () = assert!(std::mem::size_of::<ExternProc>() == 296);

/// `ps` prints `lstart` with `strftime("%c")` under the caller's locale;
/// this formats the same start the same way so recorded holders match.
struct StartTimeLocale {
    locale: libc::locale_t,
}
