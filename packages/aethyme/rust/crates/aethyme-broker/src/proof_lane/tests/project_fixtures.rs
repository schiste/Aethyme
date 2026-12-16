//! Shared fixtures of the flight and cert project tests: a Git repository
//! with the fake project adapter, a configured lane, and the persistent
//! workdir's paths.

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use super::repo_with;
use crate::proof_lane::config::ProofConfig;
use crate::proof_lane::{ProjectAction, ProjectLane, ProjectRequest};
use crate::proof_lane::{ProjectLaneConfig, ProjectSpec};

pub(super) const FAKE_PROJECT_ADAPTER: &str =
    include_str!("../../../tests/fixtures/proof/fake-project-adapter.sh");

pub(super) struct Fixture {
    /// Keeps the repository alive for the test.
    _dir: tempfile::TempDir,
    pub(super) root: PathBuf,
    pub(super) config: ProofConfig,
    /// The skill directory the flight lane is configured with: a built
    /// `semantics/.lake` the broker digests around every session.
    pub(super) skill: PathBuf,
    _skill_dir: tempfile::TempDir,
}

impl Fixture {
    /// A repository with a source tree and an enabled `parser` project on
    /// both lanes, run by the fake adapter.
    pub(super) fn new() -> Self {
        let (dir, _) = repo_with(&[
            ("src/parser/a.c", "int a;\n"),
            ("src/other.c", "int o;\n"),
            ("README.md", "hello\n"),
        ]);
        let root = dir.path().canonicalize().unwrap();
        let adapter = root.join("fake-project-adapter.sh");
        std::fs::write(&adapter, FAKE_PROJECT_ADAPTER).unwrap();
        std::fs::set_permissions(&adapter, std::fs::Permissions::from_mode(0o755)).unwrap();
        let skill_dir = tempfile::tempdir().unwrap();
        let skill = skill_dir.path().canonicalize().unwrap();
        write(&skill.join("semantics/Core/Interp.lean"), "def x := 1\n");
        write(&skill.join("semantics/.lake/build/Core.olean"), "olean\n");
        write(&skill.join("semantics/.lake/build/Core.trace"), "trace\n");
        let lane = |semantics: bool| ProjectLaneConfig {
            enabled: true,
            adapter: Some("fake-project-adapter.sh".into()),
            allow_semantics_extension: semantics,
            project: vec![ProjectSpec {
                name: "parser".into(),
                paths: vec!["src/parser/**".into()],
            }],
            ..ProjectLaneConfig::default()
        };
        let mut config = ProofConfig {
            flight: lane(false),
            cert: lane(false),
            ..ProofConfig::default()
        };
        config.flight.skill_dir = Some(skill.display().to_string());
        // The broker's build: idempotent, as a built semantics is (the clean
        // path deletes `.lake` and this restores it).
        config.flight.semantics_build = Some(vec![
            "sh".into(),
            "-c".into(),
            "mkdir -p .lake/build && printf olean > .lake/build/Core.olean && printf trace > .lake/build/Core.trace".into(),
        ]);
        for lane in [&mut config.flight, &mut config.cert] {
            lane.budget.max_wall_seconds_per_session = 20;
            lane.budget.max_sessions_per_day = 50;
        }
        Self {
            _dir: dir,
            root,
            config,
            skill,
            _skill_dir: skill_dir,
        }
    }

    pub(super) fn workdir(&self, lane: ProjectLane) -> PathBuf {
        self.root
            .join(".aethyme/proof-projects")
            .join(lane.as_str())
            .join("parser")
    }

    /// The lane's state directory in the workdir, created.
    pub(super) fn state(&self, lane: ProjectLane) -> PathBuf {
        let state = self.workdir(lane).join(lane.state_dir());
        std::fs::create_dir_all(&state).unwrap();
        state
    }

    /// Tell the fake adapter what to do in the next session.
    pub(super) fn mode(&self, lane: ProjectLane, mode: &str) {
        self.state(lane);
        let file = self.workdir(lane).join(".code-proof/fake-mode");
        std::fs::write(file, mode).unwrap();
    }

    pub(super) fn invocations(&self, lane: ProjectLane) -> usize {
        std::fs::read_to_string(self.workdir(lane).join(".code-proof/fake-invocations"))
            .map_or(0, |text| text.lines().count())
    }

    pub(super) fn request(&self, lane: ProjectLane, action: ProjectAction) -> ProjectRequest {
        ProjectRequest {
            main_root: self.root.clone(),
            checkout: self.root.clone(),
            lane,
            name: "parser".into(),
            action,
            head: None,
        }
    }
}

pub(super) fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}
