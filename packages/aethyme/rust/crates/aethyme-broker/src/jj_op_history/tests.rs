use super::*;

use std::cell::RefCell;
use std::process::Command;

const OLD: Duration = Duration::from_secs(3 * 3600);

/// A hook run with a candidate's path.
type PathHook = Box<dyn FnMut(&Path)>;

thread_local! {
    /// Runs between a file's last identity check and its move.
    static BEFORE_MOVE: RefCell<Option<PathHook>> = const { RefCell::new(None) };
}

/// A guard that never refuses for time or processes.
const OPEN_GUARD: Guard = Guard {
    quiet: Duration::ZERO,
    jj_running: no_jj,
};

fn no_jj() -> Result<bool, String> {
    Ok(false)
}

thread_local! {
    /// Runs right before the heads are read again after the remap.
    static LATE_HEADS: RefCell<Option<Box<dyn FnMut()>>> = const { RefCell::new(None) };
    /// The repository root the order test's process check works on.
    static ORDER_ROOT: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    /// Whether the broker lock was held when the process check ran.
    static LOCK_HELD_AT_PS: RefCell<Option<bool>> = const { RefCell::new(None) };
}

pub(super) fn before_late_heads_check() {
    LATE_HEADS.with(|hook| {
        if let Some(hook) = hook.borrow_mut().as_mut() {
            hook();
        }
    });
}

pub(super) fn before_move(path: &Path) {
    BEFORE_MOVE.with(|hook| {
        if let Some(hook) = hook.borrow_mut().as_mut() {
            hook(path);
        }
    });
}
const ROOT: &str = "00000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000";

/// A 64-byte id (128 hex) whose sort order follows `tag`.
fn id(tag: &str) -> String {
    let mut text = tag.to_string();
    text.extend(std::iter::repeat_n('1', 128 - tag.len()));
    text
}

fn field(out: &mut Vec<u8>, number: u64, value: &[u8]) {
    for mut value in [(number << 3) | 2, value.len() as u64] {
        loop {
            let byte = (value & 0x7f) as u8;
            value >>= 7;
            if value == 0 {
                out.push(byte);
                break;
            }
            out.push(byte | 0x80);
        }
    }
    out.extend_from_slice(value);
}

