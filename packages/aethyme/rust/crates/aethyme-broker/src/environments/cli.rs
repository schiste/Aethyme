//! `aethyme env`: environment profiles (#1209).
//!
//! `validate` and `plan` are read-only: neither spawns a process nor writes
//! host state. `plan` asks the host-resource coordinator for the same
//! advisory plan `broker advanced resources plan` prints, so there is exactly
//! one allocator.
//!
//! `--json` prints one object whose `schema` names its shape
//! (`aethyme.env-<command>/v1`); a refusal is `aethyme.env-error/v1` with
//! `code` and `next_action`.

use super::spec::{EnvironmentsFile, HostEnvironmentsFile};
use super::validate::Diagnostic;
use serde_json::Value;
use std::path::PathBuf;

mod dispatch;
mod options;
mod plan_render;
mod validate_plan;
mod workspace;

pub use dispatch::run;
pub(super) use options::parse_options;
use plan_render::{advisory_plans, render_plan};
use validate_plan::{run_plan, run_validate};
pub(super) use workspace::{check, compile_context, environment_failure, workspace};

pub const VALIDATE_SCHEMA: &str = "aethyme.env-validate/v1";

pub const PLAN_SCHEMA: &str = "aethyme.env-plan/v1";

pub const ERROR_SCHEMA: &str = "aethyme.env-error/v1";

pub const STATUS_SCHEMA: &str = "aethyme.env-status/v1";

pub const LIST_SCHEMA: &str = "aethyme.env-list/v1";

pub const HISTORY_SCHEMA: &str = "aethyme.env-history/v1";

pub const LOGS_SCHEMA: &str = "aethyme.env-logs/v1";

pub const SUPERVISE_SCHEMA: &str = "aethyme.env-supervise/v1";

pub const UP_SCHEMA: &str = "aethyme.env-up/v1";

pub const DOWN_SCHEMA: &str = "aethyme.env-down/v1";

pub const SWEEP_SCHEMA: &str = "aethyme.env-sweep/v1";

pub const PARK_SCHEMA: &str = "aethyme.env-park/v1";

pub const WAKE_SCHEMA: &str = "aethyme.env-wake/v1";

pub const RESTART_SCHEMA: &str = "aethyme.env-restart/v1";

pub const TOUCH_SCHEMA: &str = "aethyme.env-touch/v1";

pub const PIN_SCHEMA: &str = "aethyme.env-pin/v1";

pub const ROUTES_SCHEMA: &str = "aethyme.env-routes/v1";

pub const INFER_SCHEMA: &str = "aethyme.env-infer/v1";

pub const SHARED_SCHEMA: &str = "aethyme.env-shared/v1";

pub const CALIBRATE_SCHEMA: &str = "aethyme.env-calibrate/v1";

pub const BUDGETS_SCHEMA: &str = "aethyme.env-budgets/v1";

pub const CACHE_SCHEMA: &str = "aethyme.env-cache/v1";

pub const USAGE: &str = "\
aethyme env — declared runnable environments per worktree

Environments are declared in .aethyme/environments.toml: profiles made of
components (process, compose, container, static, hooks), each with its own
commands, health check and ports. Host pool limits live in
<host state>/environments.toml.
Every subcommand takes --json (one versioned object) and --repo <path>.

