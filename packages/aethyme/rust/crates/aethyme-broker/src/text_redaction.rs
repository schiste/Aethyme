//! Secret removal for free text the broker stores or publishes.
//!
//! Coordinated operations redact their *arguments* structurally
//! (`operations::redacted_command`), because they know which flag carries a
//! value. Error messages and provider stderr are free text with no such
//! structure, so this module cuts them at the first thing that looks like a
//! credential and keeps everything before it. Cutting rather than masking is
//! deliberate: a secret's length and the text that follows it (often more of
//! the same request) are not worth the risk of leaving part of it behind.
//!
//! This is pattern matching, so it is best effort: it stops the credentials it
//! recognises and cannot promise there are no others. A caller that puts another
//! agent's text in front of a reader should also withhold files that exist to
//! hold secrets (`overlap_diff`).

mod characters;
mod entry;
mod lines;
mod private_keys;
mod search;
mod values;

use characters::at_token_boundary;
use characters::is_marker_separator;
use characters::is_upper_alphanumeric;
use characters::is_url_safe_value;
pub(crate) use entry::failure_message;
pub(crate) use entry::redact_secrets;
use lines::compact_marker_separators;
use lines::opaque_line;
use lines::redact_url_userinfo;
pub(crate) use private_keys::closes_key_block;
pub(crate) use private_keys::opens_private_key;
use private_keys::private_key_block;
use search::earliest_secret;
use values::colon_assignment;
use values::sized_value;
use values::upper_snake_key_assignment;

/// Prefixes that begin a credential value. Matched only at a token boundary,
/// so `disk-space` or `task-text` do not read as an `sk-` key.
const VALUE_PREFIXES: &[&str] = &[
    "ghp_",
    "gho_",
    "ghs_",
    "ghu_",
    "ghr_",
    "github_pat_",
    "sk-",
    "sk_live_",
    "rk_live_",
    "glpat-",
    "xoxb-",
    "xoxp-",
    "xoxa-",
    "xoxs-",
];

