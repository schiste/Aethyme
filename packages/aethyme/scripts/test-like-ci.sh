#!/usr/bin/env bash
# Prefer a bounded local run; --full keeps the CI coverage and profile.
#
# Usage, from anywhere in the checkout:
#
#     packages/aethyme/scripts/test-like-ci.sh
#         # changed crates, with bounded local resource defaults
#     packages/aethyme/scripts/test-like-ci.sh --full
#         # full workspace, with the CI profile
#     packages/aethyme/scripts/test-like-ci.sh --package aethyme-broker --lib
#         # one crate's library unit tests, without a workspace-bin prebuild
#     packages/aethyme/scripts/test-like-ci.sh --base origin/main -- -E 'test(lease)'
#     packages/aethyme/scripts/test-like-ci.sh --archive "$RUNNER_TEMP/tests.tar.zst"
#         # CI build job: compile the full workspace suite once into an archive
#     packages/aethyme/scripts/test-like-ci.sh --from-archive FILE --partition hash:1/6
#         # CI shard job: run one partition of that archive, with the CI profile
#     packages/aethyme/scripts/test-like-ci.sh --from-archive FILE --partition balanced:1/10
#         # the same, with shards packed by measured duration (nextest-shard.sh);
#         # a test missing from rust/.config/test-weights.tsv is still run
#     packages/aethyme/scripts/test-like-ci.sh --from-archive FILE --partition hash:1/6 --selection EXPR
#         # the same, limited to a nextest filterset; a partition the filter
#         # leaves empty passes, since the selection is split across shards
#     packages/aethyme/scripts/test-like-ci.sh --base aethyme/integration --print-selection
#         # print what --changed would test and exit: a nextest filterset,
#         # `workspace`, or `none`; the broker's cargo-test gate runs on it
#
# Every run except --print-selection holds host build capacity through
# with-host-capacity.sh (3 units, 2 for --package/--lib), waiting up to 30m.
#
# --changed (the default) selects affected crates and their reverse
# dependencies. Repository-wide inputs that affect every suite fall back to
# full workspace coverage while keeping the bounded local profile.
# Arguments after -- are passed to nextest; package and target selectors must
# appear before -- so the script can choose the right build path.
#
# A local run in a linked worktree with no target directory first clones one
# from the seed an earlier session published for the same Cargo.lock, and a
# passing local run publishes that seed when none exists yet
# (rust-target-seed.sh; AETHYME_RUST_TARGET_SEED_DIR=off disables it).
#
# Local defaults use one Cargo build job, two nextest test workers, no retries,
# fail-fast, and failure output at the end. Explicitly pass --full for the CI
# profile, including CI retries and full-suite behavior. The local job count
# can be overridden with CARGO_BUILD_JOBS; nextest options after -- can
# explicitly override worker/retry settings.
#
# --archive and --from-archive split --full across machines: one job compiles
# every test binary (and, through Cargo's integration-test rule, every product
# binary the tests run) into a nextest archive, and each shard job extracts it
# over its own checkout of the same tree and runs one --partition of the suite.
# Extraction targets the workspace root, so the binaries land at the
# target/debug paths `env!("CARGO_BIN_EXE_*")` and aethyme-testkit expect.
set -euo pipefail

original_args=("$@")
coverage=changed
coverage_explicit=0
base=origin/main
base_explicit=0
package=""
library=0
archive_out=""
archive_in=""
partition=""
print_selection=0
selection_expr=""
extra=()
while [ $# -gt 0 ]; do
    case "$1" in
        --full|--changed)
            requested="${1#--}"
            if [ "$coverage_explicit" -eq 1 ] && [ "$coverage" != "$requested" ]; then
                echo "error: --full and --changed cannot be combined" >&2
                exit 2
            fi
            coverage="$requested"
            coverage_explicit=1
            shift ;;
        --base)
            base="${2:?--base needs a ref}"
            base_explicit=1
            shift 2 ;;
        --package)
            if [ -n "$package" ]; then
                echo "error: pass --package only once" >&2
                exit 2
            fi
            package="${2:?--package needs a name}"
            shift 2 ;;
        --lib)
            library=1
            shift ;;
        --archive)
            archive_out="${2:?--archive needs a file}"
            shift 2 ;;
        --from-archive)
            archive_in="${2:?--from-archive needs a file}"
            shift 2 ;;
        --partition)
            partition="${2:?--partition needs a spec such as hash:1/6}"
            shift 2 ;;
        --print-selection)
            print_selection=1
            shift ;;
        --selection)
            selection_expr="${2:?--selection needs a nextest filterset}"
            shift 2 ;;
        -h|--help)
            awk 'NR == 1 { next } /^#/ { sub(/^# ?/, ""); print; next } { exit }' "$0"
            exit 0 ;;
        --)
            shift
            extra=("$@")
            break ;;
        *)
            echo "error: unknown option $1 (nextest options go after --)" >&2
            exit 2 ;;
    esac