Usage:
  aethyme env validate [--json]
      Check the environments file statically: schema, unknown keys, runtime
      fields, depends_on cycles, health checks for routed components, pool
      limits and rule globs. Spawns nothing and writes nothing.
  aethyme env plan [--profile <name>] [--json]
      Compile a profile (default: default_profile, else the first) and print
      its component order, the pinned snapshot digest, and the reservation
      and capacity requests with the host-resource coordinator's advisory
      plan for each. Read-only; a later acquire may race and is authoritative.
  aethyme env status [<id>] [--json]
      This worktree's environments (or one, by id or 8+ character prefix):
      phase, components with their identities, last error, recent
      transitions, and whether the host supervisor is running. Read-only.
  aethyme env list [--all] [--json]
      Environments of this repository (--all: every repository on this host).
  aethyme env history <id> [--limit N] [--json]
      The environment's recorded phase transitions, oldest first.
  aethyme env logs <id> [<component>] [--phase run|build|provision|template|stop|destroy] [--run last] [--tail N] [--json]
      The last N (default 50) lines of each component log, or of one. The
      runtime output (run) and each hook phase have their own log; without
      --phase every log that exists is shown. --run last starts at the last
      run's timestamped start marker. Retention: [logs] max_bytes and keep in
      the host environments.toml.
  aethyme env infer [--range <rev-range>] [--json]
      The minimum profile this worktree's changes need: [[rules]] globs over
      the diff against its base (committed, uncommitted and untracked, both
      sides of renames), the rules that fired with their paths, and the
      paths no rule matched. --range evaluates every commit in a range and
      prints how many would need each profile, for tuning rules.
  aethyme env up [--profile <name> [--reason <text>]] [--component <name>]... [--wait <seconds>] [--reconfigure [--recreate <component>]...] [--json]
      Make sure this worktree's environment is up: create it, or return it
      if already active. Reserves its namespace and ports, waits up to
      --wait (default 300) for pool capacity, provisions, starts and
      health-checks every component in dependency order, and prints its
      ports, URLs and variables. Without --profile it uses the inferred
      minimum (`env infer`); a lower profile is refused, a higher one needs
      --reason and is recorded. An environment of this worktree below the
      minimum is destroyed and replaced. It prints its
      ports, URLs and the AETHYME_ENV_* variables. A failure rolls back and
      leaves the environment `failed` with its error. A changed profile
      needs --reconfigure, which keeps the environment and changes only
      what changed: unchanged components keep their data, changed and
      removed ones are destroyed, added ones provisioned. Destroying a
      component that holds data (it provisions, or runs in a container
      engine) needs --recreate <component>. Optional components start only
      when named with --component or enabled by a changed path matching
      their enabled_by, and stay selected; selecting one needs no
      --reconfigure.
  aethyme env down <id> [--json]
      Destroy the environment (reverse dependency order) and release its
      leases only after every destroy hook succeeded. A failing destroy
      leaves it `destroy_failed` with its leases held.
  aethyme env destroy <id> --retry | --abandon --reason <text> [--json]
      --retry runs destroy again. --abandon releases the leases without
      running destroy and records what may have leaked; use it only for
      resources that are already gone.
  aethyme env park <id> [--json]
      Stop every component and return the environment's capacity units to
      its pool, keeping its namespace, ports and provisioned data. Only an
      active environment parks; parking a parked one does nothing.
  aethyme env wake <id> [--wait <seconds>] [--json]
      Acquire capacity (waiting up to --wait, default 300), start every
      component and wait for health. Without capacity it stays parked with
      capacity_timeout; a failed start rolls back to parked. `env up` on a
      parked environment wakes it.
  aethyme env restart <id> [<component>] [--json]
      Stop and start one component (or every running one, in dependency
      order) in place, then re-check its health. Ports, namespace, data and
      every other component are kept. Only an active environment restarts
      (not_active); a failed start leaves it active with last_error set.
  aethyme env exec <id> -- <command> [args...]
      Run a command against the environment: it wakes a parked environment,
      sets the AETHYME_ENV_* variables (namespace, ports, URLs, receipts),
      and marks the environment busy for the command's whole life, so it is
      never parked under a running test. Exits with the command's status.
  aethyme env touch <id> [--json]
      Record activity now (an mtime update; no database lock).
  aethyme env pin <id> --for <seconds> --reason <text> [--json]
      Keep the environment awake (up to the host cap, at most 24 h, and the
      repository's max_pin_seconds in environments.toml, which can only
      lower it). A cap of 0 disables new pins. The repository's
      max_exec_busy_seconds likewise lowers the host's cap on how long an
      `env exec` keeps it busy; `env up` refreshes both without a
      reconfigure. `env unpin <id>` ends an existing pin. Pins are recorded
      in the environment's history.
  aethyme env shared up|redeploy|destroy <name> [--force] [--json]
  aethyme env shared list [--json]
  aethyme env shared preview <name> [--wait <seconds>] [--json]
      Preview the checkout's shared profile in a separate worktree-owned
      environment, without switching the serving alias. The result prints
      its own URLs and can be removed with `env down <id>`.
      Host-scoped [[shared]] environments, owned by a ref instead of a
      session: never removed by session or worktree cleanup. `up` creates or
      wakes one at its ref's commit (an export, not a worktree); `redeploy`
      moves it to the ref's current commit by hold-and-swap (park, swap,
      wake: same ports and URLs, requests held meanwhile), rolling back if
      the new revision fails; the supervisor does this when the ref moves,
      at most every min_redeploy_interval_seconds (--force ignores it).
      Profiles with uses_shared get AETHYME_SHARED_<NAME>_URL/_PORT_<C>.
  aethyme env calibrate [--ram-fraction <0..1>] [--json]
      Propose `units` per profile and `limit` per pool from measured
      footprints (the supervisor samples active environments every 60 s:
      process-group RSS or container stats), so a full pool's p95 stays
      within --ram-fraction (default 0.5) of RAM minus any container-engine
      VM reservation. Prints a diff of environments.toml; never writes it.
      Profiles with fewer than 10 samples are reported as insufficient.
      Declared budgets with 10+ successful runs get a proposal too: p95
      plus 50% headroom, to raise one whose p50 is over or tighten one more
      than twice that.
  aethyme env budgets [--act] [--json]
      Compare recorded timings and measured footprints with the
      [budgets.seconds] / [budgets.memory_mib] declared in environments.toml:
      per metric (up.<profile> for a warm up, up.cold for one that
      provisioned, park, down, provision|start|health.<component>, any
      duration a hook reports in its receipt's metrics object,
      memory.<profile>)
      the count, p50, p95, latest, the trend between the older and newer
      halves of the window, and ok (p95 within budget), watch (only p50
      within), over, no-data or no-budget. Timings are not recorded under
      CI unless AETHYME_ENV_TIMINGS=1. --act carries out
      [budgets.outcomes]: a metric over budget, or failing more than
      failure_rate_pct, for `windows` consecutive windows (default 3; a
      window is an evaluation with new runs) is reported through the
      default branch's [[automation.outcomes]] source =
      \"budget:environments\" rule (one issue per metric, the rule's labels),
      or, without that rule and with issue = true, opens one issue through
      `broker advanced issues upsert`; both under the repository's
      [automation] policy. Back to ok, it is resolved. The supervisor does
      this every 15 minutes. Without --act, read-only.
  aethyme env prebuild [--run [--name <name>]] [--json]
      [[prebuild]] entries on the default branch (#1237): keep a component's
      template, or its cacheable build output (artifact = \"build\"), for the
      tip of `ref` (default_branch, integration or any local ref) built
      before anyone asks. The supervisor checks every 5 minutes, and a
      fetch or merge of the default branch starts it: when the tip's digest
      (computed as `env up` does, in a host-owned shared clone) has nothing
      published, it builds once a `when` condition holds (host_idle: no
      environment active for quiet_minutes; inside:/outside:HH:MM-HH:MM,
      local time) and host memory in use is at most max_memory_pct,
      passing AETHYME_PREBUILD_NAME/_REF/_COMMIT/_DIGEST and, with
      derive_from_previous, AETHYME_PREBUILD_PREVIOUS_ID/_DIGEST, then keeps
      the newest `keep` templates. A preemptible build is stopped when an
      environment becomes active or memory passes the cap, and builds
      again in the next window. A failure keeps the previous template,
      is not retried until the digest changes, and is reported through
      [[automation.outcomes]] source = \"prebuild:<name>\" when declared;
      each run is timed as prebuild.<name>. Without --run, read-only
      status; --run builds a missing template now, ignoring the gate and an
      earlier failure.
  aethyme env cache list|prune [--all] [--json]
      Content-addressed build outputs (build + cache_inputs, output in
      build_output or serve_dir) shared across worktrees, and database
      templates (template + template_inputs, AETHYME_ENV_TEMPLATE_ID to
      provision). `prune` evicts unused entries, least recently used first,
      down to AETHYME_ENV_CACHE_MAX_BYTES (default 8 GiB), or all unused ones
      with --all; templates go only through their template_destroy, and a
      component's template_keep (or its prebuild's keep) newest templates
      are never evicted. A new template evicts older ones beyond
      template_keep unless a live environment uses them. Building one
      digest holds its key: a concurrent `env up` waits for it, until the
      builder's own deadline (a prebuild's timeout_seconds) when that is
      past 30 minutes.
  aethyme env routes [--json]
      The route table the built-in proxy serves on 127.0.0.1:4180
      (AETHYME_ENV_PROXY_PORT): <component>.<namespace>.<route_domain> and
      <namespace>.<route_domain> per routed component, with the upstream port
      while active. A request to a parked environment's host wakes it and is
      held until it is healthy. Reach a host with your browser
      (*.localhost) or with `curl -H 'Host: <host>' http://127.0.0.1:4180/`.
  aethyme env sweep [--json]
      Destroy environments whose worktree no longer exists (from a
      temporary export of their recorded commit) and retry failed destroys
      (at most 5 times). The supervisor runs this on its own.
  aethyme env supervise [--ensure] [--json]
      Run the host supervisor in the foreground (one per host user; a second
      exits at once). --ensure instead starts one in the background if none
      runs and returns when it is up. It exits by itself after
      AETHYME_ENV_SUPERVISOR_LINGER_SECONDS (default 300) with nothing to
      supervise.
