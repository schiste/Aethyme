use super::*;

/// One managed entry as the matcher sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MatchEntry {
    pub name: String,
    pub packages: Vec<String>,
    pub executables: Vec<String>,
    pub repair: RepairMode,
    pub args: ArgsMode,
    /// The package version the entry's argv pins (`latest` is no pin).
    pub version: Option<String>,
    /// The arguments every caller gets before its own: `base_args` in
    /// caller mode, the argv after the package or program when pinned.
    pub base_args: Vec<String>,
    /// Whether the argv has a package spec `--caller-package` can replace.
    pub replaceable: bool,
}

impl MatchEntry {
    /// The pinned version and base arguments an entry argv declares.
    pub fn argv_facts(argv: &[String]) -> (Option<String>, Vec<String>) {
        match classify(argv, 0) {
            Invocation::Launch {
                packages,
                bin: None,
                rest,
                ..
            } => (
                packages
                    .first()
                    .and_then(|spec| package_version(spec))
                    .filter(|version| version != "latest"),
                rest,
            ),
            Invocation::Launch { rest, .. } | Invocation::Direct { rest, .. } => (None, rest),
            Invocation::Connect | Invocation::Unknown => (None, Vec::new()),
        }
    }
}
