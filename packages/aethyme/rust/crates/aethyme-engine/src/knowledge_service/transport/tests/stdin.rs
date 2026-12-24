//! The command line: arguments, stdin framing, exit codes and printed replies.
use super::super::*;
use crate::knowledge_service::test_support::*;

const TEST: &str = concat!(module_path!(), "::the_command_line_child");

struct Recorder {
    begun: usize,
    finished: Vec<(u8, usize, Option<Value>)>,
}

impl Observer for Recorder {
    fn begin(&mut self) {
        self.begun += 1;
    }
    fn finish(&mut self, exit: u8, bytes: usize, sample: Option<Value>) {
        self.finished.push((exit, bytes, sample));
    }
}

/// Runs one command in the child and reports its exit code and what the
/// observer saw on stdout, after whatever the command printed.
#[test]
fn the_command_line_child() {
    if !is_child() {
        return;
    }
    let Ok(args) = std::env::var("CLI_ARGS") else {
        return;
    };
    let args: Vec<String> = serde_json::from_str(&args).unwrap();
    let root = std::env::current_dir().unwrap();
    let mut recorder = Recorder {
        begun: 0,
        finished: Vec::new(),
    };
    // libtest has written the test name without ending its line.
    println!();
    let code = if std::env::var_os("CLI_OBSERVED").is_some() {
        meter::observed(&args, &root, &mut recorder)
    } else {
        super::super::run(&args)
    };
    let seen: Vec<Value> = recorder
        .finished
        .iter()
        .map(|(exit, bytes, sample)| json!({"exit":exit,"bytes":bytes,"sample":sample}))
        .collect();
    println!(
        "\nCLI {}",
        json!({"code":code,"begun":recorder.begun,"finished":seen})
    );
}

struct Ran {
    code: u64,
    out: String,
    report: Value,
}

impl Ran {
    /// The JSON lines the command wrote.
    fn replies(&self) -> Vec<Value> {
        self.out
            .lines()
            .filter(|l| l.starts_with('{'))
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }
}

fn cli(dir: &Path, args: &[&str], extra: &[(&str, &str)], stdin: &str) -> Ran {
    let args = json!(args).to_string();
    let mut env = extra.to_vec();
    env.push(("CLI_ARGS", &args));
    let output = spawn_in(dir, TEST, &env, stdin.as_bytes());
    let out = String::from_utf8(output.stdout).unwrap();
    let line = out.lines().find_map(|l| l.strip_prefix("CLI ")).unwrap();
    let report: Value = serde_json::from_str(line).unwrap();
    Ran {
        code: report["code"].as_u64().unwrap(),
        out,
        report,
    }
}

fn line(operation: &str, extra: Value) -> String {
    let mut request = json!({"schema_version":1,"operation":operation});
    for (key, value) in extra.as_object().unwrap() {
        request[key] = value.clone();
    }
    format!("{request}\n")
}

#[test]
fn usage_and_argument_errors_need_no_switch() {
    let (_dir, root) = repo(&[]);
    let help = cli(&root, &["--help"], &[], "");
    assert_eq!(help.code, 0);
    assert!(help.out.contains("Usage: aethyme knowledge <operation>"));
    let publish = cli(&root, &["publish", "-h"], &[], "");
    assert_eq!(publish.code, 0);
    assert!(
        publish
            .out
            .contains("Usage: aethyme knowledge publish --allow-write")
    );
    for args in [
        &[][..],
        &["nonsense"][..],
        &["brief"][..],
        &["request", "--force"][..],
        &["mcp", "--allow-write", "more"][..],
        &["editorial", "more"][..],
    ] {
        let ran = cli(&root, args, ALL, "");
        assert_eq!((ran.code, ran.replies().len()), (2, 0), "{args:?}");
    }
    for mode in ["request", "mcp", "html"] {
        let off = cli(&root, &[mode], &[], "");
        assert_eq!(off.code, 1, "{mode}");
        assert_eq!(off.replies()[0]["status"], "unavailable");
    }
}

