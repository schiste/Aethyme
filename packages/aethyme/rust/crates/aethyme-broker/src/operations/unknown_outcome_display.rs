//! Printing an unknown outcome.

use super::*;

impl fmt::Display for UnknownOutcomeRecovery {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            formatter,
            "Canonical repository {} is now write-blocked because a coordinated write has an unknown outcome.",
            self.canonical_repository
        )?;
        writeln!(formatter, "Operation ID: {}", self.operation_id)?;
        writeln!(
            formatter,
            "First inspect the original operation's command and owning session:"
        )?;
        writeln!(
            formatter,
            "  aethyme broker advanced operations show {} --json",
            self.operation_id
        )?;
        writeln!(
            formatter,
            "The blocking operation may belong to another request or session. Evidence about the currently blocked command does not establish the original operation's outcome; coordinate with its owner before reconciling."
        )?;
        writeln!(formatter, "{}", self.inspection_instruction())?;
        writeln!(
            formatter,
            "If external inspection proves the write succeeded, run:"
        )?;
        writeln!(formatter, "  {}", self.succeeded_command())?;
        writeln!(
            formatter,
            "If external inspection proves the write failed, run:"
        )?;
        writeln!(formatter, "  {}", self.failed_command())?;
        write!(
            formatter,
            "Blind retry is forbidden until operation {} is reconciled.",
            self.operation_id
        )
    }
}
