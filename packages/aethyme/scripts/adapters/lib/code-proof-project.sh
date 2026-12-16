#!/usr/bin/env bash
# The session body shared by the flight and cert adapters: one bounded
# session of a persistent code-proof project (aethyme.proof-adapter/v1,
# project lanes). Sourced after lib/code-proof-common.sh; defines functions
# only.
#
# The adapter sets CP_LANE (flight|cert), CP_MANUAL (the lane manual the
# agent follows, relative to the skill), CP_STATE_RULES (lane text for the
# prompt) and may define these hooks, each optional:
#   cp_lane_gate            run before the sandbox and preflight checks
#   cp_lane_protected_dirs  print absolute skill paths the agent must not write
#   cp_lane_digest_extra    print workdir-relative extra owner-only files
#
# A session is not a per-diff run: it resumes the project from the state in
# <repo_root>/.code-proof/<lane>/, works until the budget or until every
# remaining step is blocked on a question for the human, and ends. The
# human owns the property statements; the sandbox denies writing them.

# prompt, settings, tools and allowed are read by cp_run_agent, and CP_SCOPE,
# CP_REPORT_PATH and CP_RESULT_EXTRA by cp_write_result, both in
# lib/code-proof-common.sh: they are the caller's variables, not unused.
# shellcheck disable=SC2154,SC2034

cp_lines_to_array() { # <array name> <jq filter>: fill a bash 3.2 array
    local name="$1" line
    eval "$name=()"
    while IFS= read -r line; do
        eval "$name+=(\"\$line\")"
    done < <(jq -r "$2" "$target")
}

cp_top_level_entries() { # <dir> <skip name>: absolute children except <skip name>
    local entry
    for entry in "$1"/* "$1"/.[!.]*; do
        if [ -e "$entry" ] || [ -L "$entry" ]; then
            [ "${entry##*/}" = "$2" ] || printf '%s\n' "$entry"
        fi
    done
}

