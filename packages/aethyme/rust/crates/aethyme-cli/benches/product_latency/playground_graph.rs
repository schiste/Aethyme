//! Graph preparation and the Explore request the benchmarks time.

use super::*;

impl Playground {
    pub(crate) fn prepare_graph(&self, aethyme: &Path) {
        self.command(
            aethyme,
            &self.aethyme_args(&[
                "deploy",
                "--with-graph",
                "--graph-repository",
                "playground/performance",
            ]),
        );
        self.git(&["add", "-A"]);
        self.git(&["commit", "-qm", "chore(benchmark): enroll Playground"]);

        let plan = self.command(
            aethyme,
            &self.aethyme_args(&["graph", "refresh", "plan", "--json"]),
        );
        let plan: serde_json::Value =
            serde_json::from_slice(&plan.stdout).expect("graph refresh plan JSON");
        let confirmation = plan["plan_sha256"]
            .as_str()
            .expect("graph refresh plan digest");
        self.command(
            aethyme,
            &self.aethyme_args(&[
                "graph",
                "refresh",
                "execute",
                "--confirm",
                confirmation,
                "--json",
            ]),
        );
        self.git(&["add", "--", ".aethyme/graph"]);
        self.git(&["commit", "-qm", "chore(benchmark): commit graph snapshot"]);
        self.command(
            aethyme,
            &self.aethyme_args(&["graph", "materialize", "--json"]),
        );
    }

    pub(crate) fn explore(&self, aethyme: &Path) -> Output {
        self.command(
            aethyme,
            &self.aethyme_args(&[
                "explore",
                "--request",
                "locate the primary application entrypoint",
                "--format",
                "answer-json",
                "--show-observability",
                "--depth",
                "0",
            ]),
        )
    }
}
