//! Drafting preparation steps from the repository's manifests.

use super::*;

fn prepare_draft_parts(main_root: &Path) -> Option<PrepareDraftParts> {
    let mut runtimes = String::new();
    let mut steps = String::new();
    let mut guidance: Vec<&'static str> = Vec::new();
    let mut worktree_volume_shared_cache = false;

    // Node. `npm install` is deliberately not a draft: it rewrites the
    // lockfile, and a tracked lockfile rewrite is a tracked-file mutation
    // that the worktree guard refuses without an explicit lease. `npm ci` is
    // the only reproducible npm install, and it requires a committed lock.
    if main_root.join("package.json").exists() {
        runtimes.push_str("\n[[runtimes]]\nname = \"node\"\ncommand = [\"node\", \"--version\"]\n");
        match node_runner(main_root) {
            NodeRunner::Pnpm => {
                worktree_volume_shared_cache = true;
                steps.push_str(&node_step(
                    r#"["sh", "-c", "pnpm install --frozen-lockfile --store-dir \"$AETHYME_PREPARE_CACHE_DIR/pnpm-store\""]"#,
                    r#"["sh", "-c", "pnpm install --offline --frozen-lockfile --store-dir \"$AETHYME_PREPARE_CACHE_DIR/pnpm-store\""]"#,
                    r#"["package.json", "pnpm-lock.yaml"]"#,
                    "repository_shared",
                    "pnpm can share package content through hard links when the store and \
                     worktrees use the same filesystem and the installation mode permits it. \
                     The generated step uses a broker-managed store on the selected worktree \
                     filesystem; node_modules remains a per-worktree output. \
                     `repository_shared` alone does not guarantee deduplication. \
                     pnpm's dev server accepts an ephemeral port with --port 0 and prints \
                     the bound one; prefer that over a fixed PORT in a gate.",
                ));
            }
            NodeRunner::Yarn => {
                steps.push_str(&node_step(
                    r#"["yarn", "install", "--frozen-lockfile"]"#,
                    r#"["yarn", "install", "--offline", "--frozen-lockfile"]"#,
                    r#"["package.json", "yarn.lock"]"#,
                    "worktree_local",
                    "Yarn Berry spells the same guarantee --immutable; adjust if this repo uses it.",
                ));
            }
            NodeRunner::Npm if main_root.join("package-lock.json").exists() => {
                steps.push_str(&node_step(
                    r#"["npm", "ci"]"#,
                    r#"["npm", "ci", "--offline"]"#,
                    r#"["package.json", "package-lock.json"]"#,
                    "worktree_local",
                    "npm installs packages into each worktree. A shared download cache does \
                     not remove those copies. pnpm can share package content when its store \
                     and worktrees use the same filesystem and its installation mode permits \
                     hard links; repository_shared alone does not guarantee deduplication.",
                ));
            }
            NodeRunner::Npm => guidance.push(
                "npm: no package-lock.json found, so no step was drafted. `npm install` \
                 rewrites the lockfile, which is a tracked-file mutation the worktree guard \
                 refuses. Commit package-lock.json and re-run the draft, or adopt pnpm.",
            ),
        }
    }

    // uv. `uv sync` writes a project `.venv/` in-tree, so the output is
    // checkable. Poetry is excluded on purpose: it places the environment in a
    // platform-specific cache path unless `virtualenvs.in-project` is set, so
    // declaring `.venv/` as its output would report `failed` forever.
    if main_root.join("uv.lock").exists() {
        if main_root.join("pyproject.toml").exists() {
            runtimes.push_str("\n[[runtimes]]\nname = \"uv\"\ncommand = [\"uv\", \"--version\"]\n");
            steps.push_str(
                "\n[[steps]]\n\
                 # uv writes a project-local .venv/. To download each artifact once\n\
                 # across worktrees, set cache = \"repository_shared\" and pass the\n\
                 # exported store: [\"sh\", \"-c\", \"uv sync --frozen --cache-dir \\\"$AETHYME_PREPARE_CACHE_DIR\\\"\"].\n\
                 name = \"python-dependencies\"\n\
                 command = [\"uv\", \"sync\", \"--frozen\"]\n\
                 offline_command = [\"uv\", \"sync\", \"--frozen\", \"--offline\"]\n\
                 inputs = [\"pyproject.toml\", \"uv.lock\"]\n\
                 outputs = [\".venv/\"]\n\
                 cache = \"worktree_local\"\n\
                 required_for_hooks = true\n",
            );
        } else {
            guidance.push(
                "uv: uv.lock found without a pyproject.toml, so no step was drafted; \
                 `uv sync` needs both.",
            );
        }
    } else if main_root.join("poetry.lock").exists() {
        guidance.push(
            "poetry: no step was drafted. `poetry install` places the environment outside \
             the worktree unless `virtualenvs.in-project` is true, so a declared in-tree \
             output would never appear. Set that option, or migrate to uv.",
        );
    } else if main_root.join("requirements.txt").exists() {
        guidance.push(
            "pip: no step was drafted. Installing into the interpreter writes nothing into \
             the worktree, so there is no output `prepare` can check. Declare the \
             environment explicitly (uv sync) or create a venv with declared outputs.",
        );
    }

    if manifest_exists(main_root, &["Cargo.toml", "rust/Cargo.toml"]) {
        guidance.push(
            "cargo: no step is needed. `cargo fetch` populates the shared ~/.cargo registry \
             and writes nothing into the worktree, so a bare checkout already satisfies \
             its gates. Use a [gate.managed_cache] entry for compiled output instead.",
        );
    }
    if manifest_exists(main_root, &["go.mod"]) {
        guidance.push(
            "go: no step is needed. `go mod download` populates the shared module cache and \
             writes nothing into the worktree, so a bare checkout already satisfies its \
             gates.",
        );
    }

    if steps.is_empty() && guidance.is_empty() {
        return None;
    }
    Some(PrepareDraftParts {
        runtimes,
        steps,
        guidance: guidance.into_iter().map(str::to_string).collect(),
        worktree_volume_shared_cache,
    })
}