cp_project_session() {
    local lane project repo_root revision action state_dir max_tokens max_wall allow_semantics
    CP_SCOPE="$CP_LANE"
    lane="$(jq -r '.lane // empty' "$target")"
    [ "$lane" = "$CP_LANE" ] || { cp_write_result error false "target.json lane is \"$lane\", not $CP_LANE"; exit 2; }
    project="$(jq -r '.project // empty' "$target")"
    repo_root="$(jq -r '.repo_root // empty' "$target")"
    revision="$(jq -r '.revision // empty' "$target")"
    action="$(jq -r '.action // "resume"' "$target")"
    state_dir="$(jq -r '.state_dir // empty' "$target")"
    max_tokens="$(jq -r '.budget.max_tokens // empty' "$target")"
    max_wall="$(jq -r '.budget.max_wall_seconds // empty' "$target")"
    allow_semantics="$(jq -r '.allow_semantics_extension // false' "$target")"
    [ -n "$project" ] && [ -d "$repo_root" ] && [ -n "$state_dir" ] || {
        cp_write_result error false "target.json lacks project, repo_root or state_dir"
        exit 2
    }
    repo_root="$(cd "$repo_root" && pwd -P)"
    local paths owner_only owner_globs
    cp_lines_to_array paths '.paths[]?'
    cp_lines_to_array owner_only '.owner_only[]?'
    cp_lines_to_array owner_globs '.owner_only_globs[]?'
    CP_REPORT_PATH="$out/SESSION.md"

    # The broker names the skill directory it checks the semantics of.
    local broker_skill
    broker_skill="$(jq -r '.skill_dir // empty' "$target")"
    [ -z "$broker_skill" ] || export CODE_PROOF_SKILL_DIR="$broker_skill"

    cp_require_environment
    # Platform gates (cert: Linux x86_64 and proofcert/) come first, at zero
    # tokens, then the command sandbox, then the skill's own preflight.
    if declare -F cp_lane_gate >/dev/null; then cp_lane_gate; fi
    cp_require_sandbox
    cp_agent_env
    local scope_dirs
    cp_lines_to_array scope_dirs '.paths[]?'
    local dirs=()
    while IFS= read -r line; do dirs+=("$line"); done < <(cp_scope_dirs ${scope_dirs[@]+"${scope_dirs[@]}"})
    # Preflight runs outside the sandbox and only needs the sources to name
    # their languages: give it an export of the scope at HEAD, never the
    # workdir, whose `.code-proof/` the agent can write.
    local preflight_src
    if ! preflight_src="$(cp_export_preflight_src "$repo_root" ${dirs[@]+"${dirs[@]}"})"; then
        cp_write_result adapter_unavailable false "cannot export the scope paths for preflight: $(tr '\n' ' ' <"$out/preflight-export.log")"
        exit 2
    fi
    cp_run_preflight "$CP_LANE" "$preflight_src" ${dirs[@]+"${dirs[@]}"}

    # Paths for rules and sandbox: absolute, `//` form in permission rules
    # (see cp_run_agent's callers in code-proof-breeze.sh for why).
    local state_root="$repo_root/.code-proof"
    local sem="$CODE_PROOF_SKILL_DIR/semantics"
    # Only `Edit(...)` rules: Claude Code matches file permission rules on Edit,
    # which covers every file-editing tool; `Write(...)` rules are never
    # matched and only print a warning.
    allowed=(Read Grep Glob Bash "Edit(/$out/**)" "Edit(/$state_root/**)")
    local denied=() path
    local write_dirs=("$out" "$state_root")
    local deny_write=()
    for path in ${owner_only[@]+"${owner_only[@]}"}; do
        deny_write+=("$path")
        denied+=("Edit(/$path)" "Edit(/$path/**)")
    done
    for path in ${owner_globs[@]+"${owner_globs[@]}"}; do
        denied+=("Edit(/$path)")
    done
    if declare -F cp_lane_protected_dirs >/dev/null; then
        while IFS= read -r path; do
            [ -n "$path" ] || continue
            deny_write+=("$path")
            denied+=("Edit(/$path/**)")
        done < <(cp_lane_protected_dirs)
    fi
    # The semantics tree (flight): read-only to the agent, `.lake` included,
    # unless the config allows extending it. Its build outputs are trusted by
    # later sessions and other projects, so the adapter builds the semantics
    # itself, outside the sandbox, and digests them before and after.
    local sem_before=""
    if [ "$CP_LANE" = "flight" ] && [ -d "$sem" ]; then
        if [ "$allow_semantics" = "true" ]; then
            write_dirs+=("$sem")
            allowed+=("Edit(/$sem/**)")
        else
            # The build is the one trusted writer of the build outputs. When it
            # changes them, the broker (which digested them right before this
            # adapter ran) would see a change it cannot tell from the agent's:
            # end here at zero tokens, the next session starts from the build.
            local sem_pre
            sem_pre="$(cp_tree_digest "$sem")" || { cp_write_result error false "cannot digest the shared semantics"; exit 1; }
            cp_build_semantics "$sem"
            sem_before="$(cp_tree_digest "$sem")" || { cp_write_result error false "cannot digest the shared semantics"; exit 1; }
            if [ "$sem_pre" != "$sem_before" ]; then
                cp_write_result adapter_unavailable false "the shared semantics was rebuilt before the session (its build outputs changed); no session was started, run again"
                exit 2
            fi
            deny_write+=("$sem")
            denied+=("Edit(/$sem/**)")
        fi
    fi
    # The code under check stays exactly as found: every top-level entry of
    # the workdir except .code-proof is read-only to the agent's commands.
    while IFS= read -r path; do deny_write+=("$path"); done < <(cp_top_level_entries "$repo_root" ".code-proof")

    local read_dirs=("$real_home/.elan" "$repo_root" "$out" "$CODE_PROOF_SKILL_DIR")
    settings="$(jq -n -c \
        --argjson allowWrite "$(cp_json_array "${write_dirs[@]}")" \
        --argjson denyWrite "$(cp_json_array ${deny_write[@]+"${deny_write[@]}"})" \
        --argjson allowRead "$(cp_json_array "${read_dirs[@]}")" \
        --argjson deny "$(cp_json_array ${denied[@]+"${denied[@]}"})" \
        --arg home "$real_home" \
        '{sandbox: {enabled: true, failIfUnavailable: true, autoAllowBashIfSandboxed: true,
          allowUnsandboxedCommands: false,
          filesystem: {allowWrite: $allowWrite, denyWrite: $denyWrite, denyRead: [$home],
                       allowRead: $allowRead},
          network: {allowedDomains: []}},
          permissions: {deny: $deny}}')"
    tools="Read,Grep,Glob,Bash,Write,Edit"

    local semantics_text="The shared semantics under ${sem} is read-only to you, its .lake build outputs included: do not extend it and never write there. It is already built. A construct it lacks is a STOP (DECISIONS.md), not something to build. If lake insists on rebuilding the semantics (it reports it outdated), that is a STOP too: write it to DECISIONS.md and carry on with what does not need it."
    [ "$allow_semantics" = "true" ] && semantics_text="Extending the shared semantics under ${sem} is allowed (its dev branch, one construct per commit, tested against the pinned reference, as the flight manual describes)."
    local scope_text
    scope_text="$(printf '  - %s\n' "${paths[@]}")"
    IFS= read -r -d '' prompt <<EOF || true
Use the code-proof skill at ${CODE_PROOF_SKILL_DIR}/SKILL.md (read it first), then follow ${CODE_PROOF_SKILL_DIR}/${CP_MANUAL} for the ${CP_LANE} lane.
This is an unattended session of a long-running project. The lane is already chosen: ${CP_LANE}. Do not propose another lane,
and do not label anything ${CP_LANE} lane that the ${CP_LANE} method did not establish.
- Project: ${project}, action: ${action}. The code under check is the current directory (revision ${revision}); never modify it.
  Scope of the project (repository-relative globs):
