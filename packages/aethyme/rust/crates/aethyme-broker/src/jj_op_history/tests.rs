use super::*;

use std::cell::RefCell;
use std::process::Command;

const OLD: Duration = Duration::from_secs(3 * 3600);
const ROOT: &str = "00000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000";

/// A 64-byte id (128 hex) whose sort order follows `tag`.
fn id(tag: &str) -> String {
    let mut text = tag.to_string();
    text.extend(std::iter::repeat_n('1', 128 - tag.len()));
    text
}

fn field(out: &mut Vec<u8>, number: u64, value: &[u8]) {
    let mut key = (number << 3) | 2;
    loop {
        let byte = (key & 0x7f) as u8;
        key >>= 7;
        if key == 0 {
            out.push(byte);
            break;
        }
        out.push(byte | 0x80);
    }
    let mut len = value.len() as u64;
    loop {
        let byte = (len & 0x7f) as u8;
        len >>= 7;
        if len == 0 {
            out.push(byte);
            break;
        }
        out.push(byte | 0x80);
    }
    out.extend_from_slice(value);
}

fn operation_bytes(view: &str, parents: &[&str], metadata: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    field(&mut out, 1, &unhex(view).unwrap());
    for parent in parents {
        field(&mut out, 2, &unhex(parent).unwrap());
    }
    field(&mut out, 3, metadata);
    // A varint field the decoder must skip.
    out.extend_from_slice(&[0x28, 0x96, 0x01]);
    out
}

fn age(path: &Path, by: Duration) {
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(SystemTime::now() - by)
        .unwrap();
}

/// A synthetic JJ repository: `main/.jj/repo` with its op store, op heads,
/// workspace index and working copies.
struct Fixture {
    _dir: tempfile::TempDir,
    main: PathBuf,
    repo: PathBuf,
    workspaces: RefCell<Vec<(String, PathBuf)>>,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let main = dir.path().canonicalize().unwrap().join("main");
        let repo = main.join(".jj/repo");
        for sub in [
            "op_store/operations",
            "op_store/views",
            "op_heads/heads",
            "workspace_store",
        ] {
            std::fs::create_dir_all(repo.join(sub)).unwrap();
        }
        let fixture = Self {
            _dir: dir,
            main: main.clone(),
            repo,
            workspaces: RefCell::new(Vec::new()),
        };
        fixture
            .workspaces
            .borrow_mut()
            .push(("default".into(), main));
        fixture
    }

    fn view(&self, view: &str, old: bool) {
        let path = self.repo.join("op_store/views").join(view);
        std::fs::write(&path, vec![7u8; 1000]).unwrap();
        if old {
            age(&path, OLD);
        }
    }

    /// An operation with its own view `v<tag>`.
    fn op(&self, tag: &str, parents: &[&str], old: bool) -> String {
        let view = id(&format!("v{tag}").replace('v', "e"));
        self.view(&view, old);
        self.op_with_view(tag, &view, parents, tag.as_bytes(), old)
    }

    fn op_with_view(
        &self,
        tag: &str,
        view: &str,
        parents: &[&str],
        metadata: &[u8],
        old: bool,
    ) -> String {
        let op = id(tag);
        let path = self.repo.join("op_store/operations").join(&op);
        std::fs::write(&path, operation_bytes(view, parents, metadata)).unwrap();
        if old {
            age(&path, OLD);
        }
        op
    }

    fn view_of(&self, op: &str) -> String {
        read_operation(&self.repo, op).unwrap().view.unwrap()
    }

    fn heads(&self, heads: &[&str]) {
        let dir = self.repo.join("op_heads/heads");
        for entry in std::fs::read_dir(&dir).unwrap() {
            std::fs::remove_file(entry.unwrap().path()).unwrap();
        }
        for head in heads {
            std::fs::write(dir.join(head), b"").unwrap();
        }
    }

    fn write_index(&self) {
        let mut index = Vec::new();
        for (name, root) in self.workspaces.borrow().iter() {
            let relative = pathdiff(root, &self.repo);
            let mut entry = Vec::new();
            field(&mut entry, 1, name.as_bytes());
            field(&mut entry, 2, relative.as_bytes());
            field(&mut index, 1, &entry);
        }
        std::fs::write(self.repo.join("workspace_store/index"), index).unwrap();
    }

    /// Record `op` as workspace `name`'s operation (created when new).
    fn record(&self, name: &str, op: &str) {
        let root = {
            let mut workspaces = self.workspaces.borrow_mut();
            match workspaces.iter().find(|(known, _)| known == name) {
                Some((_, root)) => root.clone(),
                None => {
                    let root = self.main.parent().unwrap().join(name);
                    workspaces.push((name.into(), root.clone()));
                    root
                }
            }
        };
        let working_copy = root.join(".jj/working_copy");
        std::fs::create_dir_all(&working_copy).unwrap();
        let mut checkout = Vec::new();
        field(&mut checkout, 2, &unhex(op).unwrap());
        field(&mut checkout, 3, name.as_bytes());
        std::fs::write(working_copy.join("checkout"), checkout).unwrap();
        self.write_index();
    }

    fn recorded(&self, name: &str) -> String {
        let root = self
            .workspaces
            .borrow()
            .iter()
            .find(|(known, _)| known == name)
            .unwrap()
            .1
            .clone();
        checkout_operation(&std::fs::read(root.join(".jj/working_copy/checkout")).unwrap())
            .unwrap()
            .0
    }

    fn exists(&self, op: &str) -> bool {
        self.repo.join("op_store/operations").join(op).exists()
    }

    fn view_exists(&self, view: &str) -> bool {
        self.repo.join("op_store/views").join(view).exists()
    }

    fn files(&self) -> usize {
        ["operations", "views"]
            .iter()
            .map(|kind| {
                std::fs::read_dir(self.repo.join("op_store").join(kind))
                    .unwrap()
                    .count()
            })
            .sum()
    }

    fn pass(&self, keep: u64, mode: Mode) -> TrimSummary {
        self.pass_with(
            keep,
            mode,
            &mut |_, _| panic!("no abandon expected"),
            &mut |_| true,
        )
    }

    fn pass_with(
        &self,
        keep: u64,
        mode: Mode,
        abandon: &mut AbandonHook<'_>,
        before: &mut dyn FnMut(Option<Instant>) -> bool,
    ) -> TrimSummary {
        let mut settings = Settings::new(keep, mode);
        settings.recheck_every = 1;
        trim(
            &self.repo,
            &settings,
            SystemTime::now(),
            Instant::now() + Duration::from_secs(60),
            &mut Hooks {
                abandon,
                before_unlink: before,
                after_unlink: &mut |_| {},
            },
        )
    }
}

