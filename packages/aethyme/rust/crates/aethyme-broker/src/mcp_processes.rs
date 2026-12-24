//! MCP server processes and their browser children, attributed to the agent
//! process that owns them, and an opt-in, exact-PID reclaim of those held by
//! agents that have been idle.
//!
//! Every Codex or Claude Code process starts its own copy of every configured
//! stdio MCP server and keeps it until the agent exits. The servers (and the
//! Chrome processes some of them launch) are the agent's children, so the
//! parent chain names the owner.
//!
//! Observation only unless the caller asks for `--reclaim-mcp --apply`. The
//! reclaim signals only processes in a tree whose root is a classified MCP
//! server that is the direct child of an agent process, never the agent, and
//! re-reads the process table immediately before each signal so a reused PID
//! is not hit.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::Duration;

mod apply;
mod assemble;
mod browser;
mod host;
mod kinds;
mod plan;
mod reclaim;
mod report;
mod table;

use apply::apply;
pub(crate) use apply::parse_cpu_seconds;
pub(crate) use assemble::build;
pub(crate) use browser::is_browser;
use browser::is_tool_browser_orphan;
pub(crate) use host::SystemHost;
use host::tty_idle_ms;
pub(crate) use kinds::agent_kind;
pub(crate) use kinds::classify_server;
pub(crate) use plan::Activity;
use plan::AgentPlan;
pub(crate) use plan::Host;
use plan::IDLE_SIGNAL;
use plan::Outcome;
use plan::ProcessOutcome;
use plan::RESTART_NOTE;
pub(crate) use plan::Reclaim;
use plan::ReclaimTotals;
use plan::UnitPlan;
use reclaim::identity_matches;
#[cfg(test)]
use reclaim::judge;
pub(crate) use reclaim::reclaim;
use report::AgentMcp;
pub(crate) use report::BrokerEvidence;
pub(crate) use report::KindTotals;
pub(crate) use report::McpReport;
use report::Tree;
use report::Unattributed;
use table::Table;

/// Most agents listed individually; the rest are counted.
const AGENT_LIMIT: usize = 50;

/// Parent-chain depth bound; a longer or cyclic chain attributes nothing.
const CHAIN_LIMIT: usize = 64;

/// Wait between SIGTERM and SIGKILL.
pub(crate) const GRACE: Duration = Duration::from_secs(5);

/// Gap between the two CPU-time samples that prove an agent quiet.
pub(crate) const SAMPLE_GAP: Duration = Duration::from_secs(2);

/// What the caller said about reclaiming.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ReclaimOptions {
    pub idle_hours: u64,
    pub apply: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
pub(crate) enum ServerKind {
    MordorMcp,
    GoogleMcpServer,
    PlaywrightMcp,
    ChromeDevtoolsMcp,
    Chau7,
    OtherMcp,
}

impl ServerKind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::MordorMcp => "mcp-mordor",
            Self::GoogleMcpServer => "google-mcp-server",
            Self::PlaywrightMcp => "playwright-mcp",
            Self::ChromeDevtoolsMcp => "chrome-devtools-mcp",
            Self::Chau7 => "chau7",
            Self::OtherMcp => "other-mcp",
        }
    }
}

/// One row of a process table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProcRow {
    pub pid: i64,
    pub ppid: i64,
    pub rss_bytes: u64,
    /// `ps -o lstart` text; with the pid it identifies one process.
    pub started: String,
    pub command: String,
}

// ---------------------------------------------------------------- tables

// ---------------------------------------------------------------- report

// ---------------------------------------------------------------- reclaim

// ---------------------------------------------------------------- system