#[test]
fn request_mode_answers_one_bounded_line() {
    if !isolated(
        concat!(module_path!(), "::request_mode_answers_one_bounded_line"),
        ALL,
    ) {
        return;
    }
    let (_dir, root, _ids) = catalogue();
    let ok = cli(&root, &["request"], ALL, &line("capabilities", json!({})));
    assert_eq!(ok.code, 0);
    let reply = &ok.replies()[0];
    assert_eq!(reply["status"], "ok");
    assert_eq!(reply["result"]["write_authorized"], false);
    let writer = cli(
        &root,
        &["request", "--allow-write"],
        ALL,
        &line("capabilities", json!({})),
    );
    assert_eq!(writer.replies()[0]["result"]["write_authorized"], true);
    let refused = cli(&root, &["request"], ALL, &line("nonsense", json!({})));
    assert_eq!(
        (refused.code, &refused.replies()[0]["status"]),
        (1, &json!("invalid"))
    );
    for input in [String::new(), format!("{}\n", "x".repeat(70000))] {
        let ran = cli(&root, &["request"], ALL, &input);
        assert_eq!((ran.code, ran.replies().len()), (2, 0));
    }
}

#[test]
fn mcp_mode_serves_frames_until_the_stream_ends() {
    if !isolated(
        concat!(
            module_path!(),
            "::mcp_mode_serves_frames_until_the_stream_ends"
        ),
        ALL,
    ) {
        return;
    }
    let (_dir, root, _ids) = catalogue();
    let frames = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize"}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"ping"}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/list"}),
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"other"}}),
        json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"knowledge",
            "arguments":{"schema_version":1,"operation":"nonsense"}}}),
    ];
    let input: String = frames.iter().map(|f| format!("{f}\n")).collect();
    let served = cli(&root, &["mcp"], ALL, &input);
    assert_eq!(served.code, 0);
    let replies = served.replies();
    let ids: Vec<_> = replies.iter().map(|r| r["id"].as_u64().unwrap()).collect();
    assert_eq!(ids, [1, 2, 3, 4, 5]);
    assert_eq!(
        replies[0]["result"]["serverInfo"]["name"],
        "aethyme-knowledge"
    );
    assert_eq!(replies[1]["result"], json!({}));
    assert_eq!(replies[2]["result"]["tools"][0]["inputSchema"], schema());
    assert_eq!(replies[3]["error"]["code"], -32601);
    assert_eq!(replies[4]["result"]["isError"], true);
    assert_eq!(cli(&root, &["mcp"], ALL, "not json\n").code, 2);

    let mut env = ALL.to_vec();
    env.push(("CLI_OBSERVED", "1"));
    let watched = cli(&root, &["mcp"], &env, &input);
    // One begin for the command and one per frame.
    assert_eq!(watched.report["begun"], 1 + frames.len());
    let exits: Vec<_> = watched.report["finished"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["exit"].as_u64().unwrap())
        .collect();
    assert_eq!(exits, [0, 0, 0, 1, 1]);
    let broken = cli(&root, &["mcp"], &env, "not json\n");
    assert_eq!(broken.report["finished"][0]["exit"], 2);
}

#[test]
fn html_mode_renders_an_artifact_and_nothing_else() {
    if !isolated(
        concat!(
            module_path!(),
            "::html_mode_renders_an_artifact_and_nothing_else"
        ),
        ALL,
    ) {
        return;
    }
    let (_dir, root, ids) = catalogue();
    let revision = store::load(&root).unwrap().revision;
    let ask = json!({"revision":revision,"request":ids[0]});
    let shown = cli(&root, &["html"], ALL, &line("artifact", ask.clone()));
    assert_eq!(shown.code, 0);
    assert!(shown.out.contains("<title>Knowledge evidence</title>"));
    assert!(shown.out.contains(&ids[0]));
    let other = cli(&root, &["html"], ALL, &line("read", ask));
    assert_eq!(other.replies()[0]["status"], "invalid");
}