/// `target` relative to `base` (both absolute, `base` below their common
/// ancestor by plain components).
fn pathdiff(target: &Path, base: &Path) -> String {
    let target: Vec<_> = target.components().collect();
    let base: Vec<_> = base.components().collect();
    let common = target.iter().zip(&base).take_while(|(a, b)| a == b).count();
    let mut parts: Vec<String> = vec!["..".into(); base.len() - common];
    parts.extend(
        target[common..]
            .iter()
            .map(|part| part.as_os_str().to_string_lossy().into_owned()),
    );
    parts.join("/")
}

/// root <- a <- b <- c (head), every file old; the default workspace at c.
fn chain() -> (Fixture, [String; 3]) {
    let fixture = Fixture::new();
    let a = fixture.op("a1", &[ROOT], true);
    let b = fixture.op("a2", &[&a], true);
    let c = fixture.op("a3", &[&b], true);
    fixture.heads(&[&c]);
    fixture.record("default", &c);
    (fixture, [a, b, c])
}

#[test]
fn operations_decode_view_parents_and_metadata_and_refuse_truncation() {
    let bytes = operation_bytes(&id("e1"), &[&id("a1"), &id("a2")], b"meta");
    let operation = decode_operation(&bytes).unwrap();
    assert_eq!(operation.view, Some(id("e1")));
    assert_eq!(operation.parents, [id("a1"), id("a2")]);
    assert_eq!(operation.metadata, b"meta");
    assert!(decode_operation(&bytes[..bytes.len() - 70]).is_none());
}