/// Operation metadata: times, description `tag`, host and user, plus
/// `tags` (field 6) when given.
fn meta(tag: &str, tags: Option<&str>) -> Vec<u8> {
    let mut out = Vec::new();
    field(&mut out, 1, &[0x08, 0x01]);
    field(&mut out, 2, &[0x08, 0x02]);
    field(&mut out, 3, tag.as_bytes());
    field(&mut out, 4, b"host");
    field(&mut out, 5, b"user");
    if let Some(tags) = tags {
        field(&mut out, 6, tags.as_bytes());
    }
    out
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
/// workspace index and working copies. Views list `view_names`.
struct Fixture {
    _dir: tempfile::TempDir,
    main: PathBuf,
    repo: PathBuf,
    marker: PathBuf,
    workspaces: RefCell<Vec<(String, PathBuf)>>,
    view_names: RefCell<Vec<String>>,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let main = base.join("main");
        let repo = main.join(".jj/repo");
        for sub in [
            "op_store/operations",
            "op_store/views",
            "op_heads/heads",
            "workspace_store",
        ] {
            std::fs::create_dir_all(repo.join(sub)).unwrap();
        }
        Self {
            _dir: dir,
            marker: base.join("abandon-marker"),
            workspaces: RefCell::new(vec![("default".into(), main.clone())]),
            view_names: RefCell::new(vec!["default".into()]),
            main,
            repo,
        }
    }

    fn view(&self, view: &str, old: bool) {
        let mut bytes = Vec::new();
        for name in self.view_names.borrow().iter() {
            let mut entry = Vec::new();
            field(&mut entry, 1, name.as_bytes());
            field(&mut entry, 2, &[9u8; 20]);
            field(&mut bytes, 8, &entry);
        }
        field(&mut bytes, 20, &[7u8; 900]);
        let path = self.repo.join("op_store/views").join(view);
        std::fs::write(&path, bytes).unwrap();
        if old {
            age(&path, OLD);
        }
    }

    /// An operation with its own view `e<tag>`.
    fn op(&self, tag: &str, parents: &[&str], old: bool) -> String {
        let view = id(&format!("e{tag}"));
        self.view(&view, old);
        self.op_with_view(tag, &view, parents, &meta(tag, None), old)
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

    fn size(&self, kind: &str, id: &str) -> u64 {
        std::fs::metadata(self.repo.join("op_store").join(kind).join(id))
            .unwrap()
            .len()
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
            let mut entry = Vec::new();
            field(&mut entry, 1, name.as_bytes());
            field(&mut entry, 2, pathdiff(root, &self.repo).as_bytes());
            field(&mut index, 1, &entry);
        }
        std::fs::write(self.repo.join("workspace_store/index"), index).unwrap();
    }

    fn root_of(&self, name: &str) -> PathBuf {
        self.workspaces
            .borrow()
            .iter()
            .find(|(known, _)| known == name)
            .unwrap()
            .1
            .clone()
    }

    /// Record `op` as workspace `name`'s operation (created when new).
    fn record(&self, name: &str, op: &str) {
        if !self
            .workspaces
            .borrow()
            .iter()
            .any(|(known, _)| known == name)
        {
            let root = self.main.parent().unwrap().join(name);
            self.workspaces.borrow_mut().push((name.into(), root));
        }
        let working_copy = self.root_of(name).join(".jj/working_copy");
        std::fs::create_dir_all(&working_copy).unwrap();
        let mut checkout = Vec::new();
        field(&mut checkout, 2, &unhex(op).unwrap());
        field(&mut checkout, 3, name.as_bytes());
        std::fs::write(working_copy.join("checkout"), checkout).unwrap();
        self.write_index();
    }

    fn recorded(&self, name: &str) -> String {
        let checkout = self.root_of(name).join(".jj/working_copy/checkout");
        checkout_operation(&std::fs::read(checkout).unwrap())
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
            1,
            &mut |_, _, _| panic!("no abandon expected"),
            &mut |_| true,
        )
    }

    fn pass_with(
        &self,
        keep: u64,
        mode: Mode,
        recheck_every: usize,
        abandon: &mut AbandonHook<'_>,
        before: &mut dyn FnMut(Option<Instant>) -> bool,
    ) -> TrimSummary {
        let mut settings = Settings::new(keep, mode);
        settings.recheck_every = recheck_every;
        settings.remap_attempts = 2;
        settings.remap_gap = Duration::from_millis(10);
        trim(
            &Paths {
                repo: &self.repo,
                marker: &self.marker,
            },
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

    /// Pretend the last abandon started `ago`.
    fn abandoned_ago(&self, ago: Duration) {
        write_marker(&self.marker, SystemTime::now() - ago).unwrap();
    }
}

/// `target` relative to `base`.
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

/// `chain` plus d (head, default workspace) and a second workspace at c.
fn chain_of_four() -> (Fixture, [String; 4]) {
    let (fixture, [a, b, c]) = chain();
    let d = fixture.op("a4", &[&c], true);
    fixture.heads(&[&d]);
    fixture.record("default", &d);
    fixture.record("second", &c);
    (fixture, [a, b, c, d])
}

/// What `jj op abandon ..b` does to `chain_of_four`: c and d rewritten
/// onto the root, with the same views and metadata.
fn rewrite_c_and_d(fixture: &Fixture, c: &str, d: &str) -> (String, String) {
    let c2 = fixture.op_with_view("d3", &fixture.view_of(c), &[ROOT], &meta("a3", None), false);
    let d2 = fixture.op_with_view("d4", &fixture.view_of(d), &[&c2], &meta("a4", None), false);
    fixture.heads(&[&d2]);
    (c2, d2)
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
    let bytes = fixture.size("operations", &lost) + fixture.size("views", &lost_view);

    let summary = fixture.pass(2, Mode::Apply);

    assert_eq!(summary.rule.skipped, None, "{summary:?}");
    assert_eq!(summary.operation_files, 5);
    assert_eq!(summary.reachable_operations, 3);
    assert_eq!(
        (summary.operation_files_deleted, summary.view_files_deleted),
        (1, 1)
    );
    assert_eq!(summary.bytes_deleted, bytes);
    assert!(!fixture.exists(&lost) && !fixture.view_exists(&lost_view));
    assert!(fixture.exists(&young) && fixture.view_exists(&young_view));
    assert_eq!(summary.rule.kept_by_reason.get("too_young"), Some(&2));
    for op in [&a, &b, &c] {
        assert!(fixture.exists(op) && fixture.view_exists(&fixture.view_of(op)));
    }
    // Nothing is left in the quarantine.
    assert_eq!(restore_quarantine(&fixture.repo), Ok(0));
}

#[test]
fn a_view_shared_with_a_reachable_operation_stays() {
    let (fixture, [a, _, c]) = chain();
    let shared = fixture.view_of(&c);
    let lost = fixture.op_with_view("b1", &shared, &[&a], &meta("lost", None), true);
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

    assert_eq!(
        (summary.workspaces, summary.workspaces_unmapped),
        (2, 1),
        "{summary:?}"
    );
    assert!(fixture.exists(&z) && fixture.exists(&x));
    assert!(fixture.view_exists(&fixture.view_of(&z)));
    assert!(!fixture.exists(&gone));
}

#[test]
fn an_unreadable_operation_under_a_workspace_stops_the_pass() {
    let (fixture, [a, _, _]) = chain();
    let x = fixture.op("b1", &[&a], true);
    let z = fixture.op("b2", &[&x], true);
    let lost = fixture.op("b3", &[&a], true);
    fixture.record("second", &z);
    std::fs::write(
        fixture.repo.join("op_store/operations").join(&x),
        b"\x0a\xff",
    )
    .unwrap();
    age(&fixture.repo.join("op_store/operations").join(&x), OLD);

    let summary = fixture.pass(2, Mode::Apply);

    assert_eq!(
        summary.rule.skipped.as_deref(),
        Some("operation_unreadable"),
        "{summary:?}"
    );
    assert!(fixture.exists(&lost) && fixture.exists(&x));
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

/// JJ creates an empty index for older repositories: a workspace the view
/// names but the index lacks stops the pass instead of losing protection.
#[test]
fn a_workspace_missing_from_the_index_stops_the_pass() {
    let fixture = Fixture::new();
    fixture.view_names.borrow_mut().push("ghost".into());
    let a = fixture.op("a1", &[ROOT], true);
    let c = fixture.op("a3", &[&a], true);
    fixture.heads(&[&c]);
    fixture.record("default", &c);
    let lost = fixture.op("b1", &[&a], true);
    fixture.op("b2", &[&a], true);

    let summary = fixture.pass(1, Mode::Apply);

    assert_eq!(
        summary.rule.skipped.as_deref(),
        Some("workspace_not_indexed"),
        "{summary:?}"
    );
    assert!(fixture.exists(&lost));
}

/// A workspace on an unmounted volume is never dropped from protection.
#[test]
fn a_workspace_whose_directory_is_missing_stops_the_pass() {
    let fixture = Fixture::new();
    fixture.view_names.borrow_mut().push("second".into());
    let a = fixture.op("a1", &[ROOT], true);
    let c = fixture.op("a3", &[&a], true);
    fixture.heads(&[&c]);
    fixture.record("default", &c);
    let x = fixture.op("b1", &[&a], true);
    fixture.record("second", &x);
    fixture.op("b2", &[&a], true);
    std::fs::remove_dir_all(fixture.root_of("second")).unwrap();

    let summary = fixture.pass(1, Mode::Apply);

    assert_eq!(
        summary.rule.skipped.as_deref(),
        Some("workspace_missing"),
        "{summary:?}"
    );
    assert!(fixture.exists(&x));
}

/// A pass stopped at a missing workspace retries in 15 minutes, not 6
/// hours, and asks the orphan workspace rule (which runs before the trim
/// in a worker run) to forget such workspaces on the next run.
#[test]
fn a_missing_workspace_stop_retries_soon_and_requests_an_orphan_pass() {
    let fixture = Fixture::new();
    fixture.view_names.borrow_mut().push("second".into());
    let a = fixture.op("a1", &[ROOT], true);
    let c = fixture.op("a3", &[&a], true);
    fixture.heads(&[&c]);
    fixture.record("default", &c);
    let x = fixture.op("b1", &[&a], true);
    fixture.record("second", &x);
    std::fs::remove_dir_all(fixture.root_of("second")).unwrap();
    let requested = crate::jj_orphan_workspaces::due_marker(&fixture.main);
    let stopped = fixture.pass(1, Mode::DryRun);
    assert_eq!(stopped.rule.skipped.as_deref(), Some("workspace_missing"));

    assert_eq!(
        next_pass_gap(&fixture.main, &stopped),
        MISSING_WORKSPACE_RETRY_MS
    );
    assert!(requested.exists(), "the orphan rule is asked to run");

    std::fs::remove_file(&requested).unwrap();
    let mut quiet = TrimSummary::new(Mode::Apply);
    quiet.rule.skipped = Some("workspace_not_indexed".into());
    assert_eq!(next_pass_gap(&fixture.main, &quiet), IDLE_INTERVAL_MS);
    assert!(!requested.exists(), "no request for any other stop");
}

#[test]
fn an_operation_written_mid_pass_keeps_what_it_reaches() {
    let (fixture, [a, _, c]) = chain();
    // Views sort first: `e0…` (of q) is examined before `eb…` (of x).
    let q_view = id("e0");
    fixture.view(&q_view, true);
    let q = fixture.op_with_view("b0", &q_view, &[&a], &meta("q", None), true);
    let x = fixture.op("b1", &[&a], true);
    let x_view = fixture.view_of(&x);
    let mut calls = 0;
    let summary = fixture.pass_with(
        2,
        Mode::Apply,
        1,
        &mut |_, _, _| panic!("no abandon"),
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

/// A head that comes to name a file after it was chosen, within the same
/// batch, puts it back from the quarantine before anything is unlinked.
#[test]
fn a_quarantined_file_a_new_head_names_is_put_back() {
    let (fixture, [a, _, c]) = chain();
    let x = fixture.op("b1", &[&a], true);
    let x_view = fixture.view_of(&x);
    fixture.op("b2", &[&a], true);
    let mut calls = 0;
    let summary = fixture.pass_with(
        2,
        Mode::Apply,
        64,
        &mut |_, _, _| panic!("no abandon"),
        &mut |_| {
            calls += 1;
            if calls == 1 {
                // JJ writes an operation on `x`'s view (restored state).
                let w = fixture.op_with_view("c1", &x_view, &[&c], &meta("w", None), false);
                fixture.heads(&[&w]);
            }
            true
        },
    );

    assert!(fixture.view_exists(&x_view), "{summary:?}");
    assert!(summary.quarantine_restored >= 1, "{summary:?}");
    assert_eq!(summary.rule.removed, 0, "{summary:?}");
    assert_eq!(restore_quarantine(&fixture.repo), Ok(0));
}

#[test]
fn a_crashed_pass_leaves_its_quarantine_for_the_next_to_restore() {
    let (fixture, [a, _, _]) = chain();
    let x = fixture.op("b1", &[&a], true);
    let x_view = fixture.view_of(&x);
    for kind in ["views", "operations"] {
        std::fs::create_dir_all(fixture.repo.join("op_store").join(QUARANTINE).join(kind)).unwrap();
    }
    std::fs::rename(
        fixture.repo.join("op_store/views").join(&x_view),
        fixture
            .repo
            .join("op_store")
            .join(QUARANTINE)
            .join("views")
            .join(&x_view),
    )
    .unwrap();

    let summary = fixture.pass(2, Mode::Apply);

    assert_eq!(summary.quarantine_restored, 1, "{summary:?}");
    assert!(fixture.view_exists(&x_view));
}

#[test]
fn at_or_below_the_trigger_nothing_is_deleted() {
    let (fixture, [a, _, _]) = chain();
    let lost = fixture.op("b1", &[&a], true);

    let summary = fixture.pass(2, Mode::Apply);

    assert_eq!(summary.rule.skipped, None);
    assert_eq!((summary.operation_files, summary.rule.removed), (4, 0));
    assert!(fixture.exists(&lost));
}

#[test]
fn a_dry_run_changes_nothing_and_reports_what_would_go() {
    let (fixture, [a, _, _]) = chain();
    fixture.op("b1", &[&a], true);
    fixture.op("b2", &[&a], true);
    let before = fixture.files();

    let summary = fixture.pass(1, Mode::DryRun);

    assert!(summary.dry_run);
    assert_eq!(
        summary.abandon.as_deref(),
        Some("would_abandon"),
        "{summary:?}"
    );
    assert_eq!(summary.operations_abandoned, 2, "{summary:?}");
    assert_eq!(summary.rule.removed, 4);
    assert_eq!(fixture.files(), before);
}

#[test]
fn a_dry_run_estimate_respects_a_deep_pin() {
    let (fixture, [a, _, _, _]) = chain_of_four();
    fixture.record("second", &a);
    fixture.op("b1", &[&a], true);

    let summary = fixture.pass(1, Mode::DryRun);

    // a is the deepest operation: nothing below it to abandon.
    assert_eq!(summary.abandon.as_deref(), Some("pinned"), "{summary:?}");
    assert_eq!(summary.operations_abandoned, 0);
}

/// The abandon step rewrites the kept operations; every workspace moves to
/// its rewritten twin, nothing is deleted while the abandon is recent, and
/// a later pass deletes the old chain.
#[test]
fn abandoning_remaps_every_workspace_and_waits_before_deleting() {
    let (fixture, [a, b, c, d]) = chain_of_four();
    let mut pinned_seen = BTreeSet::new();
    let mut twins = None;
    let summary = fixture.pass_with(
        1,
        Mode::Apply,
        1,
        &mut |keep, pinned, _| {
            assert_eq!(keep, 1);
            pinned_seen = pinned.clone();
            twins = Some(rewrite_c_and_d(&fixture, &c, &d));
            Ok(Abandon::Abandoned)
        },
        &mut |_| panic!("the abandoning pass deletes nothing"),
    );
    let (c2, d2) = twins.unwrap();

    assert_eq!(pinned_seen, BTreeSet::from([c.clone(), d.clone()]));
    assert_eq!(summary.abandon.as_deref(), Some("abandoned"));
    assert_eq!(summary.operations_abandoned, 2, "{summary:?}");
    assert_eq!(
        (summary.workspaces_remapped, summary.workspaces_unmapped),
        (2, 0)
    );
    assert_eq!(fixture.recorded("default"), d2);
    assert_eq!(fixture.recorded("second"), c2);

    // The orphans keep their old times; the abandon record holds them.
    let summary = fixture.pass(1, Mode::Apply);
    assert_eq!(
        summary.rule.skipped.as_deref(),
        Some("recent_abandon"),
        "{summary:?}"
    );
    assert!([&a, &b, &c, &d].iter().all(|op| fixture.exists(op)));

    fixture.abandoned_ago(OLD);
    let summary = fixture.pass(1, Mode::Apply);
    assert_eq!(summary.operation_files_deleted, 4, "{summary:?}");
    assert!(fixture.exists(&c2) && fixture.exists(&d2));
    assert!(fixture.view_exists(&fixture.view_of(&c2)));
}

/// The metadata may be re-encoded (tags here): the twin is still found by
/// its time, description, host and user.
#[test]
fn a_twin_with_re_encoded_tags_is_still_found() {
    let (fixture, [_, _, c, d]) = chain_of_four();
    let c2 = fixture.op_with_view(
        "d3",
        &fixture.view_of(&c),
        &[ROOT],
        &meta("a3", Some("x")),
        false,
    );
    let d2 = fixture.op_with_view(
        "d4",
        &fixture.view_of(&d),
        &[&c2],
        &meta("a4", Some("y")),
        false,
    );
    fixture.heads(&[&d2]);
    fixture.abandoned_ago(Duration::ZERO);

    let summary = fixture.pass(1, Mode::Apply);

    assert_eq!(summary.workspaces_remapped, 2, "{summary:?}");
    assert_eq!(fixture.recorded("second"), c2);
}

/// A crash after the abandon (before the remap) is repaired by the next
/// pass, which remaps first.
#[test]
fn a_crash_after_the_abandon_is_remapped_by_the_next_pass() {
    let (fixture, [a, _, c, d]) = chain_of_four();
    fixture.abandoned_ago(Duration::ZERO);
    let (c2, d2) = rewrite_c_and_d(&fixture, &c, &d);

    let summary = fixture.pass(1, Mode::Apply);

    assert_eq!(
        (summary.workspaces_remapped, summary.workspaces_unmapped),
        (2, 0),
        "{summary:?}"
    );
    assert_eq!(fixture.recorded("default"), d2);
    assert_eq!(fixture.recorded("second"), c2);
    assert_eq!(summary.rule.skipped.as_deref(), Some("recent_abandon"));
    assert!(fixture.exists(&a) && fixture.exists(&c));
}

/// A working copy busy during the remap stays at its old operation (kept
/// whole), blocks the next abandon, and is remapped by a later pass.
#[cfg(unix)]
#[test]
fn a_remap_that_timed_out_is_retried_and_blocks_abandoning_meanwhile() {
    let (fixture, [_, _, c, d]) = chain_of_four();
    let lock = fixture
        .root_of("second")
        .join(".jj/working_copy/working_copy.lock");
    let held = std::fs::File::create(&lock).unwrap();
    held.lock().unwrap();
    let mut twins = None;
    let summary = fixture.pass_with(
        1,
        Mode::Apply,
        1,
        &mut |_, _, _| {
            twins = Some(rewrite_c_and_d(&fixture, &c, &d));
            Ok(Abandon::Abandoned)
        },
        &mut |_| true,
    );
    let (c2, _) = twins.unwrap();
    assert_eq!(
        (summary.workspaces_remapped, summary.workspaces_unmapped),
        (1, 1),
        "{summary:?}"
    );
    assert_eq!(fixture.recorded("second"), c);

    // Still busy, more history: the unmapped workspace blocks abandoning.
    for tag in ["f1", "f2", "f3"] {
        fixture.op(tag, &[&id("d4")], true);
    }
    let e = fixture.op("f4", &[&id("d4")], true);
    fixture.heads(&[&e]);
    fixture.record("default", &e);
    let summary = fixture.pass(1, Mode::Apply);
    assert_eq!(
        summary.abandon.as_deref(),
        Some("unmapped_workspace"),
        "{summary:?}"
    );

    drop(held);
    let _ = std::fs::remove_file(&lock);
    let summary = fixture.pass_with(
        1,
        Mode::Apply,
        1,
        &mut |_, _, _| Ok(Abandon::Pinned),
        &mut |_| true,
    );
    assert_eq!(summary.workspaces_remapped, 1, "{summary:?}");
    assert_eq!(fixture.recorded("second"), c2);
}

#[test]
fn a_pinned_history_abandons_nothing_but_still_deletes_orphans() {
    let (fixture, [a, b, c, d]) = chain_of_four();
    fixture.record("second", &a);
    let orphan = fixture.op("b1", &[&a], true);
    let orphan_view = fixture.view_of(&orphan);

    let summary = fixture.pass_with(
        1,
        Mode::Apply,
        1,
        &mut |_, pinned, _| {
            assert!(pinned.contains(&a));
            Ok(Abandon::Pinned)
        },
        &mut |_| true,
    );

    assert_eq!(summary.abandon.as_deref(), Some("pinned"), "{summary:?}");
    assert!(!fixture.exists(&orphan) && !fixture.view_exists(&orphan_view));
    assert!([&a, &b, &c, &d].iter().all(|op| fixture.exists(op)));
    assert!(
        !fixture.marker.exists(),
        "a pinned pass leaves no abandon record"
    );
}

#[test]
fn the_cut_sits_below_every_pin_and_is_refused_when_too_shallow() {
    let ids: Vec<String> = (0..10).map(|n| id(&format!("a{n}"))).collect();
    let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
    let pins = |n: &[usize]| {
        n.iter()
            .map(|n| ids[*n].to_string())
            .collect::<BTreeSet<_>>()
    };
    assert_eq!(choose_cut(&ids, 3, &pins(&[])), Some(3));
    assert_eq!(choose_cut(&ids, 3, &pins(&[1])), Some(3));
    assert_eq!(choose_cut(&ids, 3, &pins(&[1, 5])), Some(6));
    assert_eq!(choose_cut(&ids, 3, &pins(&[8])), None);
}

/// Through a merge, a pin listed above the cut can still be its ancestor.
#[test]
fn the_below_cut_check_follows_merges() {
    let fixture = Fixture::new();
    let a = fixture.op("a1", &[ROOT], true);
    let p = fixture.op("a2", &[&a], true);
    let b = fixture.op("a3", &[&a], true);
    let c = fixture.op("a4", &[&b, &p], true);
    let pinned = BTreeSet::from([p.clone()]);

    assert_eq!(cut_spares(&fixture.repo, &c, &pinned), Ok(false));
    assert_eq!(cut_spares(&fixture.repo, &b, &pinned), Ok(true));
}

#[test]
fn an_unmapped_workspace_blocks_abandoning() {
    let (fixture, [a, _, _, _]) = chain_of_four();
    let stray = fixture.op("b1", &[&a], true);
    fixture.record("second", &stray);

    let summary = fixture.pass(1, Mode::Apply);

    assert_eq!(
        summary.abandon.as_deref(),
        Some("unmapped_workspace"),
        "{summary:?}"
    );
    assert!(fixture.exists(&stray));
}

/// root <- a <- b <- c <- d (head, default); the views name `second` too.
/// `second` is recorded at b.
fn idle_candidate() -> (Fixture, [String; 4]) {
    let fixture = Fixture::new();
    fixture.view_names.borrow_mut().push("second".into());
    let a = fixture.op("a1", &[ROOT], true);
    let b = fixture.op("a2", &[&a], true);
    let c = fixture.op("a3", &[&b], true);
    let d = fixture.op("a4", &[&c], true);
    fixture.heads(&[&d]);
    fixture.record("default", &d);
    fixture.record("second", &b);
    (fixture, [a, b, c, d])
}

/// Age `name`'s checkout past [`advance::ADVANCE_IDLE_AFTER`].
fn make_idle(fixture: &Fixture, name: &str) {
    age(
        &fixture.root_of(name).join(".jj/working_copy/checkout"),
        advance::ADVANCE_IDLE_AFTER + Duration::from_secs(60),
    );
}

/// The pins one applying pass hands the abandon, and its summary.
fn pins_of_pass(fixture: &Fixture) -> (BTreeSet<String>, TrimSummary) {
    let mut seen = BTreeSet::new();
    let summary = fixture.pass_with(
        1,
        Mode::Apply,
        1,
        &mut |_, pinned, _| {
            seen = pinned.clone();
            Ok(Abandon::Pinned)
        },
        &mut |_| true,
    );
    (seen, summary)
}

/// An idle workspace whose working-copy commit is the same at its operation
/// and at the head is moved to the head, so it no longer pins the cut.
#[test]
fn an_idle_unchanged_workspace_is_advanced_to_the_head() {
    let (fixture, [_, _, _, d]) = idle_candidate();
    make_idle(&fixture, "second");

    let (pinned, summary) = pins_of_pass(&fixture);

    assert_eq!(summary.workspaces_advanced, 1, "{summary:?}");
    assert_eq!(pinned, BTreeSet::from([d.clone()]));
    assert_eq!(fixture.recorded("second"), d);
    let checkout =
        std::fs::read(fixture.root_of("second").join(".jj/working_copy/checkout")).unwrap();
    let mut expected = Vec::new();
    field(&mut expected, 2, &unhex(&d).unwrap());
    field(&mut expected, 3, b"second");
    assert_eq!(checkout, expected, "only the operation id changes");
}

/// A workspace whose commit changed since its operation is stale: JJ needs
/// that operation to update it, so it keeps its pin.
#[test]
fn an_idle_stale_workspace_keeps_its_pin() {
    let (fixture, [a, b, _, d]) = idle_candidate();
    let mut view = Vec::new();
    for (name, commit) in [("default", 9u8), ("second", 8u8)] {
        let mut entry = Vec::new();
        field(&mut entry, 1, name.as_bytes());
        field(&mut entry, 2, &[commit; 20]);
        field(&mut view, 8, &entry);
    }
    let view_id = id("ec");
    std::fs::write(fixture.repo.join("op_store/views").join(&view_id), view).unwrap();
    let stale = fixture.op_with_view("a9", &view_id, &[&a], &meta("a9", None), true);
    let head = fixture.op("b4", &[&d, &stale], true);
    fixture.heads(&[&head]);
    fixture.record("default", &head);
    fixture.record("second", &stale);
    make_idle(&fixture, "second");

    let (pinned, summary) = pins_of_pass(&fixture);

    assert_eq!(summary.workspaces_advanced, 0, "{summary:?}");
    assert!(pinned.contains(&stale), "{pinned:?}");
    assert_eq!(fixture.recorded("second"), stale);
    assert!(fixture.exists(&b));
}

/// A checkout touched within the idle window may belong to an agent at
/// work: it is left alone.
#[test]
fn a_recently_used_workspace_is_not_advanced() {
    let (fixture, [_, b, _, _]) = idle_candidate();

    let (pinned, summary) = pins_of_pass(&fixture);

    assert_eq!(summary.workspaces_advanced, 0, "{summary:?}");
    assert!(pinned.contains(&b));
    assert_eq!(fixture.recorded("second"), b);
}

/// A working copy locked by a JJ command is left alone and keeps its pin.
#[test]
fn a_locked_working_copy_is_not_advanced() {
    let (fixture, [_, b, _, _]) = idle_candidate();
    make_idle(&fixture, "second");
    let lock = fixture
        .root_of("second")
        .join(".jj/working_copy/working_copy.lock");
    let held = std::fs::File::create(&lock).unwrap();
    held.lock().unwrap();

    let (pinned, summary) = pins_of_pass(&fixture);

    assert_eq!(summary.workspaces_advanced, 0, "{summary:?}");
    assert!(pinned.contains(&b), "{pinned:?}");
    assert_eq!(fixture.recorded("second"), b);
    drop(held);
}

/// A dry run counts the advance and writes nothing.
#[test]
fn a_dry_run_counts_an_advance_without_writing() {
    let (fixture, [_, b, _, _]) = idle_candidate();
    make_idle(&fixture, "second");

    let summary = fixture.pass(1, Mode::DryRun);

    assert_eq!(summary.workspaces_advanced, 1, "{summary:?}");
    assert_eq!(fixture.recorded("second"), b);
}

/// A workspace whose recorded operation file is gone (the history was
/// deleted before it could be remapped) and whose checkout is a day old
/// is stranded: JJ cannot load it, so it no longer blocks the abandon.
#[test]
fn a_stranded_workspace_does_not_block_abandoning() {
    let (fixture, [_, _, _, d]) = chain_of_four();
    let gone = id("ff");
    fixture.record("second", &gone);
    age(
        &fixture.root_of("second").join(".jj/working_copy/checkout"),
        STRANDED_AFTER + Duration::from_secs(60),
    );
    let mut asked = false;

    let summary = fixture.pass_with(
        1,
        Mode::Apply,
        1,
        &mut |_, _, _| {
            asked = true;
            Ok(Abandon::Pinned)
        },
        &mut |_| true,
    );

    assert!(asked, "the abandon must be attempted: {summary:?}");
    assert_eq!(
        (summary.workspaces_stranded, summary.workspaces_unmapped),
        (1, 0),
        "{summary:?}"
    );
    assert_eq!(summary.abandon.as_deref(), Some("pinned"));
    assert_eq!(fixture.recorded("second"), gone, "never rewritten");
    assert!(fixture.exists(&d));
}

/// A young checkout naming a missing operation may be mid-write, and an
/// operation sitting in the quarantine is not gone: both stay unmapped and
/// block the abandon.
#[test]
fn a_young_or_quarantined_missing_operation_still_blocks_abandoning() {
    let (fixture, [a, _, _, _]) = chain_of_four();
    fixture.record("second", &id("ff"));
    let summary = fixture.pass(1, Mode::Apply);
    assert_eq!(
        (summary.workspaces_stranded, summary.abandon.as_deref()),
        (0, Some("unmapped_workspace")),
        "{summary:?}"
    );

    let (fixture, [a2, _, _, _]) = chain_of_four();
    assert_eq!(a, a2);
    let held = fixture.op("b1", &[&a2], true);
    fixture.record("second", &held);
    age(
        &fixture.root_of("second").join(".jj/working_copy/checkout"),
        STRANDED_AFTER + Duration::from_secs(60),
    );
    let quarantined = quarantine(&fixture.repo, Kind::Operation);
    std::fs::create_dir_all(&quarantined).unwrap();
    std::fs::rename(
        fixture.repo.join("op_store/operations").join(&held),
        quarantined.join(&held),
    )
    .unwrap();
    let summary = fixture.pass(1, Mode::DryRun);
    assert_eq!(
        (summary.workspaces_stranded, summary.abandon.as_deref()),
        (0, Some("unmapped_workspace")),
        "{summary:?}"
    );
}

#[cfg(unix)]
#[test]
fn a_busy_working_copy_is_left_unmapped() {
    let (fixture, c, after, workspace) = remap_setup();
    let lock = fixture.main.join(".jj/working_copy/working_copy.lock");
    let held = std::fs::File::create(&lock).unwrap();
    held.lock().unwrap();

    let remapped = remap_workspace(
        &fixture.repo,
        &workspace,
        &after,
        &twins(&fixture.repo, &after),
        Instant::now() + Duration::from_secs(1),
    );

    assert_eq!(remapped, Remap::Busy);
    assert_eq!(fixture.recorded("default"), c);
}

/// A remap setup: the default workspace at `c`, whose rewritten twin is the
/// only head.
#[cfg(unix)]
fn remap_setup() -> (Fixture, String, Protected, Workspace) {
    let (fixture, [_, _, c]) = chain();
    let twin = fixture.op_with_view(
        "d3",
        &fixture.view_of(&c),
        &[ROOT],
        &meta("a3", None),
        false,
    );
    fixture.heads(&[&twin]);
    let after = Protected::from_heads(&fixture.repo).unwrap();
    let workspace = discover_workspaces(&fixture.repo, &after.heads)
        .unwrap()
        .remove(0);
    (fixture, c, after, workspace)
}

#[cfg(unix)]
fn remap(fixture: &Fixture, after: &Protected, workspace: &Workspace) -> Remap {
    remap_workspace(
        &fixture.repo,
        workspace,
        after,
        &twins(&fixture.repo, after),
        Instant::now() + Duration::from_secs(5),
    )
}

#[cfg(unix)]
#[test]
fn a_linked_checkout_or_working_copy_is_refused_and_left_unchanged() {
    // A linked `checkout`: the target keeps its bytes.
    let (fixture, _, after, workspace) = remap_setup();
    let working_copy = fixture.main.join(".jj/working_copy");
    let target = fixture.main.parent().unwrap().join("elsewhere-checkout");
    std::fs::rename(working_copy.join("checkout"), &target).unwrap();
    std::os::unix::fs::symlink(&target, working_copy.join("checkout")).unwrap();
    let before = std::fs::read(&target).unwrap();
    assert_eq!(remap(&fixture, &after, &workspace), Remap::Unmapped);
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
    assert_eq!(remap(&fixture, &after, &workspace), Remap::Unmapped);
    assert_eq!(std::fs::read(moved.join("checkout")).unwrap(), before);
    assert!(!moved.join("working_copy.lock").exists());
}

#[cfg(unix)]
#[test]
fn a_planted_link_at_a_temporary_or_lock_name_is_never_followed() {
    // A link at a predictable temporary name: the remap writes through its
    // own fresh file and the link's target is untouched.
    let (fixture, _, after, workspace) = remap_setup();
    let working_copy = fixture.main.join(".jj/working_copy");
    let victim = fixture.main.parent().unwrap().join("victim");
    std::fs::write(&victim, b"keep me").unwrap();
    std::os::unix::fs::symlink(&victim, working_copy.join("checkout.aethyme-remap.tmp")).unwrap();
    assert_eq!(remap(&fixture, &after, &workspace), Remap::Moved);
    assert_eq!(fixture.recorded("default"), id("d3"));
    assert_eq!(std::fs::read(&victim).unwrap(), b"keep me");

    // A link at the lock name: not opened through, so nothing is remapped.
    let (fixture, c, after, workspace) = remap_setup();
    let working_copy = fixture.main.join(".jj/working_copy");
    let victim = fixture.main.parent().unwrap().join("victim");
    std::fs::write(&victim, b"keep me").unwrap();
    std::os::unix::fs::symlink(&victim, working_copy.join("working_copy.lock")).unwrap();
    assert_eq!(remap(&fixture, &after, &workspace), Remap::Busy);
    assert_eq!(fixture.recorded("default"), c);
    assert_eq!(std::fs::read(&victim).unwrap(), b"keep me");
    assert!(
        std::fs::symlink_metadata(working_copy.join("working_copy.lock"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
}

/// An indexed workspace the views no longer name: gone from disk, it is a
/// stale index entry; present with an unreadable checkout, it stops the pass.
#[test]
fn an_indexed_workspace_with_an_unreadable_checkout_stops_the_pass() {
    let (fixture, [a, _, _]) = chain();
    fixture.record("stale", &a);
    std::fs::remove_dir_all(fixture.root_of("stale")).unwrap();
    fixture.record("spare", &a);
    let lost = fixture.op("b1", &[&a], true);
    fixture.op("b2", &[&a], true);
    std::fs::write(
        fixture.root_of("spare").join(".jj/working_copy/checkout"),
        b"\x12\xff",
    )
    .unwrap();

    let summary = fixture.pass(2, Mode::Apply);

    assert_eq!(
        summary.rule.skipped.as_deref(),
        Some("workspace_checkout_unreadable"),
        "{summary:?}"
    );
    assert!(fixture.exists(&lost));

    // Readable again: the stale entry alone does not stop the pass.
    fixture.record("spare", &a);
    let summary = fixture.pass(2, Mode::Apply);
    assert_eq!(summary.rule.skipped, None, "{summary:?}");
    assert_eq!(summary.workspaces, 2, "{summary:?}");
}

/// A JJ command holding a working copy's lock refuses the abandon before JJ
/// runs.
#[cfg(unix)]
#[test]
fn a_locked_working_copy_refuses_the_abandon() {
    let (fixture, [_, _, _, d]) = chain_of_four();
    let workspaces = discover_workspaces(&fixture.repo, &BTreeSet::from([d.clone()])).unwrap();
    let lock = fixture
        .root_of("second")
        .join(".jj/working_copy/working_copy.lock");
    let held = std::fs::File::create(&lock).unwrap();
    held.lock().unwrap();

    let outcome = guarded_abandon(
        &fixture.repo,
        &BTreeSet::from([d.clone()]),
        &workspaces,
        &OPEN_GUARD,
        SystemTime::now(),
        || panic!("JJ must not run while a working copy is locked"),
    );

    assert_eq!(outcome, Ok(Abandon::Refused("working_copy_busy")));
    drop(held);
    let _ = std::fs::remove_file(&lock);
    let mut ran = false;
    let outcome = guarded_abandon(
        &fixture.repo,
        &BTreeSet::from([d]),
        &workspaces,
        &OPEN_GUARD,
        SystemTime::now(),
        || {
            ran = true;
            Ok(())
        },
    );
    assert_eq!(outcome, Ok(Abandon::Abandoned));
    assert!(ran);
}

/// Heads that moved since the listing refuse the abandon before JJ runs.
#[test]
fn heads_that_moved_since_the_listing_refuse_the_abandon() {
    let (fixture, [_, _, c, d]) = chain_of_four();
    let workspaces = discover_workspaces(&fixture.repo, &BTreeSet::from([d.clone()])).unwrap();

    let outcome = guarded_abandon(
        &fixture.repo,
        &BTreeSet::from([c]),
        &workspaces,
        &OPEN_GUARD,
        SystemTime::now(),
        || panic!("JJ must not run after the heads moved"),
    );

    assert_eq!(outcome, Ok(Abandon::Refused("heads_moved")));
}

/// A `jj` process running anywhere, or a process listing that fails,
/// refuses the abandon immediately before JJ would run.
#[test]
fn a_running_jj_or_a_failed_process_listing_refuses_the_abandon() {
    let (fixture, [_, _, _, d]) = chain_of_four();
    let workspaces = discover_workspaces(&fixture.repo, &BTreeSet::from([d.clone()])).unwrap();
    let heads = BTreeSet::from([d]);
    let refused = |jj_running: fn() -> Result<bool, String>| {
        guarded_abandon(
            &fixture.repo,
            &heads,
            &workspaces,
            &Guard {
                jj_running,
                ..OPEN_GUARD
            },
            SystemTime::now(),
            || panic!("JJ must not run while another jj may"),
        )
    };

    assert_eq!(refused(|| Ok(true)), Ok(Abandon::Refused("jj_running")));
    assert_eq!(
        refused(|| Err("no ps".into())),
        Ok(Abandon::Refused("process_list_failed"))
    );
}

/// An operation that landed within the quiet period refuses the abandon;
/// once every head and operation file is older, it runs.
#[test]
fn a_recently_landed_operation_refuses_the_abandon() {
    let (fixture, [_, _, _, d]) = chain_of_four();
    let workspaces = discover_workspaces(&fixture.repo, &BTreeSet::from([d.clone()])).unwrap();
    let heads = BTreeSet::from([d.clone()]);
    let guard = Guard {
        quiet: ABANDON_QUIET,
        ..OPEN_GUARD
    };
    // The head file was just written.
    let outcome = guarded_abandon(
        &fixture.repo,
        &heads,
        &workspaces,
        &guard,
        SystemTime::now(),
        || panic!("JJ must not run right after an operation landed"),
    );
    assert_eq!(outcome, Ok(Abandon::Refused("repo_busy")));

    age(&fixture.repo.join("op_heads/heads").join(&d), OLD);
    let young = fixture.op("c1", &[&d], false);
    let outcome = guarded_abandon(
        &fixture.repo,
        &heads,
        &workspaces,
        &guard,
        SystemTime::now(),
        || panic!("JJ must not run right after an operation file was written"),
    );
    assert_eq!(outcome, Ok(Abandon::Refused("repo_busy")));

    age(&fixture.repo.join("op_store/operations").join(&young), OLD);
    let mut ran = false;
    let outcome = guarded_abandon(
        &fixture.repo,
        &heads,
        &workspaces,
        &guard,
        SystemTime::now(),
        || {
            ran = true;
            Ok(())
        },
    );
    assert_eq!(outcome, Ok(Abandon::Abandoned));
    assert!(ran);
}

/// The process listing names a `jj` process by its command name, with or
/// without a path.
#[cfg(unix)]
#[test]
fn the_process_listing_finds_a_process_named_jj() {
    assert!(listing_names_jj("launchd\n/opt/homebrew/bin/jj\nzsh\n"));
    assert!(listing_names_jj("  jj  \n"));
    assert!(!listing_names_jj("jjx\n/usr/bin/ajj\nbash\n"));

    let dir = tempfile::tempdir().unwrap();
    let fake = dir.path().join("jj");
    std::os::unix::fs::symlink("/bin/sleep", &fake).unwrap();
    let mut child = Command::new(&fake).arg("30").spawn().unwrap();
    let seen = jj_process_running();
    let _ = child.kill();
    let _ = child.wait();
    assert_eq!(seen, Ok(true));
}

/// While a recorded `concurrent_head` still has several heads, the pass
/// abandons nothing.
#[test]
fn an_unsettled_concurrent_head_keeps_abandons_off() {
    let (fixture, [_, _, _, _]) = chain_of_four();
    let mut settings = Settings::new(1, Mode::Apply);
    settings.abandon_allowed = false;
    let summary = trim(
        &Paths {
            repo: &fixture.repo,
            marker: &fixture.marker,
        },
        &settings,
        SystemTime::now(),
        Instant::now() + Duration::from_secs(60),
        &mut Hooks {
            abandon: &mut |_, _, _| panic!("no abandon while a concurrent head is unsettled"),
            before_unlink: &mut |_| true,
            after_unlink: &mut |_| {},
        },
    );
    assert_eq!(
        summary.abandon.as_deref(),
        Some("concurrent_head_unresolved"),
        "{summary:?}"
    );
}

/// An operation committed on the old history while JJ rewrote it leaves two
/// heads: the pass records `concurrent_head`, keeps the abandon record, and
/// deletes and remaps nothing.
#[test]
fn an_operation_landing_during_the_abandon_stops_the_pass() {
    let (fixture, [a, b, c, d]) = chain_of_four();
    let orphan = fixture.op("b1", &[&a], true);
    let before = fixture.files();
    let summary = fixture.pass_with(
        1,
        Mode::Apply,
        1,
        &mut |_, _, _| {
            let (_, d2) = rewrite_c_and_d(&fixture, &c, &d);
            let late = fixture.op("c9", &[&d], false);
            fixture.heads(&[&d2, &late]);
            Ok(Abandon::Abandoned)
        },
        &mut |_| true,
    );

    assert_eq!(
        summary.abandon.as_deref(),
        Some("concurrent_head"),
        "{summary:?}"
    );
    assert!(fixture.marker.exists(), "the abandon record stays");
    assert_eq!(fixture.recorded("second"), c);
    assert!(
        [&a, &b, &c, &d, &orphan]
            .iter()
            .all(|op| fixture.exists(op))
    );
    // Only the rewrite and the late operation were added: nothing deleted.
    assert_eq!(fixture.files(), before + 4, "{summary:?}");
    assert_eq!(summary.rule.removed, 0);
}

/// An operation that lands after the first look but before the second
/// (after the remap) is still a concurrent head.
#[test]
fn a_head_landing_after_the_remap_is_a_concurrent_head() {
    let (fixture, [_, _, c, d]) = chain_of_four();
    let late_parent = d.clone();
    let repo = fixture.repo.clone();
    LATE_HEADS.with(|hook| {
        *hook.borrow_mut() = Some(Box::new(move || {
            let late = id("c9");
            std::fs::write(
                repo.join("op_store/operations").join(&late),
                operation_bytes(&id("ec9"), &[&late_parent], &meta("c9", None)),
            )
            .unwrap();
            std::fs::write(repo.join("op_heads/heads").join(&late), b"").unwrap();
        }));
    });
    let summary = fixture.pass_with(
        1,
        Mode::Apply,
        1,
        &mut |_, _, _| {
            rewrite_c_and_d(&fixture, &c, &d);
            Ok(Abandon::Abandoned)
        },
        &mut |_| true,
    );
    LATE_HEADS.with(|hook| *hook.borrow_mut() = None);

    assert_eq!(
        summary.abandon.as_deref(),
        Some("concurrent_head"),
        "{summary:?}"
    );
    assert!(fixture.marker.exists());
}

/// Several heads within the abandon window are reported as a concurrent
/// head; long after an abandon they are ordinary divergence.
#[test]
fn several_heads_soon_after_an_abandon_are_a_concurrent_head() {
    let (fixture, [a, _, c]) = chain();
    let e = fixture.op("b1", &[&a], true);
    fixture.heads(&[&c, &e]);
    let orphan = fixture.op("b2", &[&a], true);
    fixture.abandoned_ago(Duration::ZERO);

    let summary = fixture.pass(2, Mode::Apply);
    assert_eq!(
        summary.abandon.as_deref(),
        Some("concurrent_head"),
        "{summary:?}"
    );
    assert!(fixture.exists(&orphan));

    fixture.abandoned_ago(OLD);
    let summary = fixture.pass(2, Mode::Apply);
    assert_eq!(summary.abandon, None, "{summary:?}");
}

/// A failed abandon after which the heads moved (JJ killed after it had
/// written them) remaps like a success, keeps the record, and comes back
/// soon.
#[test]
fn a_failed_abandon_that_moved_the_heads_still_remaps() {
    let (fixture, [_, _, c, d]) = chain_of_four();
    let mut twins = None;
    let summary = fixture.pass_with(
        1,
        Mode::Apply,
        1,
        &mut |_, _, _| {
            twins = Some(rewrite_c_and_d(&fixture, &c, &d));
            Err("jj op abandon exceeded its 90 s command limit".into())
        },
        &mut |_| true,
    );
    let (c2, d2) = twins.unwrap();

    assert_eq!(summary.abandon.as_deref(), Some("failed"), "{summary:?}");
    assert_eq!(summary.workspaces_remapped, 2, "{summary:?}");
    assert_eq!(fixture.recorded("default"), d2);
    assert_eq!(fixture.recorded("second"), c2);
    assert!(fixture.marker.exists());
    assert!(summary.busy(), "a failed abandon is due again soon");
}

/// An abandon that fails before JJ runs (its record cannot be written)
/// still makes the lane due soon: no recent-abandon record or removal in
/// its summary would.
#[cfg(unix)]
#[test]
fn an_abandon_that_could_not_be_recorded_is_due_again_soon() {
    use std::os::unix::fs::PermissionsExt as _;

    let (fixture, _) = chain_of_four();
    let base = fixture.marker.parent().unwrap().to_path_buf();
    std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o555)).unwrap();
    let mut ran = false;
    let summary = fixture.pass_with(
        1,
        Mode::Apply,
        1,
        &mut |_, _, _| {
            ran = true;
            Ok(Abandon::Abandoned)
        },
        &mut |_| true,
    );
    std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o755)).unwrap();

    assert!(!ran, "JJ never runs without the abandon record");
    assert_eq!(summary.abandon.as_deref(), Some("failed"), "{summary:?}");
    assert!(!fixture.marker.exists());
    assert_eq!(summary.rule.removed, 0, "{summary:?}");
    assert_eq!(summary.rule.skipped, None, "{summary:?}");
    assert!(
        summary.busy(),
        "a failed abandon is due again soon: {summary:?}"
    );
}

/// The order test's process check: records whether the broker lock is
/// held, then changes everything an earlier check looks at, so a check
/// running after it would refuse.
fn disturbing_process_check() -> Result<bool, String> {
    let root = ORDER_ROOT.with(|root| root.borrow().clone()).unwrap();
    let held = crate::jj_workspace_lock::acquire(
        &root,
        "a test",
        crate::jj_workspace_lock::Patience::Total(Duration::ZERO),
    )
    .is_err();
    LOCK_HELD_AT_PS.with(|seen| *seen.borrow_mut() = Some(held));
    let repo = root.join(".jj/repo");
    let late = id("c8");
    std::fs::write(
        repo.join("op_store/operations").join(&late),
        operation_bytes(&id("ec8"), &[ROOT], &meta("c8", None)),
    )
    .unwrap();
    std::fs::write(repo.join("op_heads/heads").join(&late), b"").unwrap();
    Ok(false)
}

/// The process check runs last, and every check and the abandon run under
/// the broker's JJ workspace lock.
#[cfg(unix)]
#[test]
fn the_process_check_is_last_and_every_check_runs_under_the_broker_lock() {
    let (fixture, [_, _, _, d]) = chain_of_four();
    age(&fixture.repo.join("op_heads/heads").join(&d), OLD);
    let workspaces = discover_workspaces(&fixture.repo, &BTreeSet::from([d.clone()])).unwrap();
    ORDER_ROOT.with(|root| *root.borrow_mut() = Some(fixture.main.clone()));
    let mut held = Duration::ZERO;
    let mut lock_held_at_run = None;
    let outcome = locked_abandon(
        &fixture.main,
        &BTreeSet::from([d]),
        &workspaces,
        &Guard {
            quiet: ABANDON_QUIET,
            jj_running: disturbing_process_check,
        },
        &mut held,
        || {
            lock_held_at_run = Some(
                crate::jj_workspace_lock::acquire(
                    &fixture.main,
                    "a test",
                    crate::jj_workspace_lock::Patience::Total(Duration::ZERO),
                )
                .is_err(),
            );
            Ok(())
        },
    );
    ORDER_ROOT.with(|root| *root.borrow_mut() = None);

    assert_eq!(outcome, Ok(Abandon::Abandoned), "a check ran after ps");
    assert_eq!(LOCK_HELD_AT_PS.with(|seen| *seen.borrow()), Some(true));
    assert_eq!(lock_held_at_run, Some(true));
    // Released afterwards.
    assert!(
        crate::jj_workspace_lock::acquire(
            &fixture.main,
            "a test",
            crate::jj_workspace_lock::Patience::Total(Duration::ZERO)
        )
        .is_ok()
    );
}

/// A file JJ rewrites under the same name between the identity check and
/// the move is put back, not deleted.
#[test]
fn a_file_replaced_between_the_check_and_the_move_is_put_back() {
    let (fixture, [a, _, _]) = chain();
    let lost = fixture.op("b1", &[&a], true);
    let lost_view = fixture.view_of(&lost);
    fixture.op("b2", &[&a], true);
    let view_path = fixture.repo.join("op_store/views").join(&lost_view);
    let target = view_path.clone();
    BEFORE_MOVE.with(|hook| {
        *hook.borrow_mut() = Some(Box::new(move |path: &Path| {
            if path == target {
                // Same name, a new file (new inode and time).
                std::fs::remove_file(path).unwrap();
                std::fs::write(path, b"rewritten").unwrap();
            }
        }));
    });

    let summary = fixture.pass(2, Mode::Apply);
    BEFORE_MOVE.with(|hook| *hook.borrow_mut() = None);

    assert_eq!(
        std::fs::read(&view_path).unwrap(),
        b"rewritten",
        "{summary:?}"
    );
    assert!(
        summary.rule.kept_by_reason.contains_key("changed"),
        "{summary:?}"
    );
    assert_eq!(restore_quarantine(&fixture.repo), Ok(0));
}

/// A working copy busy for a moment after the abandon is remapped by a
/// later sweep of the same pass.
#[cfg(unix)]
#[test]
fn a_briefly_busy_working_copy_is_remapped_within_the_pass() {
    let (fixture, [_, _, c, d]) = chain_of_four();
    let lock = fixture
        .root_of("second")
        .join(".jj/working_copy/working_copy.lock");
    let mut twins = None;
    let mut holder = None;
    let mut settings = Settings::new(1, Mode::Apply);
    settings.recheck_every = 1;
    settings.remap_attempts = 4;
    settings.remap_gap = Duration::from_millis(500);
    let summary = trim(
        &Paths {
            repo: &fixture.repo,
            marker: &fixture.marker,
        },
        &settings,
        SystemTime::now(),
        Instant::now() + Duration::from_secs(60),
        &mut Hooks {
            abandon: &mut |_, _, _| {
                twins = Some(rewrite_c_and_d(&fixture, &c, &d));
                // A JJ command takes the second working copy's lock for
                // longer than one remap waits.
                let held = std::fs::File::create(&lock).unwrap();
                held.lock().unwrap();
                let lock = lock.clone();
                holder = Some(std::thread::spawn(move || {
                    std::thread::sleep(WORKING_COPY_LOCK_WAIT + Duration::from_millis(300));
                    let _ = std::fs::remove_file(&lock);
                    drop(held);
                }));
                Ok(Abandon::Abandoned)
            },
            before_unlink: &mut |_| true,
            after_unlink: &mut |_| {},
        },
    );
    holder.unwrap().join().unwrap();
    let (c2, _) = twins.unwrap();

    assert_eq!(
        (summary.workspaces_remapped, summary.workspaces_unmapped),
        (2, 0),
        "{summary:?}"
    );
    assert_eq!(fixture.recorded("second"), c2);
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
                // A CI runner has no global git identity.
                .env("GIT_AUTHOR_NAME", "Fixture")
                .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
                .env("GIT_COMMITTER_NAME", "Fixture")
                .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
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

/// A `concurrent_head` is recorded loudly: status advice names the
/// repository and abandons stay off until the heads are back to one.
#[test]
fn a_concurrent_head_is_advised_and_blocks_abandons_until_one_head() {
    let storage = crate::test_storage::TestStorage::new();
    let owner = tempfile::tempdir().unwrap();
    let root = owner.path().join("repository");
    std::fs::create_dir_all(&root).unwrap();
    let git = |args: &[&str]| {
        assert!(
            Command::new("git")
                .args(args)
                .current_dir(&root)
                // A CI runner has no global git identity.
                .env("GIT_AUTHOR_NAME", "Fixture")
                .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
                .env("GIT_COMMITTER_NAME", "Fixture")
                .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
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
    let heads = root.join(".jj/repo/op_heads/heads");
    std::fs::create_dir_all(&heads).unwrap();
    std::fs::write(heads.join(id("a1")), b"").unwrap();
    std::fs::write(heads.join(id("a2")), b"").unwrap();

    assert!(status_advice(broker.store_ref()).is_none());
    assert!(broker.concurrent_head_settled(1));
    broker.record_concurrent_head(1_000);

    let advice = status_advice(broker.store_ref()).unwrap();
    assert_eq!(advice.id, CONCURRENT_HEAD_ADVICE_ID);
    assert!(
        advice.summary.contains(&root.display().to_string()),
        "{advice:?}"
    );
    assert!(
        advice
            .commands
            .iter()
            .any(|command| command.contains("jj op log"))
    );
    assert!(
        !broker.concurrent_head_settled(2_000),
        "two heads: still off"
    );

    std::fs::remove_file(heads.join(id("a2"))).unwrap();
    let now = crate::clock::epoch_ms();
    assert!(broker.concurrent_head_settled(now), "one head: resumed");
    assert_eq!(broker.concurrent_head().unwrap().settled_at, Some(now));
    // Still shown for a while after it settled.
    assert!(status_advice(broker.store_ref()).is_some());
}

// --- Real JJ -------------------------------------------------------------

#[cfg(unix)]
/// `jj`, or `None` to skip. CI's Linux test shards install the pinned JJ
/// off PATH and name it in `AETHYME_TEST_REAL_JJ`: it is then exposed as
/// `jj` on PATH (the code under test runs `jj`), and a bad path fails.
/// `AETHYME_REQUIRE_JJ=1` turns a skip into a failure.
fn jj_or_skip() -> Option<()> {
    if let Some(real) = std::env::var_os("AETHYME_TEST_REAL_JJ") {
        let real = std::fs::canonicalize(&real)
            .unwrap_or_else(|error| panic!("AETHYME_TEST_REAL_JJ {real:?}: {error}"));
        let bin = tempfile::tempdir().unwrap().keep();
        std::os::unix::fs::symlink(&real, bin.join("jj")).unwrap();
        let mut dirs = vec![bin];
        dirs.extend(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        ));
        // SAFETY: only adds a directory in front of the existing PATH
        // entries, as `session_freshen`'s real-JJ test does.
        unsafe { std::env::set_var("PATH", std::env::join_paths(dirs).unwrap()) };
    }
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

#[cfg(unix)]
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

#[cfg(unix)]
fn age_store(repo: &Path) {
    for kind in ["operations", "views"] {
        for entry in std::fs::read_dir(repo.join("op_store").join(kind)).unwrap() {
            age(&entry.unwrap().path(), OLD);
        }
    }
}

/// A real colocated repository with a second workspace: the trim abandons,
/// remaps every workspace, the broker's registrar included, prunes once the
/// abandon is old enough, and JJ still works in all of them afterwards.
#[cfg(unix)]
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
    std::fs::write(main.join(".gitignore"), "/.aethyme/\n").unwrap();
    // Under the workspace lock, as a start makes it.
    let wait = crate::jj_workspace_lock::Patience::Total(Duration::from_secs(10));
    let lock = crate::jj_workspace_lock::acquire(&main, "a test", wait).unwrap();
    let registrar = crate::jj_registrar::ensure(&main).unwrap();
    drop(lock);
    jj(&main, &config, &["new", "-m", "last"]);
    let repo = main.join(".jj/repo");
    age_store(&repo);
    // The operations were just made and other tests may run `jj`: the
    // quiet period and process guards have their own tests.
    let mut settings = Settings::new(5, Mode::Apply);
    settings.guard = OPEN_GUARD;
    let pass = || run_pass(&main, &settings, Instant::now() + Duration::from_secs(60));

    let first = pass();
    assert_eq!(first.rule.skipped, None, "{first:?}");
    assert_eq!(first.abandon.as_deref(), Some("abandoned"), "{first:?}");
    assert!(first.operations_abandoned >= 5, "{first:?}");
    assert_eq!(
        (
            first.workspaces,
            first.workspaces_remapped,
            first.workspaces_unmapped
        ),
        (3, 3, 0),
        "{first:?}"
    );
    assert_eq!(first.rule.removed, 0, "the abandoning pass deletes nothing");
    // The broker's JJ workspace lock is held only around the abandon.
    assert!(
        first.lock_held_ms > 0 && first.lock_held_ms < ABANDON_LIMIT.as_millis() as u64,
        "{first:?}"
    );
    eprintln!(
        "real JJ: {} operations abandoned, broker lock held {} ms",
        first.operations_abandoned, first.lock_held_ms
    );
    // JJ works in both workspaces right after the remap.
    jj(&second, &config, &["st"]);
    jj(&main, &config, &["st"]);

    let marker = main.join(".aethyme/run").join(ABANDON_MARKER);
    write_marker(&marker, SystemTime::now() - OLD).unwrap();
    age_store(&repo);
    let second_pass = pass();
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

    // The trimmed registrar still registers and forgets workspaces: it is
    // the same one, not a replacement made after JJ refused it.
    let checkout = registrar.join(".jj/working_copy/checkout");
    let made = std::fs::metadata(registrar.join(".jj/repo")).unwrap();
    assert!(checkout.is_file());
    let head = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(&main)
        .output()
        .unwrap();
    let head = String::from_utf8(head.stdout).unwrap();
    let later = base.join("later");
    let backend = crate::vcs::VcsBackend::JjColocated;
    backend
        .add_workspace(&main, "later", &later, head.trim())
        .unwrap();
    assert!(later.join(".git").exists());
    backend.forget_workspace(&main, "later").unwrap();
    let kept = std::fs::metadata(registrar.join(".jj/repo")).unwrap();
    assert_eq!(kept.modified().unwrap(), made.modified().unwrap());
    jj(&second, &config, &["st"]);
}

/// Measurement only: a dry run against an existing repository, changing
/// nothing (no lock, no abandon, no remap, no unlink).
/// `AETHYME_JJ_OP_TRIM_DRY_RUN_REPO` names its root;
/// `AETHYME_JJ_OP_TRIM_KEEP` overrides the keep count.
#[test]
#[ignore = "measurement against a real repository; set AETHYME_JJ_OP_TRIM_DRY_RUN_REPO"]
fn dry_run_measurement() {
    let Some(root) = std::env::var_os("AETHYME_JJ_OP_TRIM_DRY_RUN_REPO") else {
        eprintln!("skipped: AETHYME_JJ_OP_TRIM_DRY_RUN_REPO is not set");
        return;
    };
    let root = PathBuf::from(root);
    let keep = std::env::var("AETHYME_JJ_OP_TRIM_KEEP")
        .ok()
        .and_then(|text| text.parse().ok())
        .unwrap_or(DEFAULT_KEEP);
    let started = Instant::now();
    let summary = trim(
        &Paths {
            repo: &root.join(".jj/repo"),
            marker: &root.join(".aethyme/run").join(ABANDON_MARKER),
        },
        &Settings::new(keep, Mode::DryRun),
        SystemTime::now(),
        Instant::now() + Duration::from_secs(600),
        &mut Hooks {
            abandon: &mut |_, _, _| panic!("a dry run never abandons"),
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
