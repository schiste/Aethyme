//! Chau7 MCP calls made by the broker when a session gets a short name.
//!
//! Tab selection stays fail-closed: a session is matched by its worktree and
//! branch when possible, then by its explicitly recorded tab name or previous
//! broker-generated title. A missing or ambiguous match never renames a tab.

use crate::{Chau7Tab, Session, resolve_session_tab};
use serde::Serialize;
use serde_json::{Value, json};
use std::env;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

mod client;
mod identity;
mod rename;
mod resolve;
mod responses;
mod shutdown;

use client::McpStdioClient;
use identity::session_tab_title;
use rename::Chau7Api;
pub(crate) use rename::rename_session_tab;
#[cfg(test)]
use rename::rename_session_tab_with_api;
use resolve::TabResolution;
use resolve::resolve_target_tab_id;
use responses::read_responses;

const MCP_PROTOCOL_VERSION: &str = "2025-06-18";

const MCP_RESPONSE_TIMEOUT: Duration = Duration::from_secs(3);

const MCP_BRIDGE_SHUTDOWN_GRACE: Duration = Duration::from_millis(200);

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub(crate) enum SessionTabRename {
    Renamed { tab_id: String, title: String },
    NotApplicable { reason: String },
    Pending { reason: String },
    Refused { reason: String },
}