#[test]
fn unreachable_old_files_go_and_reachable_and_young_files_stay() {
    let (fixture, [a, b, c]) = chain();
    let lost = fixture.op("b1", &[&a], true);
    let young = fixture.op("b2", &[&a], false);
    let (lost_view, young_view) = (fixture.view_of(&lost), fixture.view_of(&young));

    let summary = fixture.pass(2, Mode::Apply);

    assert_eq!(summary.rule.skipped, None, "{summary:?}");
    assert_eq!(summary.operation_files, 5);
    assert_eq!(summary.reachable_operations, 3);
    assert_eq!(
        (summary.operation_files_deleted, summary.view_files_deleted),
        (1, 1)
    );
    assert_eq!(
        summary.bytes_deleted,
        1000 + std::fs::metadata(fixture.repo.join("op_store/operations").join(&a))
            .unwrap()
            .len()
    );
    assert!(!fixture.exists(&lost) && !fixture.view_exists(&lost_view));
    assert!(fixture.exists(&young) && fixture.view_exists(&young_view));
    assert_eq!(summary.rule.kept_by_reason.get("too_young"), Some(&2));
    for op in [&a, &b, &c] {
        assert!(fixture.exists(op) && fixture.view_exists(&fixture.view_of(op)));
    }
}

#[test]
fn a_view_shared_with_a_reachable_operation_stays() {
    let (fixture, [a, _, c]) = chain();
    let shared = fixture.view_of(&c);
    let lost = fixture.op_with_view("b1", &shared, &[&a], b"lost", true);
    fixture.op("b2", &[&a], true);

    let summary = fixture.pass(2, Mode::Apply);

    assert!(!fixture.exists(&lost), "{summary:?}");
    assert!(fixture.view_exists(&shared));
}

#[test]
fn a_workspace_operation_and_its_surviving_ancestors_stay() {
    let (fixture, [a, _, _]) = chain();
    let x = fixture.op("b1", &[&a], true);
    let z = fixture.op("b2", &[&x], true);
    let gone = fixture.op("b3", &[&a], true);
    fixture.record("second", &z);

    let summary = fixture.pass(2, Mode::Apply);

    assert_eq!(summary.workspaces, 2, "{summary:?}");
    assert!(fixture.exists(&z) && fixture.exists(&x));
    assert!(fixture.view_exists(&fixture.view_of(&z)));
    assert!(!fixture.exists(&gone));
}

#[test]
fn a_missing_reachable_view_or_operation_aborts_before_any_deletion() {
    let (fixture, [a, b, _]) = chain();
    let lost = fixture.op("b1", &[&a], true);
    fixture.op("b2", &[&a], true);
    std::fs::remove_file(
        fixture
            .repo
            .join("op_store/views")
            .join(fixture.view_of(&b)),
    )
    .unwrap();
    let before = fixture.files();

    let summary = fixture.pass(2, Mode::Apply);

    assert_eq!(
        summary.rule.skipped.as_deref(),
        Some("reachable_view_missing")
    );
    assert_eq!(summary.rule.removed, 0);
    assert_eq!(fixture.files(), before);
    assert!(fixture.exists(&lost));

    // Still above the trigger once `b` is gone.
    fixture.op("b3", &[&a], true);
    std::fs::remove_file(fixture.repo.join("op_store/operations").join(&b)).unwrap();
    let summary = fixture.pass(2, Mode::Apply);
    assert_eq!(
        summary.rule.skipped.as_deref(),
        Some("reachable_operation_missing")
    );
    assert!(fixture.exists(&lost));
}

#[test]
fn an_unreadable_workspace_checkout_aborts_before_any_deletion() {
    let (fixture, [a, _, _]) = chain();
    let lost = fixture.op("b1", &[&a], true);
    fixture.op("b2", &[&a], true);
    std::fs::write(fixture.main.join(".jj/working_copy/checkout"), b"\x12\xff").unwrap();

    let summary = fixture.pass(2, Mode::Apply);

    assert_eq!(
        summary.rule.skipped.as_deref(),
        Some("workspace_checkout_unreadable")
    );
    assert!(fixture.exists(&lost));
}