done

if [ "$print_selection" -eq 1 ]; then
    if [ "$coverage" != changed ] || [ -n "$archive_out" ] || [ -n "$archive_in" ] || [ -n "$partition" ] || [ -n "$package" ] || [ "$library" -eq 1 ] || [ -n "$selection_expr" ] || [ "${#extra[@]}" -gt 0 ]; then
        echo "error: --print-selection only reports changed-path selection; pass at most --base" >&2
        exit 2
    fi
fi

if [ -n "$archive_out" ] || [ -n "$archive_in" ]; then
    if [ -n "$archive_out" ] && [ -n "$archive_in" ]; then
        echo "error: --archive and --from-archive cannot be combined" >&2
        exit 2
    fi
    if [ "$coverage_explicit" -eq 1 ] || [ "$base_explicit" -eq 1 ] || [ -n "$package" ] || [ "$library" -eq 1 ]; then
        echo "error: archive modes always cover the full workspace; drop --full, --changed, --base, --package and --lib" >&2
        exit 2
    fi
    if [ -n "$archive_out" ] && { [ -n "$partition" ] || [ -n "$selection_expr" ] || [ "${#extra[@]}" -gt 0 ]; }; then
        echo "error: --archive only builds; pass --partition, --selection and nextest options to --from-archive" >&2
        exit 2
    fi
    if [ -n "$archive_out" ]; then coverage=archive; else coverage=from-archive; fi
elif [ -n "$selection_expr" ]; then
    echo "error: --selection only applies to --from-archive" >&2
    exit 2
elif [ -n "$partition" ]; then
    echo "error: --partition only applies to --from-archive" >&2
    exit 2
elif [ -n "$package" ] || [ "$library" -eq 1 ]; then
    if [ -z "$package" ] || [ "$library" -ne 1 ]; then
        echo "error: focused runs require both --package NAME and --lib" >&2
        exit 2
    fi
    if [ "$coverage_explicit" -eq 1 ] || [ "$base_explicit" -eq 1 ]; then
        echo "error: focused --package/--lib cannot be combined with --full, --changed, or --base" >&2
        exit 2
    fi
    coverage=focused
elif [ "$coverage" = full ] && [ "$base_explicit" -eq 1 ]; then
    echo "error: --base only applies to changed-path selection" >&2
    exit 2
fi

# Keep test selection explicit so a focused request cannot accidentally
# trigger the workspace-bin build path. Zero selected tests remain a failure.
for arg in "${extra[@]+"${extra[@]}"}"; do
    case "$arg" in
        -p|-p?*|--package|--package=*|--workspace|--all|--exclude|--exclude=*|--lib|--bin|--bin=*|--bins|--test|--test=*|--tests|--example|--example=*|--examples|--all-targets)
            echo "error: package/target selectors must appear before --" >&2
            exit 2 ;;
        --no-tests|--no-tests=*)
            echo "error: zero selected tests must remain a failure" >&2
            exit 2 ;;
    esac
done

