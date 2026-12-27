//! Renaming without replacing.

use super::*;

/// `rename` that refuses to replace an existing destination:
/// `renameat2(RENAME_NOREPLACE)` on Linux, `renameatx_np(RENAME_EXCL)` on
/// macOS.
pub(crate) fn rename_noreplace(
    from_dir: RawFd,
    from: &str,
    to_dir: RawFd,
    to: &str,
) -> std::io::Result<()> {
    let from = c_name(from)?;
    let to = c_name(to)?;
    #[cfg(target_os = "linux")]
    {
        // The raw syscall, not `libc::renameat2`: musl has no wrapper for it,
        // so the wrapper fails to link in the static build.
        // SAFETY: `SYS_renameat2` receives the Linux renameat2 ABI arguments;
        // both names are NUL-terminated and both descriptors are open.
        let result = unsafe {
            libc::syscall(
                libc::SYS_renameat2,
                from_dir,
                from.as_ptr(),
                to_dir,
                to.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        };
        if result == 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error())
        }
    }
    #[cfg(target_os = "macos")]
    {
        // <sys/stdio.h>:
        //   int renameatx_np(int fromfd, const char *from, int tofd,
        //                    const char *to, unsigned int flags);
        //   #define RENAME_EXCL 0x00000004
        unsafe extern "C" {
            fn renameatx_np(
                fromfd: libc::c_int,
                from: *const libc::c_char,
                tofd: libc::c_int,
                to: *const libc::c_char,
                flags: libc::c_uint,
            ) -> libc::c_int;
        }
        const RENAME_EXCL: libc::c_uint = 0x0000_0004;
        // SAFETY: both names are NUL-terminated; both descriptors are open.
        checked(unsafe {
            renameatx_np(from_dir, from.as_ptr(), to_dir, to.as_ptr(), RENAME_EXCL)
        })?;
        Ok(())
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _unsupported = (from_dir, from, to_dir, to);
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "an exclusive rename is unavailable on this platform",
        ))
    }
}