#[test]
fn an_operation_written_mid_pass_keeps_what_it_reaches() {
    let (fixture, [a, _, c]) = chain();
    // Views sort first: `e0…` (of q) is examined before `eb…` (of x).
    let q_view = id("e0");
    fixture.view(&q_view, true);
    let q = fixture.op_with_view("b0", &q_view, &[&a], b"q", true);
    let x = fixture.op("b1", &[&a], true);
    let x_view = fixture.view_of(&x);
    let mut calls = 0;
    let summary = fixture.pass_with(
        2,
        Mode::Apply,
        &mut |_, _| panic!("no abandon"),
        &mut |_| {
            calls += 1;
            if calls == 1 {
                // A JJ process that loaded `x` commits an operation on it.
                let w = fixture.op("c1", &[&x], false);
                fixture.heads(&[&c, &w]);
            }
            true
        },
    );

    assert!(
        !fixture.view_exists(&q_view) && !fixture.exists(&q),
        "{summary:?}"
    );
    assert!(fixture.exists(&x) && fixture.view_exists(&x_view));
    assert!(summary.rule.kept_by_reason.contains_key("protected_now"));
}

#[test]
fn at_or_below_the_trigger_nothing_is_walked() {
    let (fixture, [a, b, _]) = chain();
    fixture.op("b1", &[&a], true);
    std::fs::remove_file(
        fixture
            .repo
            .join("op_store/views")
            .join(fixture.view_of(&b)),
    )
    .unwrap();

    let summary = fixture.pass(2, Mode::Apply);

    assert_eq!(summary.rule.skipped, None);
    assert_eq!(
        (summary.operation_files, summary.reachable_operations),
        (4, 0)
    );
}

#[test]
fn a_dry_run_changes_nothing_and_reports_what_would_go() {
    let (fixture, [a, _, _]) = chain();
    fixture.op("b1", &[&a], true);
    fixture.op("b2", &[&a], true);
    let before = fixture.files();

    let summary = fixture.pass(1, Mode::DryRun);

    assert!(summary.dry_run);
    assert_eq!(summary.operations_abandoned, 2, "{summary:?}");
    assert_eq!(summary.rule.removed, 4);
    assert_eq!(fixture.files(), before);
}

/// The abandon step rewrites the kept operations; every workspace moves to
/// its rewritten twin before anything is deleted, and the next pass deletes
/// the old chain.
#[test]
fn abandoning_remaps_every_workspace_before_any_deletion() {
    let (fixture, [a, b, c]) = chain();
    let d = fixture.op("a4", &[&c], true);
    fixture.heads(&[&d]);
    fixture.record("default", &d);
    fixture.record("second", &c);
    let mut pinned_seen = BTreeSet::new();
    let (c_view, d_view) = (fixture.view_of(&c), fixture.view_of(&d));
    let mut twins = Vec::new();
    let summary = fixture.pass_with(
        1,
        Mode::Apply,
        &mut |keep, pinned| {
            assert_eq!(keep, 1);
            pinned_seen = pinned.clone();
            // `jj op abandon ..b`: c and d rewritten onto the root.
            let c2 = fixture.op_with_view("d3", &c_view, &[ROOT], b"a3", false);
            let d2 = fixture.op_with_view("d4", &d_view, &[&c2], b"a4", false);
            fixture.heads(&[&d2]);
            twins = vec![c2, d2];
            Ok(Abandon::Abandoned)
        },
        &mut |_| panic!("the abandoning pass deletes nothing"),
    );

    assert_eq!(pinned_seen, BTreeSet::from([c.clone(), d.clone()]));
    assert_eq!(summary.operations_abandoned, 2, "{summary:?}");
    assert_eq!(
        (summary.workspaces_remapped, summary.workspaces_unmapped),
        (2, 0)
    );
    assert_eq!(fixture.recorded("default"), twins[1]);
    assert_eq!(fixture.recorded("second"), twins[0]);
    assert!([&a, &b, &c, &d].iter().all(|op| fixture.exists(op)));

    // Next pass: the old chain is unprotected and old.
    let summary = fixture.pass(1, Mode::Apply);
    assert_eq!(summary.operation_files_deleted, 4, "{summary:?}");
    assert!(fixture.exists(&twins[0]) && fixture.exists(&twins[1]));
    assert!(fixture.view_exists(&c_view) && fixture.view_exists(&d_view));
}