impl Host for SystemHost {
    fn activity(&mut self, pids: &[i64]) -> BTreeMap<i64, Activity> {
        let mut out = BTreeMap::new();
        if pids.is_empty() {
            return out;
        }
        let list = pids
            .iter()
            .map(i64::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let Ok(crate::bounded_output::LimitedOutput::Completed(output)) =
            crate::bounded_output::output_limited(
                std::process::Command::new(crate::system_programs::ps()).args([
                    "-ww",
                    "-p",
                    &list,
                    "-o",
                    "pid=,tty=,time=",
                ]),
                Duration::from_secs(2),
                1024 * 1024,
            )
        else {
            return out;
        };
        let text = String::from_utf8_lossy(&output.stdout);
        for line in text.lines() {
            let fields: Vec<_> = line.split_whitespace().collect();
            let [pid, tty, time] = fields[..] else {
                continue;
            };
            let Ok(pid) = pid.parse::<i64>() else {
                continue;
            };
            out.insert(
                pid,
                Activity {
                    cpu_seconds: parse_cpu_seconds(time),
                    tty_idle_ms: tty_idle_ms(tty),
                },
            );
        }
        out
    }

    fn table(&mut self) -> Option<Vec<ProcRow>> {
        crate::resource_pressure::capture_proc_rows()
    }

    #[cfg(unix)]
    fn signal(&mut self, pid: i64, kill: bool) -> Result<(), std::io::Error> {
        let pid = libc::pid_t::try_from(pid)
            .map_err(|_| std::io::Error::from_raw_os_error(libc::EINVAL))?;
        if pid <= 1 {
            return Err(std::io::Error::from_raw_os_error(libc::EINVAL));
        }
        let signal = if kill { libc::SIGKILL } else { libc::SIGTERM };
        // SAFETY: `pid` is one positive, exact process id that `apply`
        // re-verified against a fresh process table immediately before this
        // call; a positive pid addresses a single process, never a group.
        if unsafe { libc::kill(pid, signal) } == 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error())
        }
    }

    #[cfg(not(unix))]
    fn signal(&mut self, _pid: i64, _kill: bool) -> Result<(), std::io::Error> {
        Err(std::io::Error::other("signals are unsupported here"))
    }

    fn pause(&mut self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(pid: i64, ppid: i64, rss_kib: u64, command: &str) -> ProcRow {
        ProcRow {
            pid,
            ppid,
            rss_bytes: rss_kib * 1024,
            started: format!("start-{pid}"),
            command: command.into(),
        }
    }

    const CODEX: &str = "/v/node/lib/node_modules/@openai/codex/vendor/bin/codex -c notify=[]";
    const CLAUDE: &str = "/Users/x/.local/bin/claude --settings {}";

    fn table() -> Vec<ProcRow> {
        vec![
            row(1, 0, 1, "launchd"),
            row(10, 1, 100, CODEX),
            row(11, 10, 10, "/v/bin/codex-code-mode-host --listen"),
            row(12, 10, 20, "npm exec @playwright/mcp@latest"),
            row(13, 12, 30, "node /x/.bin/playwright-mcp"),
            row(
                14,
                13,
                400,
                "/c/Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing --headless",
            ),
            row(15, 14, 50, "Google Chrome for Testing Helper (Renderer)"),
            row(16, 10, 5, "/x/bin/mcp-mordor --env prod"),
            row(17, 10, 5, "/x/bin/mcp-mordor --env staging"),
            row(20, 1, 90, CLAUDE),
            row(21, 20, 7, "/x/google-mcp-server --stdio"),
            row(22, 20, 6, "node /x/chrome-devtools-mcp/build/index.js"),
            row(23, 20, 4, "/Applications/Chau7.app/chau7-mcp"),
            row(24, 20, 3, "uvx some-mcp-tool --flag"),
            row(25, 20, 2, "zsh -c rg mcp somefile"),
            row(26, 20, 1, "cargo test -p mcp-thing"),
            // Wrapped through a shell: owned, but not a direct child.
            row(27, 20, 1, "/bin/sh -c wrapper"),
            row(28, 27, 9, "node /x/foo-mcp-server/index.js"),
            // An MCP server and a browser nobody owns.
            row(30, 1, 8, "/x/bin/mcp-mordor --env prod"),
            row(31, 1, 70, "/p/ms-playwright/chromium-1/headless_shell --x"),
            row(
                32,
                1,
                60,
                "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
            ),
        ]
    }

    #[test]
    fn classifies_by_command_line() {
        assert_eq!(
            classify_server("/x/bin/mcp-mordor --env prod"),
            Some(ServerKind::MordorMcp)
        );
        assert_eq!(
            classify_server("/x/google-mcp-server"),
            Some(ServerKind::GoogleMcpServer)
        );
        assert_eq!(
            classify_server("npm exec @playwright/mcp@latest"),
            Some(ServerKind::PlaywrightMcp)
        );
        assert_eq!(
            classify_server("node .bin/playwright-mcp"),
            Some(ServerKind::PlaywrightMcp)
        );
        assert_eq!(
            classify_server("node x/chrome-devtools-mcp/a.js"),
            Some(ServerKind::ChromeDevtoolsMcp)
        );
        assert_eq!(
            classify_server("/Applications/Chau7.app/chau7-mcp"),
            Some(ServerKind::Chau7)
        );
        assert_eq!(classify_server("uvx other-mcp"), Some(ServerKind::OtherMcp));
        for not_a_server in [
            CODEX,
            CLAUDE,
            "zsh -c rg mcp file",
            "rg mcp",
            "cargo test -p mcp-x",
            "/usr/bin/python3 /x/mcpython.py",
            "node /x/server.js",
        ] {
            assert_eq!(classify_server(not_a_server), None, "{not_a_server}");
        }
        assert_eq!(agent_kind(CODEX), Some("codex"));
        assert_eq!(agent_kind(CLAUDE), Some("claude"));
        assert_eq!(agent_kind("claude --chrome-native-host"), None);
        assert_eq!(
            agent_kind("node /a/@anthropic-ai/claude-code/cli.js"),
            Some("claude")
        );
        assert_eq!(agent_kind("/v/bin/codex-code-mode-host"), None);
        assert!(is_browser("/c/Google Chrome for Testing --headless"));
        assert!(is_browser("/p/chromium-1/headless_shell"));
        assert!(!is_browser("node server.js"));
    }

    #[test]
    fn attributes_trees_to_the_owning_agent_with_counts_and_rss() {
        let report = build(&table());
        let codex = report.agents.iter().find(|a| a.agent_pid == 10).unwrap();
        assert_eq!(codex.agent_kind, "codex");
        assert_eq!(codex.mcp_servers, 3);
        // npm exec + node + chrome + helper, plus two mordor servers.
        assert_eq!(codex.process_count, 6);
        assert_eq!(codex.rss_bytes, (20 + 30 + 400 + 50 + 5 + 5) * 1024);
        assert_eq!(codex.browser_process_count, 2);
        assert_eq!(codex.browser_rss_bytes, 450 * 1024);
        assert_eq!(codex.by_kind["mcp-mordor"].servers, 2);
        assert_eq!(codex.by_kind["playwright-mcp"].processes, 4);
        assert_eq!(codex.indirect_servers, 0);
        let claude = report.agents.iter().find(|a| a.agent_pid == 20).unwrap();
        assert_eq!(claude.mcp_servers, 5);
        assert_eq!(claude.indirect_servers, 1);
        assert!(claude.by_kind.contains_key("google-mcp-server"));
        assert!(claude.by_kind.contains_key("chrome-devtools-mcp"));
        assert!(claude.by_kind.contains_key("chau7"));
        assert!(claude.by_kind.contains_key("other-mcp"));
        // The shell and the cargo run are not servers.
        assert_eq!(claude.process_count, 5);
        assert_eq!(report.unattributed.mcp_servers, 1);
        assert_eq!(
            report.unattributed.by_kind["mcp-mordor"].rss_bytes,
            8 * 1024
        );
        // The user's own Chrome is not a tool browser; the headless one is.
        assert_eq!(report.unattributed.orphan_browser_processes, 1);
        assert_eq!(report.by_kind["mcp-mordor"].servers, 2);
        let json = serde_json::to_string(&report).unwrap();
        assert!(!json.contains("--env"), "{json}");
    }

    #[test]
    fn cycles_and_missing_parents_attribute_nothing() {
        let rows = vec![
            row(10, 11, 1, "/x/mcp-mordor"),
            row(11, 10, 1, "/x/mcp-mordor"),
            row(12, 999, 1, "/x/mcp-mordor"),
        ];
        let report = build(&rows);
        assert_eq!(report.agent_count, 0);
        // The orphan with a missing parent chain is unattributed, not owned.
        assert_eq!(report.unattributed.mcp_servers, 1);
    }

    #[test]
    fn cpu_time_formats_parse() {
        assert_eq!(parse_cpu_seconds("0:00.01"), Some(0.01));
        assert_eq!(parse_cpu_seconds("26:39.07"), Some(26.0 * 60.0 + 39.07));
        assert_eq!(parse_cpu_seconds("01:02:03"), Some(3723.0));
        assert_eq!(parse_cpu_seconds("1-00:00:01"), Some(86_401.0));
        assert_eq!(parse_cpu_seconds("junk"), None);
    }

    #[test]
    fn judge_requires_idle_evidence_quiet_cpu_and_no_active_session() {
        let quiet = Activity {
            cpu_seconds: Some(5.0),
            tty_idle_ms: Some(48 * 3_600_000),
        };
        let floor = 24 * 3_600_000;
        assert_eq!(
            judge(&quiet, &quiet, None, floor),
            (Some(48 * 3_600_000), vec![])
        );
        let busy = Activity {
            cpu_seconds: Some(5.5),
            ..quiet.clone()
        };
        assert_eq!(judge(&quiet, &busy, None, floor).1, ["cpu_advancing"]);
        let no_tty = Activity {
            tty_idle_ms: None,
            ..quiet.clone()
        };
        assert_eq!(judge(&no_tty, &no_tty, None, floor).1, ["no_idle_evidence"]);
        // A broker session supplies evidence a terminal cannot, and an active
        // one protects the agent even with an old terminal.
        let session = BrokerEvidence {
            active_owner: false,
            min_idle_ms: Some(30 * 3_600_000),
        };
        assert!(judge(&no_tty, &no_tty, Some(session), floor).1.is_empty());
        let active = BrokerEvidence {
            active_owner: true,
            ..session
        };
        assert_eq!(
            judge(&quiet, &quiet, Some(active), floor).1,
            ["active_broker_session"]
        );
        let recent = BrokerEvidence {
            min_idle_ms: Some(1000),
            active_owner: false,
        };
        assert_eq!(
            judge(&quiet, &quiet, Some(recent), floor).1,
            ["not_idle_long_enough"]
        );
        let unreadable = Activity::default();
        assert_eq!(
            judge(&unreadable, &unreadable, None, floor).1,
            ["no_idle_evidence", "cpu_unknown"]
        );
    }

    struct Fake {
        rows: Vec<ProcRow>,
        activity: BTreeMap<i64, Activity>,
        signals: Vec<(i64, bool)>,
        /// Pids that exit on SIGTERM.
        die_on_term: BTreeSet<i64>,
        pauses: Vec<Duration>,
    }

    impl Host for Fake {
        fn activity(&mut self, pids: &[i64]) -> BTreeMap<i64, Activity> {
            pids.iter()
                .filter_map(|pid| Some((*pid, self.activity.get(pid)?.clone())))
                .collect()
        }
        fn table(&mut self) -> Option<Vec<ProcRow>> {
            Some(self.rows.clone())
        }
        fn signal(&mut self, pid: i64, kill: bool) -> Result<(), std::io::Error> {
            self.signals.push((pid, kill));
            if kill || self.die_on_term.contains(&pid) {
                self.rows.retain(|row| row.pid != pid);
            }
            Ok(())
        }
        fn pause(&mut self, duration: Duration) {
            self.pauses.push(duration);
        }
    }

    fn idle_activity(pid_hours: &[(i64, i64)]) -> BTreeMap<i64, Activity> {
        pid_hours
            .iter()
            .map(|(pid, hours)| {
                (
                    *pid,
                    Activity {
                        cpu_seconds: Some(1.0),
                        tty_idle_ms: Some(hours * 3_600_000),
                    },
                )
            })
            .collect()
    }

    fn fake(activity: BTreeMap<i64, Activity>, die: &[i64]) -> Fake {
        Fake {
            rows: table(),
            activity,
            signals: Vec::new(),
            die_on_term: die.iter().copied().collect(),
            pauses: Vec::new(),
        }
    }

    #[test]
    fn dry_run_lists_what_would_stop_and_signals_nothing() {
        let mut report = build(&table());
        let mut host = fake(idle_activity(&[(10, 30), (20, 1)]), &[]);
        reclaim(
            &mut report,
            ReclaimOptions {
                idle_hours: 24,
                apply: false,
            },
            &BTreeMap::new(),
            &mut host,
        );
        assert!(host.signals.is_empty());
        let plan = report.reclaim.as_ref().unwrap();
        assert_eq!(plan.mode, "dry_run");
        let codex = plan.agents.iter().find(|a| a.agent_pid == 10).unwrap();
        assert!(codex.eligible && codex.reasons.is_empty());
        assert_eq!(codex.units.len(), 3);
        assert!(
            codex
                .units
                .iter()
                .flat_map(|u| &u.processes)
                .all(|p| p.outcome == Outcome::WouldTerminate)
        );
        let claude = plan.agents.iter().find(|a| a.agent_pid == 20).unwrap();
        assert!(!claude.eligible);
        assert_eq!(claude.reasons, ["not_idle_long_enough"]);
        assert_eq!(plan.totals.agents_eligible, 1);
        assert_eq!(plan.totals.processes, 6);
        assert!(plan.restart_note.contains("not verified"));
    }

    #[test]
    fn apply_terminates_exact_tree_pids_children_first_and_kills_stragglers_never_the_agent() {
        let mut report = build(&table());
        // Only the playwright node (13) ignores SIGTERM.
        let mut host = fake(
            idle_activity(&[(10, 30), (20, 30)]),
            &[12, 14, 15, 16, 17, 21, 22, 23, 24],
        );
        let mut busy_claude = host.activity.clone();
        busy_claude.insert(
            20,
            Activity {
                cpu_seconds: Some(1.0),
                tty_idle_ms: None,
            },
        );
        // Claude keeps no terminal evidence: kept. Codex is reclaimed.
        host.activity = busy_claude;
        reclaim(
            &mut report,
            ReclaimOptions {
                idle_hours: 24,
                apply: true,
            },
            &BTreeMap::new(),
            &mut host,
        );
        let signalled: BTreeSet<i64> = host.signals.iter().map(|(pid, _)| *pid).collect();
        // Exactly the codex trees: 12-15, 16, 17. Never 10, 11, nor claude's.
        assert_eq!(signalled, BTreeSet::from([12, 13, 14, 15, 16, 17]));
        assert!(!signalled.contains(&10) && !signalled.contains(&11));
        // The deepest process of the playwright tree is signalled before its root.
        let order: Vec<i64> = host
            .signals
            .iter()
            .filter(|(_, kill)| !kill)
            .map(|(p, _)| *p)
            .collect();
        let at = |pid: i64| order.iter().position(|p| *p == pid).unwrap();
        assert!(at(15) < at(14) && at(14) < at(13) && at(13) < at(12));
        // 13 survived SIGTERM and was SIGKILLed after the grace period.
        assert_eq!(
            host.signals
                .iter()
                .filter(|(_, kill)| *kill)
                .collect::<Vec<_>>(),
            [&(13, true)]
        );
        assert_eq!(host.pauses, [SAMPLE_GAP, GRACE]);
        let plan = report.reclaim.as_ref().unwrap();
        assert_eq!(plan.totals.killed, 1);
        assert_eq!(plan.totals.exited_after_term, 5);
        assert_eq!(plan.totals.terminated, 0);
        let claude = plan.agents.iter().find(|a| a.agent_pid == 20).unwrap();
        assert!(!claude.eligible && claude.reasons == ["no_idle_evidence"]);
    }

    #[test]
    fn a_reused_pid_or_moved_parent_is_not_signalled() {
        let mut report = build(&table());
        let mut host = fake(idle_activity(&[(10, 30)]), &[]);
        // Between the plan and the signal, pid 16 became a different program
        // and pid 17 was adopted by another parent.
        for row in &mut host.rows {
            if row.pid == 16 {
                row.started = "later".into();
            }
            if row.pid == 17 {
                row.ppid = 1;
            }
        }
        reclaim(
            &mut report,
            ReclaimOptions {
                idle_hours: 24,
                apply: true,
            },
            &BTreeMap::new(),
            &mut host,
        );
        let signalled: BTreeSet<i64> = host.signals.iter().map(|(pid, _)| *pid).collect();
        assert!(
            !signalled.contains(&16) && !signalled.contains(&17),
            "{signalled:?}"
        );
        assert!(signalled.contains(&12));
        let plan = report.reclaim.as_ref().unwrap();
        assert!(plan.totals.skipped_or_failed >= 2);
    }

    #[test]
    fn indirect_and_unattributed_servers_are_never_reclaim_units() {
        let mut report = build(&table());
        let mut host = fake(idle_activity(&[(20, 30)]), &[]);
        reclaim(
            &mut report,
            ReclaimOptions {
                idle_hours: 1,
                apply: true,
            },
            &BTreeMap::new(),
            &mut host,
        );
        let signalled: BTreeSet<i64> = host.signals.iter().map(|(pid, _)| *pid).collect();
        for never in [27, 28, 30, 31, 32, 20, 25, 26] {
            assert!(!signalled.contains(&never), "{never} was signalled");
        }
        assert!(signalled.contains(&21));
    }
}
