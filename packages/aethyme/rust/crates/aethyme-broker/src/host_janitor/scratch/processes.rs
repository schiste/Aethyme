//! The working directories of running processes.

use super::*;

/// The working directories of this user's processes, from one bounded
/// `lsof` run (`-a -d cwd -u <uid> -Fn`). Unknown when lsof is missing,
/// times out, overflows its output bound or lists nothing at all (it always
/// lists at least this process).
pub fn process_cwds(uid: u32, budget: Duration) -> Cwds {
    process_paths(uid, "cwd", budget)
}

/// [`process_cwds`] for any `lsof -d` descriptor set (`cwd,txt,mem`: also
/// executables and mapped libraries).
pub fn process_paths(uid: u32, descriptors: &str, budget: Duration) -> Cwds {
    use crate::bounded_output::{LimitedOutput, output_limited};
    let _span = crate::phase_telemetry::span("host_janitor_process_cwds");
    let lsof = Path::new("/usr/sbin/lsof");
    if !lsof.is_file() {
        return Cwds::Unknown("lsof_missing".into());
    }
    let output = output_limited(
        std::process::Command::new(lsof).args([
            "-w",
            "-a",
            "-d",
            descriptors,
            "-u",
            &uid.to_string(),
            "-Fn",
        ]),
        budget,
        8 * 1024 * 1024,
    );
    match output {
        // lsof exits 1 when it could not read some process; what it listed
        // is still a listing.
        Ok(LimitedOutput::Completed(output)) => {
            // Killed part-way, its listing is not one.
            if !matches!(output.status.code(), Some(0 | 1)) {
                return Cwds::Unknown("lsof_ended_early".into());
            }
            let cwds = parse_lsof_cwds(&String::from_utf8_lossy(&output.stdout));
            if cwds.is_empty() {
                Cwds::Unknown("lsof_listed_nothing".into())
            } else {
                Cwds::Known(cwds)
            }
        }
        Ok(LimitedOutput::Deadline) => Cwds::Unknown("lsof_timed_out".into()),
        Ok(LimitedOutput::OutputLimit) => Cwds::Unknown("lsof_output_limit".into()),
        Err(error) => Cwds::Unknown(format!("lsof_failed: {}", error.kind())),
    }
}

/// `n<path>` lines of `lsof -Fn` output.
pub fn parse_lsof_cwds(output: &str) -> Vec<PathBuf> {
    output
        .lines()
        .filter_map(|line| line.strip_prefix('n'))
        .filter(|path| path.starts_with('/'))
        .map(PathBuf::from)
        .collect()
}
