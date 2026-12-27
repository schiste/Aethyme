//! Host and engine VM memory.

use crate::environments::engine::resolve;
use crate::environments::spec::Engine;
use std::collections::BTreeMap;
use std::process::Command;

/// Physical memory of this host, if the platform says.
pub fn host_memory_bytes() -> Option<u64> {
    if cfg!(target_os = "macos") {
        let out = Command::new(crate::system_programs::sysctl())
            .args(["-n", "hw.memsize"])
            .output()
            .ok()?;
        String::from_utf8_lossy(&out.stdout).trim().parse().ok()
    } else {
        let text = std::fs::read_to_string("/proc/meminfo").ok()?;
        let line = text.lines().find(|l| l.starts_with("MemTotal:"))?;
        let kib: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
        kib.checked_mul(1024)
    }
}

/// Memory a VM-based container engine reserves on this host, if any.
pub fn engine_vm_bytes() -> Option<(String, u64)> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let cli = resolve(None).ok()?;
    if cli.engine == Engine::Container {
        return None; // one VM per container; stopping returns its memory
    }
    let out = cli
        .run(
            &["info", "--format", "{{.MemTotal}}"],
            std::path::Path::new("/"),
            &BTreeMap::new(),
        )
        .ok()?;
    let bytes = out.trim().parse().ok()?;
    Some((cli.engine.as_str().to_string(), bytes))
}