#[test]
fn a_pinned_history_abandons_and_deletes_nothing() {
    let (fixture, [a, _, c]) = chain();
    let d = fixture.op("a4", &[&c], true);
    fixture.heads(&[&d]);
    fixture.record("second", &a);
    let before = fixture.files();

    let summary = fixture.pass_with(
        1,
        Mode::Apply,
        &mut |_, pinned| {
            assert!(pinned.contains(&a));
            Ok(Abandon::Pinned)
        },
        &mut |_| true,
    );

    assert_eq!(
        summary.rule.skipped.as_deref(),
        Some("workspace_pins_history")
    );
    assert_eq!(fixture.files(), before);
}

#[cfg(unix)]
#[test]
fn a_busy_working_copy_is_left_unmapped() {
    let (fixture, [_, _, c]) = chain();
    let lock = fixture.main.join(".jj/working_copy/working_copy.lock");
    let held = std::fs::File::create(&lock).unwrap();
    held.lock().unwrap();
    let twin = fixture.op_with_view("d3", &fixture.view_of(&c), &[ROOT], b"a3", false);
    fixture.heads(&[&twin]);
    let after = Protected::from_heads(&fixture.repo).unwrap();
    let workspace = list_workspaces(&fixture.repo).unwrap().remove(0);

    let remapped = remap_workspace(
        &fixture.repo,
        &workspace,
        &after,
        &twins(&fixture.repo, &after),
    );

    assert_eq!(remapped, Remap::Unmapped);
    assert_eq!(fixture.recorded("default"), c);
}

/// A remap setup: the default workspace at `c`, whose rewritten twin is the
/// only head.
#[cfg(unix)]
fn remap_setup() -> (Fixture, String, Protected, Workspace) {
    let (fixture, [_, _, c]) = chain();
    let twin = fixture.op_with_view("d3", &fixture.view_of(&c), &[ROOT], b"a3", false);
    fixture.heads(&[&twin]);
    let after = Protected::from_heads(&fixture.repo).unwrap();
    let workspace = list_workspaces(&fixture.repo).unwrap().remove(0);
    (fixture, c, after, workspace)
}

#[cfg(unix)]
#[test]
fn a_linked_checkout_or_working_copy_is_refused_and_left_unchanged() {
    // A linked `checkout`: the target keeps its bytes.
    let (fixture, c, after, workspace) = remap_setup();
    let working_copy = fixture.main.join(".jj/working_copy");
    let target = fixture.main.parent().unwrap().join("elsewhere-checkout");
    std::fs::rename(working_copy.join("checkout"), &target).unwrap();
    std::os::unix::fs::symlink(&target, working_copy.join("checkout")).unwrap();
    let before = std::fs::read(&target).unwrap();
    let first_twins = twins(&fixture.repo, &after);
    assert_eq!(
        remap_workspace(&fixture.repo, &workspace, &after, &first_twins),
        Remap::Unmapped
    );
    assert_eq!(std::fs::read(&target).unwrap(), before);
    assert!(
        std::fs::symlink_metadata(working_copy.join("checkout"))
            .unwrap()
            .file_type()
            .is_symlink()
    );

    // A linked `working_copy` directory: refused before any lock is taken.
    let (fixture, _, after, workspace) = remap_setup();
    let working_copy = fixture.main.join(".jj/working_copy");
    let moved = fixture.main.parent().unwrap().join("elsewhere-wc");
    std::fs::rename(&working_copy, &moved).unwrap();
    std::os::unix::fs::symlink(&moved, &working_copy).unwrap();
    let before = std::fs::read(moved.join("checkout")).unwrap();
    let twins_map = twins(&fixture.repo, &after);
    assert_eq!(
        remap_workspace(&fixture.repo, &workspace, &after, &twins_map),
        Remap::Unmapped
    );
    assert_eq!(std::fs::read(moved.join("checkout")).unwrap(), before);
    assert!(!moved.join("working_copy.lock").exists());
    let _ = c;
}

