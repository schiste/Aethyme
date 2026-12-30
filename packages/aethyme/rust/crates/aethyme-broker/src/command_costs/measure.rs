//! Running one command and measuring it closely.

use super::children::children_cpu_ms;
use super::label::label as name_of;
use super::measurements::current_repository;
use super::{Measurement, Phase};
use crate::resource_pressure::process_usage;
use std::path::Path;
use std::time::{Duration, Instant};

/// Names the file a measured script appends phase names to.
pub(crate) const MARKS_ENV: &str = "AETHYME_MEASURE_MARKS";

/// How a measured command ended.
#[derive(Debug)]
pub(crate) struct Measured {
    pub(crate) measurement: Measurement,
    pub(crate) status: std::process::ExitStatus,
}

/// What the looks at a running command found.
#[derive(Debug, Default)]
struct Watch {
    peak_mib: Option<u64>,
    largest: Option<(u64, String)>,
    processes: u32,
    phases: Vec<(Phase, Instant)>,
}

/// Run `command` with this process's input and output, and measure it. It is
/// looked at every 50 ms at first and every 250 ms later.
pub(crate) fn measure(command: &[String], label: Option<&str>) -> std::io::Result<Measured> {
    let (program, arguments) = command
        .split_first()
        .ok_or_else(|| std::io::Error::other("no command to measure"))?;
    let folder = tempfile::tempdir()?;
    let marks = folder.path().join("marks");
    std::fs::write(&marks, b"")?;
    let cpu_before = children_cpu_ms();
    let started = Instant::now();
    let mut child = std::process::Command::new(program)
        .args(arguments)
        .env(MARKS_ENV, &marks)
        .spawn()?;
    let mut watch = Watch::default();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        watch.read_marks(&marks);
        watch.look(i64::from(child.id()));
        let early = started.elapsed() < Duration::from_secs(2);
        std::thread::sleep(Duration::from_millis(if early { 50 } else { 250 }));
    };
    let ended = Instant::now();
    // A mark written just before the end still counts.
    watch.read_marks(&marks);
    let ends: Vec<Instant> = watch
        .phases
        .iter()
        .skip(1)
        .map(|(_, at)| *at)
        .chain([ended])
        .collect();
    let phases = watch.phases.into_iter().zip(ends);
    Ok(Measured {
        measurement: Measurement {
            label: label.map_or_else(
                || name_of(&command.join(" ")).unwrap_or_else(|| "command".into()),
                str::to_owned,
            ),
            repository: current_repository(),
            ended_ms: crate::clock::epoch_ms(),
            exit_code: status.code().unwrap_or(-1),
            wall_ms: ended.duration_since(started).as_millis() as u64,
            cpu_ms: children_cpu_ms().saturating_sub(cpu_before),
            peak_mib: watch.peak_mib,
            largest: watch.largest.map(|(_, name)| name),
            processes: watch.processes,
            phases: phases
                .map(|((phase, from), until)| Phase {
                    wall_ms: until.duration_since(from).as_millis() as u64,
                    ..phase
                })
                .collect(),
        },
        status,
    })
}

impl Watch {
    /// Start a phase for every line added to the marks file.
    fn read_marks(&mut self, marks: &Path) {
        let text = std::fs::read_to_string(marks).unwrap_or_default();
        let whole = text.matches('\n').count();
        for line in text.lines().take(whole.min(100)).skip(self.phases.len()) {
            let name: String = line.trim().chars().take(60).collect();
            let phase = Phase {
                name,
                wall_ms: 0,
                peak_mib: None,
            };
            self.phases.push((phase, Instant::now()));
        }
    }

    /// Add up the memory of `pid` and everything under it.
    fn look(&mut self, pid: i64) {
        let Some(table) = crate::session_holder::ProcessTable::snapshot() else {
            return;
        };
        let tree = table.with_descendants(pid);
        self.processes = self.processes.max(u32::try_from(tree.len()).unwrap_or(0));
        let mut total = None;
        for process in &tree {
            let Some(usage) = process_usage(process.pid) else {
                continue;
            };
            total = Some(total.unwrap_or(0) + usage.footprint_bytes);
            let mib = usage.footprint_bytes / (1024 * 1024);
            if self.largest.as_ref().is_none_or(|(most, _)| mib > *most)
                && let Some(name) = name_of(&process.command)
            {
                self.largest = Some((mib, name));
            }
        }
        let total = total.map(|bytes| bytes / (1024 * 1024));
        self.peak_mib = self.peak_mib.max(total);
        if let Some((phase, _)) = self.phases.last_mut() {
            phase.peak_mib = phase.peak_mib.max(total);
        }
    }
}