";

pub(super) struct Failure {
    pub(super) code: &'static str,
    pub(super) message: String,
    pub(super) next_action: String,
    pub(super) exit: u8,
}

pub(super) struct Options {
    pub(super) json: bool,
    pub(super) repo: Option<PathBuf>,
    pub(super) profile: Option<String>,
    pub(super) positional: Vec<String>,
    pub(super) all: bool,
    pub(super) ensure: bool,
    pub(super) tail: usize,
    /// `env logs --phase <phase>` (#1522).
    pub(super) phase: Option<String>,
    /// `env logs --run last` (#1522).
    pub(super) last_run: bool,
    pub(super) limit: usize,
    pub(super) wait_seconds: u64,
    pub(super) reconfigure: bool,
    /// `env up --recreate <component>` (E20), repeatable.
    pub(super) recreate: Vec<String>,
    /// `env up --component <name>` (E20), repeatable.
    pub(super) components: Vec<String>,
    pub(super) retry: bool,
    pub(super) abandon: bool,
    pub(super) reason: Option<String>,
    pub(super) pin_seconds: Option<u64>,
    pub(super) range: Option<String>,
    pub(super) force: bool,
    pub(super) ram_fraction: f64,
    /// `env budgets --act` (#1239): carry out breach outcomes.
    pub(super) act: bool,
    /// `env prebuild --run [--name <n>]` (#1237).
    pub(super) run: bool,
    pub(super) name: Option<String>,
}

pub(super) struct Workspace {
    pub(super) worktree_root: PathBuf,
    pub(super) repo: crate::GitRepo,
}

/// Everything `validate` and `plan` share: both files parsed and checked.
pub(super) struct Checked {
    pub(super) file: Option<EnvironmentsFile>,
    pub(super) host: HostEnvironmentsFile,
    pub(super) host_label: String,
    pub(super) digest: String,
    pub(super) diagnostics: Vec<Diagnostic>,
}

pub(super) type Output = (Value, String, u8);

struct AdvisoryPlans {
    reservation: Value,
    capacity: Option<Value>,
    host_state: &'static str,
}