${scope_text}
- State: all project state lives in ${state_dir}. Read NOTES.md, LOG.md and DECISIONS.md there first (create them from the
  skill's templates when they do not exist) and resume from them. Apply every ruling the human has written into DECISIONS.md.
${CP_STATE_RULES}
- STOP: when the manual says STOP, write the question into ${state_dir}/DECISIONS.md as
  "## D<n> [open] <question>" with Blocks, Why now, Options, Provisional and Ruling fields, log it, and carry on with every item that
  does not need the answer. When nothing unblocked remains, end the session: a human answers by editing DECISIONS.md. Never act on
  your own answer to a question about something the human owns. Change "[open]" to "[ruled]" only for an entry whose Ruling field
  holds the human's actual answer.
- The human owns the property statements. Never author, edit, pin or approve anything under ${state_dir}/Props/ or
  ${state_dir}/pinned/, nor any statement or specification module the human must approve: propose them as drafts under
  ${repo_root}/.code-proof/drafts/ and STOP for approval. The sandbox denies those writes and the broker reports any change.
- ${semantics_text}
- Verification does not authorize source fixes, outreach, publishing, or opening pull requests or issues: do none of them.
- Native execution of the code under check, including replays, is not approved in this session: record such candidates as
  "not replayed" and never report "bug confirmed" without a replay.
- Budget for this session: about ${max_tokens} tokens and ${max_wall} seconds wall. Stop cleanly before exceeding either:
  finish or checkpoint the current item, log it, and end. Heavy commands go through the skill's scripts/memguard.sh.
- You may write only under ${repo_root}/.code-proof and ${out}. Write ${out}/SESSION.md: what this session did, what is blocked and on
  which question, and the next step.
- Only when the manual's final report step is complete, write ${state_dir}/REPORT.md. Its first line must be exactly
  "# <project> — ${CP_LANE} lane: <outcome>" with an outcome from the manual's table; never write it earlier.
EOF

    local agent_args=()
    if [ "${#denied[@]}" -gt 0 ]; then agent_args=(--disallowedTools "${denied[@]}"); fi
    cp_run_agent "$repo_root" ${agent_args[@]+"${agent_args[@]}"}
    cp_finish_agent

    local label decisions state outcome replayed reason
    label="$(cp_report_outcome "$state_dir" "$CP_LANE")"
    decisions="$(cp_open_decisions "$state_dir")"
    outcome="unknown"
    replayed="false"
    if [ -n "$decisions" ]; then
        state="awaiting_decision"
        reason="awaiting a decision: $(printf '%s' "$decisions" | tr '\n' ';')"
    elif [ -n "$label" ]; then
        state="reported"
        reason="report: $label"
    else
        state="idle"
        reason="session ended with work remaining"
    fi
    if [ -n "$label" ]; then
        case "$label" in
            "bug confirmed"*) outcome="refuted"; replayed="true" ;;
            "no bug found"* | "no undefined behaviour"* | "Post holds"*) outcome="proved" ;;
        esac
    fi
    if [ "${max_tokens:-0}" -gt 0 ] && [ $((input + output)) -gt "$max_tokens" ]; then
        reason="$reason; token budget exceeded ($((input + output)) > $max_tokens)"
    fi
    local rel_owner=() extra=() digest
    for path in ${owner_only[@]+"${owner_only[@]}"}; do rel_owner+=("${path#"$repo_root"/}"); done
    if declare -F cp_lane_digest_extra >/dev/null; then
        while IFS= read -r path; do extra+=("$path"); done < <(cp_lane_digest_extra "$repo_root")
    fi
    digest="$(cp_owner_digest "$repo_root" ${rel_owner[@]+"${rel_owner[@]}"} ${extra[@]+"${extra[@]}"})"
    local decision_lines=()
    while IFS= read -r path; do [ -n "$path" ] && decision_lines+=("$path"); done <<<"$decisions"
    local sem_claims='{}'
    if [ "$CP_LANE" = "flight" ] && [ "$allow_semantics" = "true" ]; then
        sem_claims='{"semantics_extended": true}'
    elif [ -n "$sem_before" ]; then
        local sem_after
        sem_after="$(cp_tree_digest "$sem")" || sem_after="unreadable"
        sem_claims="$(jq -n -c --arg dir "$sem" --arg before "$sem_before" --arg after "$sem_after" \
            '{semantics_dir: $dir, semantics_digest_before: $before, semantics_digest_after: $after}')"
        if [ "$sem_before" != "$sem_after" ]; then
            outcome="error"
            replayed="false"
            reason="semantics build outputs changed during the session"
        fi
    fi
    CP_RESULT_EXTRA="$(jq -n -c --arg lane "$CP_LANE" --arg state "$state" --arg digest "$digest" \
        --argjson decisions "$(cp_json_array ${decision_lines[@]+"${decision_lines[@]}"})" \
        --argjson sem "$sem_claims" \
        '{lane: $lane, state: $state, open_decisions: $decisions, pinned_digest: $digest} + $sem')"
    cp_write_result "$outcome" "$replayed" "$reason" "$input" "$output" 0
}