# Hold host build capacity for the whole run, so concurrent agents queue
# instead of stacking builds. The wrapper runs the command directly in CI, in
# a broker gate, or inside an existing grant.
if [ "$print_selection" -eq 0 ] && [ -z "${AETHYME_TEST_LIKE_CI_CAPACITY:-}" ]; then
    units=3
    [ "$coverage" != focused ] || units=2
    AETHYME_TEST_LIKE_CI_CAPACITY=1 exec "$(dirname -- "$0")/with-host-capacity.sh" --units "$units" -- \
        bash "$0" "${original_args[@]+"${original_args[@]}"}"
fi

# Rust and tempfile helpers compare paths literally. Normalize the effective
# inherited temp root so symlinked aliases (for example /var vs /private/var)
# agree with filesystem canonicalization on macOS.
effective_tmpdir="${TMPDIR:-/tmp}"
if [ ! -d "$effective_tmpdir" ]; then
    echo "error: TMPDIR must name an existing directory" >&2
    exit 2
fi
if ! canonical_tmpdir="$(CDPATH= cd -P -- "$effective_tmpdir" 2>/dev/null && pwd -P)"; then
    echo "error: TMPDIR could not be resolved to a canonical directory" >&2
    exit 2
fi
export TMPDIR="$canonical_tmpdir"

root="$(git rev-parse --show-toplevel)"
rust="$root/packages/aethyme/rust"
[ "$print_selection" -eq 1 ] || command -v cargo-nextest >/dev/null 2>&1 || {
    echo "error: cargo-nextest is not installed; run: cargo install --locked cargo-nextest" >&2
    exit 2
}

export CARGO_NET_RETRY="${CARGO_NET_RETRY:-10}"

# A CI runner has no agent process above the tests and no git identity. A
# workstation usually has both, which hid real failures (#574, #576): a test
# that commits without setting an author, or output that names the live agent.
# On a workstation, reproduce the runner: no agent ancestor, no inherited
# broker placement, no system or global git config, and git refuses to
# invent an identity. The user's global excludes file is kept so files
# ignored only there (editor and agent state) do not show up as untracked in
# fixture checks.
if [ "${CI:-}" != "true" ]; then
    export AETHYME_AGENT_PID=0
    unset AETHYME_WORKTREE_ROOT AETHYME_HOST_STATE_DIR XDG_STATE_HOME
    unset GIT_AUTHOR_NAME GIT_AUTHOR_EMAIL GIT_COMMITTER_NAME GIT_COMMITTER_EMAIL EMAIL
    excludes="$(git config --global --path core.excludesFile 2>/dev/null || true)"
    isolated="$(mktemp "${TMPDIR:-/tmp}/aethyme-ci-gitconfig.XXXXXX")"
    trap 'rm -f "$isolated"' EXIT
    if [ -n "$excludes" ]; then
        git config --file "$isolated" core.excludesFile "$excludes"
    fi
    export GIT_CONFIG_GLOBAL="$isolated"
    export GIT_CONFIG_NOSYSTEM=1
    export GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=user.useConfigOnly GIT_CONFIG_VALUE_0=true
fi