/// The draftable `.aethyme/prepare.toml`, or `None` when this repository has
/// no step worth declaring.
///
/// The draft is parsed by the real configuration reader before it is returned,
/// so `init` cannot emit a file that `prepare` would reject. The reader is the
/// only authority on what is valid; this module only decides what is worth
/// declaring. See [`prepare_guidance`] for the explanation when no step is
/// emitted but the repository was recognized.
pub fn draft_prepare_config(main_root: &Path) -> Option<String> {
    let parts = prepare_draft_parts(main_root)?;
    // No steps means no writable configuration: the reader rejects an empty
    // step list, so a guidance-only repository gets a check detail instead of
    // a file it could never use.
    if parts.steps.is_empty() {
        return None;
    }

    let mut draft = String::from(
        "# Draft generated by `aethyme init` from this repo's manifests.\n\
         # REVIEW EVERY STEP: commands, inputs, outputs, and cache policy are guesses.\n\
         #\n\
         # A step is only valid when its command deterministically creates every\n\
         # declared output — `prepare` records `failed` for outputs that never appear.\n\
         #\n\
         # cache = \"worktree_local\"    each worktree installs its own copy.\n\
         # cache = \"repository_shared\" exports AETHYME_PREPARE_CACHE_DIR and serializes\n\
         #                            writers through broker state. The command must use\n\
         #                            that path as its package-manager store. Its root can\n\
         #                            be on the host filesystem or selected worktree volume;\n\
         #                            this pnpm draft selects the latter for same-filesystem\n\
         #                            package imports. Worktree outputs can still allocate a\n\
         #                            separate copy per session.\n\
         #                            Sharing a cache is not a storage quota.\n\
         #\n\
         # The store is keyed by preparation digest, so a repository whose lockfile\n\
         # changes between branches grows one directory per distinct input set. max_bytes\n\
         # defaults to 8 GiB and is a pre-run rotation threshold, not a write quota: a\n\
         # running install can exceed it, and worktree outputs are separate.\n\
         #\n\
         # Nesting: this draft reads the repository root only. A manifest in a\n\
         # subdirectory needs its own step with repository-relative paths.\n\
         \n\
         schema_version = 1\n",
    );
    draft.push_str(&parts.runtimes);
    draft.push_str(&parts.steps);
    for note in &parts.guidance {
        draft.push('\n');
        draft.push_str("# ");
        draft.push_str(note);
        draft.push('\n');
    }
    if parts.worktree_volume_shared_cache {
        draft.push_str("\n[shared_cache]\nroot = \"worktree_volume\"\n");
    }

    if crate::preparation::parse_config(&draft).is_err() {
        return None;
    }
    Some(draft)
}

/// Why no step was drafted, for a repository that was recognized but needs no
/// per-worktree install.
///
/// Without this the reasoning is lost: a Rust or Go customer is told only
/// that nothing was written, and cannot tell "correct, nothing to do" from
/// "the detector did not understand my repository".
pub fn prepare_guidance(main_root: &Path) -> Vec<String> {
    prepare_draft_parts(main_root)
        .map(|parts| parts.guidance)
        .unwrap_or_default()
}
