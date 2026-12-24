//! Gates on time and memory.

use super::{Condition, GateInputs};
use crate::environments::spec::PrebuildSpec;

/// Open when `when` is empty or any condition holds; otherwise why not.
pub fn gate(spec: &PrebuildSpec, inputs: &GateInputs) -> Result<(), String> {
    if spec.when.is_empty() {
        return Ok(());
    }
    let mut parsed = Vec::new();
    for text in &spec.when {
        parsed.push(Condition::parse(text)?);
    }
    if parsed
        .iter()
        .any(|condition| condition.holds(inputs, spec.quiet_minutes))
    {
        Ok(())
    } else {
        Err(format!("waiting for {}", spec.when.join(" or ")))
    }
}

/// Closed while host memory in use is above `max_memory_pct`. An unknown
/// reading does not block: no reading is a missing signal, not pressure.
pub fn memory_gate(spec: &PrebuildSpec, used_pct: Option<u32>) -> Result<(), String> {
    match (spec.max_memory_pct, used_pct) {
        (Some(max), Some(used)) if used > max => Err(format!(
            "waiting for host memory in use to fall to {max}% (now {used}%)"
        )),
        _ => Ok(()),
    }
}

/// Host memory in use, as a percentage: macOS `kern.memorystatus_level`
/// (the share the kernel considers available), Linux `MemAvailable` over
/// `MemTotal`. `None` when unreadable.
pub fn host_memory_used_pct() -> Option<u32> {
    #[cfg(target_os = "macos")]
    {
        let mut level: libc::c_int = 0;
        let mut size = std::mem::size_of::<libc::c_int>();
        let name = c"kern.memorystatus_level";
        // SAFETY: `level` and `size` outlive the call and `size` is the
        // exact size of `level`; no new value is written (null, 0).
        let status = unsafe {
            libc::sysctlbyname(
                name.as_ptr(),
                (&mut level as *mut libc::c_int).cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if status == 0 && (0..=100).contains(&level) {
            return Some(100 - level as u32);
        }
        None
    }
    #[cfg(target_os = "linux")]
    {
        let text = std::fs::read_to_string("/proc/meminfo").ok()?;
        let field = |name: &str| {
            text.lines()
                .find_map(|line| line.strip_prefix(name))
                .and_then(|rest| rest.split_whitespace().next())
                .and_then(|kib| kib.parse::<u64>().ok())
        };
        let (total, available) = (field("MemTotal:")?, field("MemAvailable:")?);
        (total > 0).then(|| (100 - (available.min(total) * 100 / total)) as u32)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        None
    }
}