#[cfg(unix)]
#[test]
fn a_planted_link_at_a_temporary_or_lock_name_is_never_followed() {
    // A link at the old fixed temporary name: the remap still succeeds
    // through its own fresh file and the link's target is untouched.
    let (fixture, _, after, workspace) = remap_setup();
    let working_copy = fixture.main.join(".jj/working_copy");
    let victim = fixture.main.parent().unwrap().join("victim");
    std::fs::write(&victim, b"keep me").unwrap();
    std::os::unix::fs::symlink(&victim, working_copy.join("checkout.aethyme-remap.tmp")).unwrap();
    let twins_map = twins(&fixture.repo, &after);
    assert_eq!(
        remap_workspace(&fixture.repo, &workspace, &after, &twins_map),
        Remap::Moved
    );
    assert_eq!(fixture.recorded("default"), id("d3"));
    assert_eq!(std::fs::read(&victim).unwrap(), b"keep me");

    // A link at the lock name: not opened through, so nothing is remapped.
    let (fixture, c, after, workspace) = remap_setup();
    let working_copy = fixture.main.join(".jj/working_copy");
    let victim = fixture.main.parent().unwrap().join("victim");
    std::fs::write(&victim, b"keep me").unwrap();
    std::os::unix::fs::symlink(&victim, working_copy.join("working_copy.lock")).unwrap();
    let twins_map = twins(&fixture.repo, &after);
    assert_eq!(
        remap_workspace(&fixture.repo, &workspace, &after, &twins_map),
        Remap::Unmapped
    );
    assert_eq!(fixture.recorded("default"), c);
    assert_eq!(std::fs::read(&victim).unwrap(), b"keep me");
    assert!(
        std::fs::symlink_metadata(working_copy.join("working_copy.lock"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
}

#[test]
fn the_keep_setting_defaults_to_a_thousand_and_refuses_odd_values() {
    assert_eq!(parse_keep(None), Ok(1_000));
    assert_eq!(parse_keep(Some(&toml::Value::Integer(0))), Ok(0));
    assert_eq!(parse_keep(Some(&toml::Value::Integer(250))), Ok(250));
    for bad in [
        toml::Value::Integer(5),
        toml::Value::Integer(-1),
        toml::Value::String("1000".into()),
    ] {
        assert!(parse_keep(Some(&bad)).is_err(), "{bad:?}");
    }
}

#[test]
fn the_lane_is_gated_and_off_when_keep_is_zero() {
    let storage = crate::test_storage::TestStorage::new();
    let owner = tempfile::tempdir().unwrap();
    let root = owner.path().join("repository");
    std::fs::create_dir_all(&root).unwrap();
    let git = |args: &[&str]| {
        assert!(
            Command::new("git")
                .args(args)
                .current_dir(&root)
                .status()
                .unwrap()
                .success()
        );
    };
    git(&["init", "-q", "-b", "main"]);
    std::fs::write(root.join(".gitignore"), "/.aethyme/\n/.jj/\n").unwrap();
    git(&["add", ".gitignore"]);
    git(&["commit", "-qm", "fixture"]);
    let broker = storage.open(&root).unwrap();

    // No `.jj/repo`: scheduled idle, no pass.
    assert!(broker.run_jj_op_history_lane().is_none());
    std::fs::create_dir_all(root.join(".aethyme")).unwrap();
    std::fs::write(
        root.join(".aethyme/config.toml"),
        "[cleanup]\njj_operation_history_keep = 0\n",
    )
    .unwrap();
    assert_eq!(keep_setting(&root), 0);
    assert!(broker.run_jj_op_history_lane().is_none());
}

// --- Real JJ -------------------------------------------------------------

/// `jj`, or `None` to skip. `AETHYME_REQUIRE_JJ=1` turns the skip into a
/// failure, so a host that should run these cannot pass them silently.
fn jj_or_skip() -> Option<()> {
    let found = Command::new("jj")
        .arg("--version")
        .output()
        .is_ok_and(|output| output.status.success());
    if found {
        return Some(());
    }
    assert!(
        std::env::var_os("AETHYME_REQUIRE_JJ").is_none(),
        "AETHYME_REQUIRE_JJ is set but jj is not installed"
    );
    eprintln!("skipped: jj is not installed on this host (set AETHYME_REQUIRE_JJ=1 to require it)");
    None
}

fn jj(dir: &Path, config: &Path, args: &[&str]) -> String {
    let output = Command::new("jj")
        .args(args)
        .current_dir(dir)
        .env("JJ_CONFIG", config)
        .env("JJ_USER", "Fixture")
        .env("JJ_EMAIL", "fixture@example.invalid")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "jj {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn age_store(repo: &Path) {
    for kind in ["operations", "views"] {
        for entry in std::fs::read_dir(repo.join("op_store").join(kind)).unwrap() {
            age(&entry.unwrap().path(), OLD);
        }
    }
}

/// A real colocated repository with a second workspace: the trim abandons,
/// remaps both workspaces, prunes on the next pass, and JJ still works in
/// both afterwards.
#[test]
fn a_real_jj_repository_and_its_second_workspace_survive_a_trim() {
    if jj_or_skip().is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let main = base.join("main");
    let second = base.join("second");
    let config = base.join("jj-config.toml");
    std::fs::write(&config, "").unwrap();
    std::fs::create_dir_all(&main).unwrap();
    jj(&main, &config, &["git", "init", "--colocate"]);
    jj(
        &main,
        &config,
        &[
            "workspace",
            "add",
            "--name",
            "second",
            second.to_str().unwrap(),
        ],
    );
    for round in 0..30 {
        jj(&main, &config, &["new", "-m", &format!("main {round}")]);
    }
    // The second workspace records a recent operation.
    std::fs::write(second.join("file.txt"), "second\n").unwrap();
    jj(&second, &config, &["st"]);
    jj(&main, &config, &["new", "-m", "last"]);
    let repo = main.join(".jj/repo");
    age_store(&repo);

    let first = run_pass(
        &main,
        &Settings::new(5, Mode::Apply),
        Instant::now() + Duration::from_secs(60),
    );
    assert_eq!(first.rule.skipped, None, "{first:?}");
    assert!(first.operations_abandoned >= 5, "{first:?}");
    assert_eq!(
        (
            first.workspaces,
            first.workspaces_remapped,
            first.workspaces_unmapped
        ),
        (2, 2, 0),
        "{first:?}"
    );
    assert_eq!(first.rule.removed, 0, "the abandoning pass deletes nothing");

    age_store(&repo);
    let second_pass = run_pass(
        &main,
        &Settings::new(5, Mode::Apply),
        Instant::now() + Duration::from_secs(60),
    );
    assert_eq!(second_pass.rule.skipped, None, "{second_pass:?}");
    assert!(second_pass.operation_files_deleted >= 5, "{second_pass:?}");
    assert!(second_pass.view_files_deleted > 0, "{second_pass:?}");

    // JJ loads every workspace's operation and its history.
    let status = jj(&second, &config, &["st"]);
    assert!(status.contains("file.txt"), "{status}");
    jj(&main, &config, &["st"]);
    let listed = jj(
        &main,
        &config,
        &["op", "log", "--no-graph", "-T", "id ++ \"\\n\""],
    );
    let remaining = count_operation_files(&repo).unwrap();
    assert!(listed.lines().count() as u64 >= remaining, "{listed}");
    assert!(Protected::from_heads(&repo).is_ok());
}

/// Measurement only: a dry run against an existing repository, changing
/// nothing (no lock, no abandon, no unlink). `AETHYME_JJ_OP_TRIM_DRY_RUN_REPO`
/// names its root; `AETHYME_JJ_OP_TRIM_KEEP` overrides the keep count.
#[test]
#[ignore = "measurement against a real repository; set AETHYME_JJ_OP_TRIM_DRY_RUN_REPO"]
fn dry_run_measurement() {
    let Some(root) = std::env::var_os("AETHYME_JJ_OP_TRIM_DRY_RUN_REPO") else {
        eprintln!("skipped: AETHYME_JJ_OP_TRIM_DRY_RUN_REPO is not set");
        return;
    };
    let keep = std::env::var("AETHYME_JJ_OP_TRIM_KEEP")
        .ok()
        .and_then(|text| text.parse().ok())
        .unwrap_or(DEFAULT_KEEP);
    let started = Instant::now();
    let summary = trim(
        &PathBuf::from(root).join(".jj/repo"),
        &Settings::new(keep, Mode::DryRun),
        SystemTime::now(),
        Instant::now() + Duration::from_secs(600),
        &mut Hooks {
            abandon: &mut |_, _| panic!("a dry run never abandons"),
            before_unlink: &mut |_| panic!("a dry run never unlinks"),
            after_unlink: &mut |_| {},
        },
    );
    eprintln!(
        "dry run (keep {keep}) in {:?}: {}",
        started.elapsed(),
        serde_json::to_string_pretty(&summary).unwrap()
    );
}