/// Prefixes too short or too common to mean a credential on their own: each
/// counts only when followed by enough characters of the value's alphabet.
type SizedPrefix = (&'static str, usize, fn(char) -> bool);

const SIZED_PREFIXES: &[SizedPrefix] = &[
    ("AKIA", 16, is_upper_alphanumeric),
    ("ASIA", 16, is_upper_alphanumeric),
    ("AIza", 35, is_url_safe_value),
    ("npm_", 36, is_url_safe_value),
    ("eyJ", 20, is_url_safe_value),
];

/// Keys whose value follows them. Matched case-insensitively anywhere; the
/// assignment markers are also searched with separators removed so whitespace
/// or invisible formatting cannot split a credential key.
const ASSIGNMENT_MARKERS: &[&str] = &[
    "bearer ",
    "token=",
    "secret=",
    "password=",
    "api_key=",
    "apikey=",
    "api-key=",
    "api-key:",
    "authorization:",
    "passwd=",
    "secret_key=",
    "secret_access_key=",
    "access_key=",
    "private_key=",
];

/// Keys that hold a credential in `key: value` form. Unlike the `=` markers these
/// need a look at the value, because `token: Token,` is ordinary code.
const COLON_KEYS: &[&str] = &[
    "password",
    "passwd",
    "secret",
    "token",
    "api_key",
    "apikey",
    "secret_key",
    "secret_access_key",
    "access_key",
    "private_key",
];

/// A line of nothing but base64 this long is key material or a blob, not prose
/// or code, even when the `BEGIN` line is out of view. With a slash it could be a
/// path, so it must be as long as a PEM body line to count.
const OPAQUE_LINE_CHARS: usize = 40;

const OPAQUE_LINE_WITH_SLASH_CHARS: usize = 60;

const REDACTED: &str = "[redacted]";

// Unicode 18.0.0 DerivedCoreProperties.txt Default_Ignorable_Code_Point.
// This property has no stability guarantee; update the ranges and test count
// when adopting a newer Unicode data release.
const DEFAULT_IGNORABLE_CODE_POINT_RANGES: &[(u32, u32)] = &[
    (0x00ad, 0x00ad),
    (0x034f, 0x034f),
    (0x061c, 0x061c),
    (0x115f, 0x1160),
    (0x17b4, 0x17b5),
    (0x180b, 0x180f),
    (0x200b, 0x200f),
    (0x202a, 0x202e),
    (0x2060, 0x206f),
    (0x3164, 0x3164),
    (0xfe00, 0xfe0f),
    (0xfeff, 0xfeff),
    (0xffa0, 0xffa0),
    (0xfff0, 0xfff8),
    (0x1bca0, 0x1bca3),
    (0x1d173, 0x1d17a),
    (0xe0000, 0xe0fff),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cuts_at_the_earliest_secret_whatever_the_marker_order() {
        let redacted = redact_secrets("make ci PASSWORD=hunter2 TOKEN=ghp_abc");
        assert_eq!(redacted, "make ci [redacted]");
        let redacted = redact_secrets("run TOKEN=ghp_abc PASSWORD=hunter2");
        assert_eq!(redacted, "run [redacted]");
    }

    #[test]
    fn catches_prefixed_keys_and_case_variants() {
        for (text, secret) in [
            ("auth failed for ghp_0123456789abcdef", "0123456789abcdef"),
            ("GITHUB_TOKEN=abc123 rejected", "abc123"),
            ("header Authorization: Bearer q9z", "q9z"),
            ("sent bearer q9z", "q9z"),
            ("key github_pat_11ABC is expired", "11ABC"),
            ("gho_xyz used", "xyz"),
        ] {
            let redacted = redact_secrets(text);
            assert!(redacted.ends_with(REDACTED), "{text} -> {redacted}");
            assert!(!redacted.contains(secret), "{text} -> {redacted}");
        }
    }

    #[test]
    fn catches_private_keys_and_cloud_credentials() {
        for (text, secret) in [
            ("-----BEGIN RSA PRIVATE KEY-----\nMIIEabc\n", "MIIEabc"),
            ("+-----BEGIN OPENSSH PRIVATE KEY-----", "OPENSSH"),
            ("-----BEGIN PGP PRIVATE KEY BLOCK-----\nabc", "PGP"),
            (
                r#"{"private_key": "-----BEGIN PRIVATE KEY-----\nMIIEabc"}"#,
                "MIIEabc",
            ),
            ("id AKIAIOSFODNN7EXAMPLE used", "IOSFODNN7"),
            ("id ASIAIOSFODNN7EXAMPLE used", "IOSFODNN7"),
            ("aws_secret_access_key = wJalrXUtnFEMI", "wJalrXUtnFEMI"),
            ("AWS_SECRET_ACCESS_KEY=wJalrXUtnFEMI", "wJalrXUtnFEMI"),
            ("SIGNING_KEY=abc123", "abc123"),
            ("export ENCRYPTION_KEY=abc123", "abc123"),
            ("x-api-key: abc123", "abc123"),
            ("password: \"hunter\"", "hunter"),
            ("\"api_key\": \"abc\"", "abc"),
            ("db_password: hunter2", "hunter2"),
            ("key sk_live_abc used", "abc"),
            ("slack xoxb-123-abc", "123"),
            ("gitlab glpat-abc", "abc"),
            (
                "jwt eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxIn0.sig",
                "eyJzdWI",
            ),
            ("AIzaSyA1234567890abcdefghijklmnopqrstuv", "SyA1234567890"),
        ] {
            let redacted = redact_secrets(text);
            assert!(redacted.ends_with(REDACTED), "{text} -> {redacted}");
            assert!(!redacted.contains(secret), "{text} -> {redacted}");
        }
    }

    #[test]
    fn a_key_body_out_of_sight_of_its_begin_line_is_still_cut() {
        let line = "+MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC7VJTUt9Us8cKj";
        assert_eq!(redact_secrets(line), "+[redacted]");
        let shorter = " MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjA";
        assert_eq!(redact_secrets(shorter), " [redacted]");
    }

    #[test]
    fn ordinary_code_and_public_material_survive() {
        for text in [
            "token: Token,",
            "password: String,",
            "secret: &str,",
            "fn check(token: &str, secret: Option<String>) -> bool {",
            "    private_key: PrivateKey,",
            "token_count: usize",
            "// the secret: rotate it",
            "-----BEGIN CERTIFICATE-----",
            "-----BEGIN PUBLIC KEY-----",
            "SORT_ORDER=asc",
            "AKIA is the prefix for access keys",
            "npm_config_registry=https://registry.npmjs.org",
            "packages/aethyme/rust/crates/aethyme-broker/src/overlap_diff.rs",
            "packages/aethyme/rust/crates/aethyme-broker/src/Overlap2",
            "0123456789abcdef0123456789abcdef01234567",
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "eyJ is how encoded JSON starts",
            "const SIGNING_KEY: &str = NAME;",
        ] {
            assert_eq!(redact_secrets(text), text);
        }
    }

    #[test]
    fn ordinary_words_containing_a_prefix_survive() {
        let text = "disk-space low; task-text unchanged; risk-free";
        assert_eq!(redact_secrets(text), text);
    }

    #[test]
    fn credential_markers_split_by_whitespace_are_redacted() {
        assert_eq!(
            redact_secrets("pre\nTO\nKEN=split-newline-secret"),
            "pre\n[redacted]"
        );
        assert_eq!(
            redact_secrets("pre: g\nhp_split-prefix-secret"),
            "pre: [redacted]"
        );
        assert_eq!(
            redact_secrets("pre: BEA\nRER split-bearer-secret"),
            "pre: [redacted]"
        );
        assert_eq!(
            redact_secrets("pre: Bearer\u{200b}invisible-separator-secret"),
            "pre: [redacted]"
        );
        assert_eq!(
            redact_secrets("pre: bearerless; BEA\nRER split-bearer-secret"),
            "pre: bearerless; [redacted]"
        );
        assert_eq!(
            redact_secrets("disk-space before s\nk-split-value-secret"),
            "disk-space before [redacted]"
        );
        assert_eq!(
            redact_secrets("ticket SK-1234 and GHP_NOTE stay readable"),
            "ticket SK-1234 and GHP_NOTE stay readable"
        );
        for (separator, secret) in [
            ('\u{180b}', "mongolian-selector"),
            ('\u{e0000}', "tag-plane"),
            ('\u{e0100}', "supplementary-selector-start"),
            ('\u{e01ef}', "supplementary-selector-end"),
        ] {
            let input = format!("pre: TO{separator}KEN={secret}");
            assert_eq!(redact_secrets(&input), "pre: [redacted]", "{secret}");
        }
    }

    #[test]
    fn unicode_18_default_ignorables_cannot_hide_credential_markers() {
        let code_point_count: u32 = DEFAULT_IGNORABLE_CODE_POINT_RANGES
            .iter()
            .map(|&(start, end)| end - start + 1)
            .sum();
        assert_eq!(code_point_count, 4_174);

        for &(start, end) in DEFAULT_IGNORABLE_CODE_POINT_RANGES {
            for code_point in start..=end {
                let separator = char::from_u32(code_point)
                    .expect("the Unicode property ranges contain only scalar values");
                let input = format!("TO{separator}KEN=unicode-hidden-secret");
                assert_eq!(
                    redact_secrets(&input),
                    "[redacted]",
                    "U+{code_point:04X} must not split a credential marker"
                );
            }
        }
    }

    #[test]
    fn url_userinfo_is_replaced_and_the_rest_kept() {
        let redacted = redact_secrets(
            "fatal: could not read from https://x-access-token:s3cr3t@github.com/o/r.git: 403",
        );
        assert_eq!(
            redacted,
            "fatal: could not read from https://[redacted]@github.com/o/r.git: 403"
        );
        assert_eq!(
            redact_secrets("see https://github.com/o/r/pull/1"),
            "see https://github.com/o/r/pull/1"
        );
    }

    #[test]
    fn failure_message_is_capped_on_a_character_boundary() {
        let long = "é".repeat(600);
        let message = failure_message(&long, 500).unwrap();
        assert_eq!(message.chars().count(), 501);
        assert!(message.ends_with('…'));
        assert_eq!(failure_message("  \n ", 500), None);
        assert_eq!(failure_message("short", 500).as_deref(), Some("short"));
    }
}