#[test]
fn named_commands_print_text_for_a_reader_and_report_to_the_observer() {
    if !isolated(
        concat!(
            module_path!(),
            "::named_commands_print_text_for_a_reader_and_report_to_the_observer"
        ),
        ALL,
    ) {
        return;
    }
    let (_dir, root, ids) = catalogue();
    let mut env = ALL.to_vec();
    env.push(("CLI_OBSERVED", "1"));
    let brief = cli(&root, &["brief", "build", "queue"], &env, "");
    assert_eq!(brief.code, 0);
    let reply = &brief.replies()[0];
    assert_eq!(reply["result"]["untrusted_evidence"][0]["id"], ids[0]);
    let sample = &brief.report["finished"][0]["sample"];
    assert_eq!(sample["operation"], "brief");
    assert!(brief.report["finished"][0]["bytes"].as_u64().unwrap() > 0);

    let coverage = cli(&root, &["coverage"], &env, "");
    assert!(coverage.out.contains("Knowledge coverage:"));
    assert_eq!(coverage.replies().len(), 0);
    assert_eq!(
        coverage.report["finished"][0]["sample"]["operation"],
        "coverage"
    );
    let json = cli(&root, &["coverage", "--json"], ALL, "");
    assert_eq!(json.replies()[0]["status"], "ok");

    let publish = cli(&root, &["publish"], &env, "");
    assert_eq!(
        (publish.code, &publish.replies()[0]["status"]),
        (1, &json!("denied"))
    );
    let enroll = cli(&root, &["enroll", "product"], &env, "");
    assert_eq!(enroll.replies()[0]["status"], "denied");
    assert_eq!(
        enroll.report["finished"][0]["sample"]["operation"],
        "enroll"
    );

    let answer = cli(&root, &["approve", "7"], ALL, "");
    assert_eq!(answer.code, 1);
    assert!(answer.out.contains("No answer was recorded: 7"));
    let usage = cli(&root, &["reject"], ALL, "");
    assert!(
        usage
            .out
            .contains("Usage: aethyme knowledge approve|reject <number> ...")
    );
    let asked = cli(&root, &["ask", &ids[0]], ALL, "");
    assert_eq!(asked.replies()[0]["result"]["questions"][0]["number"], 1);

    let edit = line(
        "editorial",
        json!({"revision":"x","request":"y","edit":{"action":"inspect"}}),
    );
    let checkout = root.to_str().unwrap();
    let mut editor = ALL.to_vec();
    editor.push(("AETHYME_KNOWLEDGE_EDITOR_ROOT", checkout));
    let stale = cli(&root, &["editorial"], &editor, &edit);
    assert_eq!(stale.replies()[0]["status"], "stale");
    // Every guard ahead of an edit refuses, and nothing is proposed.
    let revision = store::load(&root).unwrap().revision;
    let refusal = |fields: Value| {
        let mut request = json!({"revision":revision,"request":ids[0],"edit":{"action":"inspect"}});
        for (key, value) in fields.as_object().unwrap() {
            request[key] = value.clone();
        }
        let ran = cli(
            &root,
            &["request", "--allow-write"],
            &editor,
            &line("editorial", request),
        );
        ran.replies()[0]["status"].clone()
    };
    assert_eq!(refusal(json!({})), "ok");
    assert_eq!(refusal(json!({"target":"peer"})), "invalid");
    assert_eq!(refusal(json!({"cursor":1})), "invalid");
    assert_eq!(refusal(json!({"mutation":"{}"})), "invalid");
    assert_eq!(refusal(json!({"request":"x".repeat(257)})), "invalid");
    assert_eq!(refusal(json!({"edit":null})), "invalid");
    assert_eq!(
        refusal(json!({"request":"document_absent_AAAAAAAAAA"})),
        "denied"
    );
    assert_eq!(store::load(&root).unwrap().revision, revision);
    let manifest = root.join(".aethyme/knowledge/manifest.json");
    let kept = std::fs::read(&manifest).unwrap();
    std::fs::write(&manifest, "torn").unwrap();
    assert_eq!(refusal(json!({})), "unavailable");
    std::fs::write(&manifest, kept).unwrap();

    for input in ["{".to_owned(), line("capabilities", json!({}))] {
        let ran = cli(&root, &["editorial"], &editor, &input);
        assert_eq!(ran.replies()[0]["status"], "invalid");
    }
}
