//! Spawning the router and collecting its result.

use std::io::Write;
use std::process::{Command, Stdio};

use super::{Invoke, InvokeResult};
use crate::bins::aethyme_bin;
use crate::paths::package_root;

impl Invoke {
    pub fn run(self) -> InvokeResult {
        let mut command = Command::new(aethyme_bin());
        command
            .args(&self.args)
            .env("AETHYME_ROOT", package_root())
            // Broker lifecycle tests must never reach the developer's Chau7 app.
            .env(
                "AETHYME_CHAU7_MCP_BRIDGE",
                "/__aethyme_test_no_chau7_bridge__",
            )
            .stdin(if self.stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(dir) = &self.cwd {
            command.current_dir(dir);
        }
        for (key, value) in &self.envs {
            command.env(key, value);
        }

        let mut child = command
            .spawn()
            .unwrap_or_else(|error| panic!("spawn aethyme {:?}: {error}", self.args));
        if let Some(text) = &self.stdin {
            child
                .stdin
                .as_mut()
                .expect("piped stdin")
                .write_all(text.as_bytes())
                .expect("write child stdin");
        }
        let output = child
            .wait_with_output()
            .unwrap_or_else(|error| panic!("wait for aethyme {:?}: {error}", self.args));

        InvokeResult {
            // 128 + signal, matching how a shell reports a signalled child.
            exit_code: output.status.code().unwrap_or(-1),
            output: format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            ),
        }
    }
}