filter=()
if [ "$coverage" = changed ]; then
    merge_base="$(git -C "$root" merge-base HEAD "$base" 2>/dev/null)" || {
        echo "error: no merge base between HEAD and $base; fetch it or pass --full" >&2
        exit 2
    }
    changed="$(
        {
            git -C "$root" diff --name-only "$merge_base"
            git -C "$root" ls-files --others --exclude-standard
        } | sort -u
    )"
    if [ -z "$changed" ]; then
        if [ "$print_selection" -eq 1 ]; then
            echo none
            exit 0
        fi
        echo "No changes since $base; nothing to test. Use --full to run the workspace."
        exit 0
    fi
    expr=""
    while IFS= read -r path; do
        case "$path" in
            packages/aethyme/rust/crates/*/*)
                crate="${path#packages/aethyme/rust/crates/}"
                crate="${crate%%/*}"
                term="rdeps($crate)"
                ;;
            packages/aethyme/rust/*|Cargo.toml|Cargo.lock|.cargo/*|rust-toolchain.toml|.github/workflows/*)
                coverage=workspace
                break
                ;;
            *)
                # Docs, scripts and repository files are read by the testkit
                # and CLI suites (docs hygiene, spelling, deployed files), and
                # by the broker suites that assert over the live repository:
                # gate_policy (gates.toml, install.sh, scripts/pilot-*.jq),
                # and in the `it` binary certify_scaffold, config_formats and
                # review_routing (.aethyme/) and plugin_floor (plugins/).
                # COUPLING: a new broker test reading a file outside its crate
                # belongs in this list. Missing it narrows only this local run:
                # the pull-request CI job always runs the full workspace.
                term="package(aethyme-testkit) | package(aethyme-cli) | binary_id(aethyme-broker::gate_policy) | (binary_id(aethyme-broker::it) & test(/^(certify_scaffold|config_formats|plugin_floor|review_routing)::/))"
                ;;
        esac
        case " | $expr | " in
            *" | $term | "*) ;;
            *) expr="${expr:+$expr | }$term" ;;
        esac
    done <<<"$changed"
    if [ "$print_selection" -eq 1 ]; then
        if [ "$coverage" = changed ]; then echo "$expr"; else echo workspace; fi
        exit 0
    fi
    if [ "$coverage" = changed ]; then
        filter=(-E "$expr")
        echo "Testing what changed since $base: $expr"
    else
        echo "A repository-wide input changed; running workspace coverage with the bounded local profile."
    fi
fi

# `--partition balanced:K/N`: list the archive's tests, pack them into N shards
# of near-equal measured duration (nextest-shard.sh over rust/.config/
# test-weights.tsv) and select shard K through a nextest tool config. Sets
# balanced_expected to the number of tests the shard must run. Returns nonzero
# when it cannot, and the caller falls back to hash partitioning.
balanced_expected=""
balanced_setup() {
    local spec="${1#balanced:}" dir="$2" archive="$3" workspace="$4" t0
    local shard="${spec%/*}" count="${spec#*/}"
    command -v jq >/dev/null 2>&1 || { echo "error: jq is required for balanced partitions" >&2; return 1; }
    t0=$(date +%s)
    (cd "$workspace" && cargo nextest list --archive-file "$archive" --extract-to "$workspace" --extract-overwrite --workspace-remap "$workspace" --message-format json) \
        | jq -r '."rust-suites" | to_entries[] | .key as $b | .value.testcases | to_entries[]
                 | select((.value.ignored | not) and .value."filter-match".status == "matches") | [$b, .key] | @tsv' \
        >"$dir/list.tsv" || return 1
    "$(dirname -- "$0")/nextest-shard.sh" --weights "$workspace/.config/test-weights.tsv" --list "$dir/list.tsv" \
        --shard "$shard" --count "$count" --config "$dir/shard.toml" >"$dir/shard.out" || return 1
    balanced_expected="$(sed -n 's/^count=//p' "$dir/shard.out")"
    echo "Balanced shard $shard/$count: $balanced_expected of $(wc -l <"$dir/list.tsv" | tr -d ' ') tests, $(sed -n 's/^load=//p' "$dir/shard.out")s predicted (list and pack $(( $(date +%s) - t0 ))s)"
}

cd "$rust"
started=$(date +%s)
selection=()
test_command=()
if [ "$coverage" = archive ]; then
    # `--timings` records where the compile time goes (target/cargo-timings).
    status=0
    cargo nextest archive --locked --workspace --archive-file "$archive_out" --timings || status=$?
    elapsed=$(( $(date +%s) - started ))
    printf '\nWall time: %dm%02ds (archive build)\n' $((elapsed / 60)) $((elapsed % 60))
    exit "$status"
