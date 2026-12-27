//! An isolated repository and HOME the benchmarked binaries run in.

use super::*;

impl Playground {
    pub(crate) fn new(fixture: &Path) -> Self {
        let temp = tempfile::tempdir().expect("create isolated Playground");
        let root = temp.path().join("repo");
        let home = temp.path().join("home");
        fs::create_dir_all(&root).expect("create Playground repository");
        fs::create_dir_all(&home).expect("create isolated HOME");
        copy_tree(fixture, &root);
        let playground = Self {
            _temp: temp,
            root,
            home,
        };
        playground.git(&["init", "-q", "-b", "main"]);
        playground.git(&["add", "-A"]);
        playground.git(&["commit", "-qm", "chore(benchmark): seed fixed Playground"]);
        playground
    }

    pub(crate) fn git(&self, args: &[&str]) -> Output {
        let output = Command::new("git")
            .current_dir(&self.root)
            .args(args)
            .env("HOME", &self.home)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_AUTHOR_NAME", "Aethyme benchmark")
            .env("GIT_AUTHOR_EMAIL", "benchmark@example.invalid")
            .env("GIT_COMMITTER_NAME", "Aethyme benchmark")
            .env("GIT_COMMITTER_EMAIL", "benchmark@example.invalid")
            .output()
            .expect("spawn git");
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        output
    }

    pub(crate) fn command(&self, binary: &Path, args: &[OsString]) -> Output {
        let output = Command::new(binary)
            .args(args)
            .env("HOME", &self.home)
            .env("AETHYME_HOST_CACHE_DIR", self.home.join("host-cache"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap_or_else(|error| panic!("spawn {}: {error}", binary.display()));
        assert!(
            output.status.success(),
            "{} {args:?} failed: {}",
            binary.display(),
            String::from_utf8_lossy(&output.stderr)
        );
        output
    }

    pub(crate) fn aethyme_args(&self, command: &[&str]) -> Vec<OsString> {
        let mut args = command.iter().map(OsString::from).collect::<Vec<_>>();
        args.push("--repo".into());
        args.push(self.root.as_os_str().to_owned());
        args
    }
}
