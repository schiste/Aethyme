//! Exit-code checks and JSON parsing of a finished invocation.

use super::InvokeResult;

impl InvokeResult {
    /// Assert success and return the merged output.
    #[track_caller]
    pub fn ok(&self) -> &str {
        assert_eq!(self.exit_code, 0, "expected exit 0, got:\n{}", self.output);
        &self.output
    }

    /// Assert an exact exit code and return the merged output.
    #[track_caller]
    pub fn expect_code(&self, code: i32) -> &str {
        assert_eq!(
            self.exit_code, code,
            "expected exit {code}, got {}:\n{}",
            self.exit_code, self.output
        );
        &self.output
    }

    /// Parse the output as JSON.
    #[track_caller]
    pub fn json(&self) -> serde_json::Value {
        serde_json::from_str(&self.output)
            .unwrap_or_else(|error| panic!("output is not JSON ({error}):\n{}", self.output))
    }
}
