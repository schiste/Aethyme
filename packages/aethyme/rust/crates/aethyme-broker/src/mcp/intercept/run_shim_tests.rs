//! A launcher shim that cannot do its work: what it records, what it says
//! and the status it leaves. Every tool here fails to `exec`, so the test
//! process stays.

use super::*;

use std::os::unix::fs::PermissionsExt;

use super::super::managed::MatchSet;

struct Shim {
    _dir: tempfile::TempDir,
    host: PathBuf,
    bin: PathBuf,
}

impl Shim {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let shim = Self {
            host: root.join("host"),
            bin: root.join("bin"),
            _dir: dir,
        };
        std::fs::create_dir_all(&shim.bin).unwrap();
        shim
    }

    /// An `npx` that is found and cannot be executed.
    fn broken_npx(&self) -> &Self {
        let path = self.bin.join("npx");
        std::fs::write(&path, "#!/nonexistent/aethyme-interpreter\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        self
    }

    fn call(&self, args: &str, file: Option<Result<MatchFile, &'static str>>) -> ShimCall {
        ShimCall {
            name: "npx".into(),
            argv0: "npx".into(),
            rest: args.split_whitespace().map(OsString::from).collect(),
            compiled: file,
            host: Some(self.host.clone()),
            path_env: Some(self.bin.clone().into_os_string()),
            self_exe: Some(self.bin.join("no-such-aethyme")),
            guard: false,
            depth: 0,
            hops: 0,
            interactive: false,
            started: Instant::now(),
        }
    }

    /// `(name, outcome, reason)` of every recorded event.
    fn recorded(&self) -> Vec<(String, String, String)> {
        let text = std::fs::read_to_string(self.host.join("events.jsonl")).unwrap_or_default();
        text.lines()
            .map(|line| {
                let event: serde_json::Value = serde_json::from_str(line).unwrap();
                assert_eq!(event["command"], "intercept", "{event}");
                let field = |name: &str| event[name].as_str().unwrap_or_default().to_string();
                (field("name"), field("outcome"), field("reason"))
            })
            .collect()
    }
}

fn managed(args: ArgsMode) -> MatchFile {
    MatchFile {
        set: MatchSet {
            entries: vec![MatchEntry {
                name: "devtools".into(),
                packages: vec!["example-devtools-mcp".into()],
                executables: Vec::new(),
                repair: RepairMode::Auto,
                args,
                version: None,
                base_args: Vec::new(),
                replaceable: true,
            }],
        },
        shim_dir: None,
    }
}

fn event(name: &str, outcome: &str, reason: &str) -> (String, String, String) {
    (name.into(), outcome.into(), reason.into())
}

#[test]
fn a_chain_of_shims_is_cut_and_a_missing_tool_is_not_found() {
    let shim = Shim::new();
    let mut looping = shim.broken_npx().call("start", None);
    looping.hops = MAX_HOPS;
    assert_eq!(run_shim(&looping), 127);
    assert_eq!(shim.recorded(), [event("intercept", "hop_limit", "")]);

    let nothing = Shim::new();
    assert_eq!(run_shim(&nothing.call("start", None)), 127);
    assert!(nothing.recorded().is_empty());
}

#[test]
fn only_a_broken_match_file_is_recorded_and_the_tool_is_still_tried() {
    let shim = Shim::new();
    let absent = shim
        .broken_npx()
        .call("start", Some(Err("match_file_absent")));
    assert_eq!(run_shim(&absent), 126);
    assert!(shim.recorded().is_empty());
    assert_eq!(
        run_shim(&shim.call("start", Some(Err("match_file_header")))),
        126
    );
    assert_eq!(
        shim.recorded(),
        [event("intercept", "match_file_error", "match_file_header")]
    );
}

#[test]
fn a_call_that_is_not_routed_is_recorded_as_declined() {
    let shim = Shim::new();
    let file = managed(ArgsMode::Pinned);
    let call = shim
        .broken_npx()
        .call("example-devtools-mcp --port 9", Some(Ok(file)));
    assert_eq!(run_shim(&call), 126);
    assert_eq!(shim.recorded(), [event("intercept", "declined", "")]);
}

#[test]
fn a_hand_off_that_cannot_start_falls_back_to_the_real_tool() {
    let shim = Shim::new();
    let call = shim
        .broken_npx()
        .call("example-devtools-mcp", Some(Ok(managed(ArgsMode::Caller))));
    assert_eq!(run_shim(&call), 126, "the fallback is the real tool");
    assert_eq!(
        shim.recorded(),
        [
            event("devtools", "handoff", ""),
            event("devtools", "handoff_failed", "exec_failed"),
        ]
    );

    let alone = Shim::new();
    let call = alone.call("example-devtools-mcp", Some(Ok(managed(ArgsMode::Caller))));
    assert_eq!(run_shim(&call), 127);
    assert_eq!(
        alone.recorded(),
        [
            event("devtools", "handoff_without_fallback", ""),
            event("devtools", "handoff_failed", "exec_failed"),
        ]
    );
}
