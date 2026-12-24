//! Setting what a snapshot is built from.

use super::*;

impl<'a> ReportSnapshotBuilder<'a> {
    pub fn new(build: &'a BinaryBuild, os: &'a str, arch: &'a str) -> Self {
        Self {
            build,
            os,
            arch,
            session: None,
            events: &[],
            operations: &[],
            gates: &[],
            include_task: false,
        }
    }

    pub fn session(mut self, session: &'a Session) -> Self {
        self.session = Some(session);
        self
    }

    pub fn recent_events(mut self, events: &'a [Event]) -> Self {
        self.events = events;
        self
    }

    pub fn operations(mut self, operations: &'a [CoordinatedOperation]) -> Self {
        self.operations = operations;
        self
    }
}
