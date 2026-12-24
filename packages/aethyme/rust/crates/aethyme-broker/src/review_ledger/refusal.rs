//! Reading why a provider refused.

use super::*;

impl RefusalClass {
    /// Read a classification out of what the provider said.
    ///
    /// Ordered most specific first, because the vocabularies overlap: a
    /// provider that refuses on a spent budget often says when the budget
    /// refills, and "retry after" is rate-limit vocabulary. Reading a
    /// refill-bound wait as a retriable one is the error that sends an
    /// operator straight back to the same wall, so the budget wins the tie.
    pub fn classify(text: &str) -> Self {
        let text = text.to_ascii_lowercase();
        const QUOTA: &[&str] = &[
            "quota",
            "usage limit",
            "credit balance",
            "insufficient credit",
            "out of credit",
            "billing",
        ];
        const RATE: &[&str] = &[
            "rate limit",
            "too many requests",
            "429",
            "retry after",
            "slow down",
        ];
        const ERROR: &[&str] = &[
            "internal server error",
            "service unavailable",
            "bad gateway",
            "timed out",
            "timeout",
            "connection reset",
            "500",
            "502",
            "503",
        ];
        if QUOTA.iter().any(|needle| text.contains(needle)) {
            return Self::QuotaExhausted;
        }
        if RATE.iter().any(|needle| text.contains(needle)) {
            return Self::RateLimited;
        }
        if ERROR.iter().any(|needle| text.contains(needle)) {
            return Self::ProviderError;
        }
        Self::Unknown
    }
}

impl ReviewRefusal {
    /// Build a refusal from what a failed provider call left behind.
    ///
    /// `stderr` first: a CLI that fails says why on stderr, and stdout in that
    /// case is usually a partial or empty payload. Falling back to stdout
    /// covers the providers that report refusals as ordinary output.
    pub fn from_provider_output(stdout: &str, stderr: &str, fallback: &str) -> Self {
        let source = [stderr, stdout, fallback]
            .into_iter()
            .map(str::trim)
            .find(|candidate| !candidate.is_empty())
            .unwrap_or("");
        Self {
            class: RefusalClass::classify(source),
            text: flatten(source),
        }
    }

    /// The ledger `detail` for this refusal: classification, then evidence.
    ///
    /// One string rather than two columns because every reader of a review row
    /// already renders `detail` -- the pull-request comment, the run report,
    /// the ledger dump. A column nothing displays would state the cause in a
    /// place the operator in #173 was never going to look. [`Self::parse`]
    /// reads it back, so this stays a typed outcome rather than prose.
    pub fn detail(&self) -> String {
        if self.text.is_empty() {
            return self.class.label().to_string();
        }
        format!("{}: {}", self.class.label(), self.text)
    }

    /// Recover a refusal from a `detail` written by [`Self::detail`].
    ///
    /// `None` for any other detail -- the column carries rule names and
    /// debounce windows too, and reporting one of those as an `unknown`
    /// refusal would invent a provider refusal that never happened.
    pub fn parse(detail: &str) -> Option<Self> {
        let (label, text) = match detail.split_once(": ") {
            Some((label, text)) => (label, text),
            None => (detail, ""),
        };
        Some(Self {
            class: RefusalClass::parse(label)?,
            text: text.to_string(),
        })
    }
}