pub(crate) fn rename_session_tab_if_applicable(
    session: &Session,
    previous_short_name: Option<&str>,
    repository_name_fallback: Option<&str>,
) -> SessionTabRename {
    if session
        .tab_name
        .as_deref()
        .is_some_and(|name| !name.trim().is_empty())
    {
        rename_session_tab(session, previous_short_name, repository_name_fallback)
    } else {
        SessionTabRename::NotApplicable {
            reason: "no Chau7 tab name was given or stored for this session".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SessionTabIdentity<'a> {
    id: i64,
    worktree_path: &'a str,
    branch: &'a str,
    repository_name: Option<&'a str>,
    tab_name: Option<&'a str>,
    short_name: &'a str,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct FakeApi {
        tabs: Vec<Chau7Tab>,
        renamed: Vec<(String, String)>,
        rename_error: Option<String>,
    }

    impl Chau7Api for FakeApi {
        fn tabs(&mut self) -> Result<Vec<Chau7Tab>, String> {
            Ok(self.tabs.clone())
        }

        fn rename_tab(&mut self, tab_id: &str, title: &str) -> Result<(), String> {
            self.renamed.push((tab_id.into(), title.into()));
            self.rename_error.clone().map_or(Ok(()), Err)
        }
    }

    fn session() -> SessionTabIdentity<'static> {
        SessionTabIdentity {
            id: 41,
            worktree_path: "/work/session",
            branch: "agent/session",
            repository_name: Some("Aethyme"),
            tab_name: Some("Broker task"),
            short_name: "Broker titles",
        }
    }

    fn tab(id: &str, cwd: &str, branch: &str, title: &str) -> Chau7Tab {
        Chau7Tab {
            tab_id: id.into(),
            tab_name: Some(title.into()),
            cwd: Some(cwd.into()),
            repo_root: Some("/work/Aethyme".into()),
            repo_name: Some("Aethyme".into()),
            git_branch: Some(branch.into()),
            ai_provider: Some("codex".into()),
            status: Some("idle".into()),
            is_mcp_controlled: Some(true),
        }
    }

    #[test]
    fn worktree_and_branch_select_the_session_tab_and_apply_the_composed_title() {
        let mut api = FakeApi {
            tabs: vec![tab(
                "tab_9",
                "/work/session",
                "agent/session",
                "Broker task",
            )],
            ..FakeApi::default()
        };

        let outcome = rename_session_tab_with_api(&session(), None, &mut api);

        assert_eq!(
            outcome,
            SessionTabRename::Renamed {
                tab_id: "tab_9".into(),
                title: "41 - Broker titles".into(),
            }
        );
        assert_eq!(
            api.renamed,
            vec![("tab_9".into(), "41 - Broker titles".into())]
        );
    }

    #[test]
    fn repo_root_identifies_the_repository_when_tab_list_omits_repo_name() {
        let mut api = FakeApi {
            tabs: vec![tab("tab_9", "/work/repo-root", "main", "Broker task")],
            ..FakeApi::default()
        };
        api.tabs[0].repo_name = None;
        let mut identity = session();
        identity.worktree_path = "/work/session-not-open";

        let outcome = rename_session_tab_with_api(&identity, None, &mut api);

        assert_eq!(
            outcome,
            SessionTabRename::Renamed {
                tab_id: "tab_9".into(),
                title: "41 - Broker titles".into(),
            }
        );
    }

    #[test]
    fn previous_broker_title_identifies_a_reused_session_tab() {
        let mut api = FakeApi {
            tabs: vec![tab(
                "tab_9",
                "/work/repo-root",
                "main",
                "41 - Previous title",
            )],
            ..FakeApi::default()
        };
        let mut identity = session();
        identity.worktree_path = "/work/session-not-open";

        let outcome = rename_session_tab_with_api(&identity, Some("Previous title"), &mut api);

        assert_eq!(
            outcome,
            SessionTabRename::Renamed {
                tab_id: "tab_9".into(),
                title: "41 - Broker titles".into(),
            }
        );
    }

    #[test]
    fn missing_or_ambiguous_tab_never_calls_rename() {
        let mut missing = FakeApi::default();
        assert!(matches!(
            rename_session_tab_with_api(&session(), None, &mut missing),
            SessionTabRename::Pending { .. }
        ));
        assert!(missing.renamed.is_empty());

        let mut ambiguous = FakeApi {
            tabs: vec![
                tab("tab_9", "/work/repo-root", "main", "Broker task"),
                tab("tab_10", "/work/other", "main", "Broker task"),
            ],
            ..FakeApi::default()
        };
        let mut identity = session();
        identity.worktree_path = "/work/session-not-open";
        assert!(matches!(
            rename_session_tab_with_api(&identity, None, &mut ambiguous),
            SessionTabRename::Refused { .. }
        ));
        assert!(ambiguous.renamed.is_empty());
    }

    #[test]
    fn branch_divergence_refuses_even_when_the_old_title_matches() {
        let mut api = FakeApi {
            tabs: vec![tab(
                "tab_9",
                "/work/session",
                "different-branch",
                "Broker task",
            )],
            ..FakeApi::default()
        };

        assert!(matches!(
            rename_session_tab_with_api(&session(), None, &mut api),
            SessionTabRename::Refused { .. }
        ));
        assert!(api.renamed.is_empty());
    }

    #[test]
    fn api_failure_is_retryable_and_idempotent_titles_skip_the_write() {
        let mut failing = FakeApi {
            tabs: vec![tab(
                "tab_9",
                "/work/session",
                "agent/session",
                "Broker task",
            )],
            rename_error: Some("control is required".into()),
            ..FakeApi::default()
        };
        assert!(matches!(
            rename_session_tab_with_api(&session(), None, &mut failing),
            SessionTabRename::Pending { .. }
        ));
        assert_eq!(failing.renamed.len(), 1);

        let mut already_named = FakeApi {
            tabs: vec![tab(
                "tab_9",
                "/work/session",
                "agent/session",
                "41 - Broker titles",
            )],
            ..FakeApi::default()
        };
        assert!(matches!(
            rename_session_tab_with_api(&session(), None, &mut already_named),
            SessionTabRename::Renamed { .. }
        ));
        assert!(already_named.renamed.is_empty());
    }

    #[test]
    fn a_known_repository_name_excludes_tabs_from_other_repositories() {
        let mut api = FakeApi {
            tabs: vec![Chau7Tab {
                repo_name: Some("AnotherRepo".into()),
                ..tab("tab_9", "/work/repo-root", "main", "Broker task")
            }],
            ..FakeApi::default()
        };
        let mut identity = session();
        identity.worktree_path = "/work/session-not-open";

        assert!(matches!(
            rename_session_tab_with_api(&identity, None, &mut api),
            SessionTabRename::Pending { .. }
        ));
        assert!(api.renamed.is_empty());
    }

    #[test]
    fn title_fallback_requires_repository_identity() {
        let mut api = FakeApi {
            tabs: vec![tab("tab_9", "/work/repo-root", "main", "Broker task")],
            ..FakeApi::default()
        };
        let mut identity = session();
        identity.repository_name = None;
        identity.worktree_path = "/work/session-not-open";

        assert!(matches!(
            rename_session_tab_with_api(&identity, None, &mut api),
            SessionTabRename::Pending { .. }
        ));
        assert!(api.renamed.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn stdio_bridge_uses_mcp_tool_calls_for_tab_list_and_rename() {
        use std::os::unix::fs::PermissionsExt;

        let temp = tempfile::tempdir().unwrap();
        let bridge = temp.path().join("fake-chau7-mcp-bridge");
        std::fs::write(
            &bridge,
            r##"#!/bin/sh
IFS= read -r initialize || exit 10
printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18","capabilities":{},"serverInfo":{"name":"test","version":"1"}}}'
IFS= read -r notification || exit 11
IFS= read -r list_request || exit 12
case "$list_request" in *'"name":"tab_list"'*) ;; *) exit 13 ;; esac
printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"structuredContent":{"tabs":[{"tab_id":"tab_9","tab_name":"Broker task","cwd":"/work/session","repo_name":"Aethyme","git_branch":"agent/session"}]}}}'
IFS= read -r rename_request || exit 14
case "$rename_request" in *'"name":"tab_rename"'*) ;; *) exit 15 ;; esac
case "$rename_request" in *'"tab_id":"tab_9"'*) ;; *) exit 15 ;; esac
case "$rename_request" in *'"title":"41 - Broker titles"'*) ;; *) exit 15 ;; esac
printf '%s\n' '{"jsonrpc":"2.0","id":3,"result":{"structuredContent":{"renamed":true}}}'
"##,
        )
        .unwrap();
        let mut permissions = std::fs::metadata(&bridge).unwrap().permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&bridge, permissions).unwrap();

        let mut api = McpStdioClient::connect(&mut Command::new(&bridge))
            .unwrap_or_else(|error| panic!("fake bridge should initialize: {error}"));
        let tabs = api
            .tabs()
            .unwrap_or_else(|error| panic!("fake tab list should decode: {error}"));
        assert_eq!(tabs.len(), 1);
        assert_eq!(tabs[0].tab_id, "tab_9");
        api.rename_tab("tab_9", "41 - Broker titles")
            .unwrap_or_else(|error| panic!("fake rename should succeed: {error}"));
    }
}