elif [ "$coverage" = full ] || [ "$coverage" = from-archive ]; then
    # Product binaries come from the same build as the tests: Cargo builds a
    # package's binaries whenever one of its integration tests is selected,
    # and every package with a binary has integration tests. A separate
    # `cargo build --bins` resolved features without dev-dependencies, so the
    # test build compiled every workspace library a second time.
    export AETHYME_TESTKIT_PREBUILT_BINS=1
    if [ "$coverage" = full ]; then
        test_command=(cargo nextest run --locked --workspace --profile ci --no-tests fail)
    else
        # An archive run resolves and builds nothing, so nextest refuses --locked.
        if [ -n "$selection_expr" ]; then
            test_command=(cargo nextest run --archive-file "$archive_in" --extract-to "$rust" --extract-overwrite --workspace-remap "$rust" --profile ci --no-tests warn -E "$selection_expr")
        else
            test_command=(cargo nextest run --archive-file "$archive_in" --extract-to "$rust" --extract-overwrite --workspace-remap "$rust" --profile ci --no-tests fail)
        fi
        case "$partition" in
            "") ;;
            balanced:*)
                balanced_dir="$(mktemp -d "${TMPDIR:-/tmp}/aethyme-shard.XXXXXX")"
                balanced_setup "$partition" "$balanced_dir" "$archive_in" "$rust" || balanced_dir=""
                if [ -n "$balanced_dir" ]; then
                    test_command+=(--tool-config-file "tool:$balanced_dir/shard.toml")
                else
                    echo "::warning::balanced shard setup failed; falling back to hash partitioning"
                    test_command+=(--partition "hash:${partition#balanced:}")
                fi ;;
            *) test_command+=(--partition "$partition") ;;
        esac
    fi
else
    local_build_jobs="${CARGO_BUILD_JOBS:-1}"
    if ! [[ "$local_build_jobs" =~ ^[1-9][0-9]*$ ]]; then
        echo "error: CARGO_BUILD_JOBS must be a positive integer" >&2
        exit 2
    fi
    export CARGO_BUILD_JOBS="$local_build_jobs"
    # A fresh worktree starts from the third-party artifacts an earlier
    # session built for the same lockfile; see rust-target-seed.sh.
    seed_local_target=1
    "$(dirname "$rust")/scripts/rust-target-seed.sh" restore
    if [ "$coverage" = focused ]; then
        unset AETHYME_TESTKIT_PREBUILT_BINS
        selection=(-p "$package" --lib)
    else
        # The affected-crate and workspace-fallback suites may invoke the CLI.
        # Warm these binaries once, with the same bounded Cargo job count.
        export AETHYME_TESTKIT_PREBUILT_BINS=1
        cargo build --locked --workspace --bins --jobs "$local_build_jobs"
        selection=(--workspace)
    fi
    test_command=(cargo nextest run --locked "${selection[@]}" --profile local --build-jobs "$local_build_jobs" --no-tests fail)
fi

status=0
test_command+=("${filter[@]+"${filter[@]}"}" "${extra[@]+"${extra[@]}"}")
"${test_command[@]}" || status=$?
elapsed=$(( $(date +%s) - started ))
# A balanced shard selects tests by name, so prove it ran every test it was
# assigned: a name the filterset failed to match would otherwise pass silently.
if [ -n "$balanced_expected" ]; then
    junit="$rust/target/nextest/ci/junit.xml"
    if [ -f "$junit" ]; then
        ran="$(grep -c '<testcase ' "$junit" || true)"
        if [ "$ran" -lt "$balanced_expected" ]; then
            echo "error: balanced shard ran $ran tests but was assigned $balanced_expected; a test was skipped" >&2
            status=1
        else
            echo "Balanced shard ran $ran of $balanced_expected assigned tests."
        fi
    fi
fi
if [ "${seed_local_target:-0}" -eq 1 ] && [ "$status" -eq 0 ]; then
    "$(dirname "$rust")/scripts/rust-target-seed.sh" publish
fi

if { [ "$coverage" = full ] || [ "$coverage" = from-archive ]; } && [ "$status" -eq 0 ]; then
    junit="$rust/target/nextest/ci/junit.xml"
    if [ -f "$junit" ]; then
        echo
        echo "Slowest tests:"
        grep -o '<testcase [^>]*' "$junit" \
            | sed -n 's/.*name="\([^"]*\)".*classname="\([^"]*\)".*time="\([0-9.]*\)".*/\3s  \2 \1/p' \
            | sort -rn | sed -n '1,10s/^/  /p'
    fi
fi
printf '\nWall time: %dm%02ds (%s coverage)\n' $((elapsed / 60)) $((elapsed % 60)) "$coverage"
exit "$status"
