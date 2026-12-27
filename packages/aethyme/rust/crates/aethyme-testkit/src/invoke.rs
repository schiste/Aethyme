//! Subprocess invocation of the `aethyme` router.
//!
//! Successor to `tests/support/cli_invoke.py`. The contract it froze is
//! preserved exactly: run the built router as a child process, merge
//! stdout and stderr into one `output` string (matching what the pytest
//! assertions searched), and expose the exit code.
//!
//! One line of the Python helper is deliberately NOT carried over: it
//! prepended the test interpreter's `bin` dir to `PATH` so the router's
//! `python3` fallback resolved to the venv running the suite. There is
//! no delegation path any more (python-retirement Phase 6 made every
//! command native), so that line would only have re-introduced an
//! interpreter into an environment that must not need one.
//!
//! `AETHYME_ROOT` is still pinned to this checkout. The router needs a
//! root for `{{AETHYME_ROOT}}` substitution in `enhance` and the two
//! skill-compiling `repo` subcommands, and pinning it keeps tests off
//! the pointer file and off upward walks from temp directories.

use std::ffi::OsStr;
use std::path::PathBuf;

mod assertions;
mod builder;
mod result;
mod run;

/// Mirrors the fields the retired pytest assertions used.
#[derive(Debug, Clone)]
pub struct InvokeResult {
    pub exit_code: i32,
    /// stdout followed by stderr, matching the Python helper's merge.
    pub output: String,
}

/// Builder for a router invocation with optional cwd and stdin.
pub struct Invoke {
    args: Vec<String>,
    cwd: Option<PathBuf>,
    stdin: Option<String>,
    envs: Vec<(String, String)>,
}

/// Run `aethyme <args>` and return exit code + merged output.
pub fn invoke_aethyme<I, S>(args: I) -> InvokeResult
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    Invoke::new(args).run()
}
