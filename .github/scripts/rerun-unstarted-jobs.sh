#!/usr/bin/env bash
# Rerun the jobs of a finished run that GitHub cancelled for lack of a runner,
# or whose runner it lost.
#
# usage: rerun-unstarted-jobs.sh <run-id>
#
# GitHub cancels a job that waited 15 minutes for a hosted runner. Such a job
# has no runner and no steps, which tells it apart from a job that failed.
# `gh run rerun --failed` skips cancelled jobs, so each one is rerun by id. Ids
# change with every attempt and a run accepts a rerun only once it is
# completed, so jobs go one at a time and the list is read again each round.
#
# A rerun creates a new attempt that carries the other jobs over. There an
# unstarted job has a null runner, and the run concludes `cancelled`, so that
# conclusion ends the work only on the first read or once a job was cancelled
# on a runner: then a person or a newer run cancelled the run as a whole. A job
# that failed on a runner is left alone.
#
# A lost runner ("lost communication with the server") also fails the job, but
# no step of it failed and one never ended (2026-12-28, macOS suite). Such a job
# is rerun too, at most MAX_LOST times (default 2) in all: tests that exhaust
# the machine look the same, and must not repeat for hours.
# Needs GH_TOKEN with `actions: write`, and GITHUB_REPOSITORY. MAX_RERUNS
# (default 6) bounds the reruns, POLL_SECONDS (default 60) spaces the reads.
set -euo pipefail

run=${1:?run id}
[[ "$run" =~ ^[0-9]+$ ]] || { echo "::error::run id must be a number"; exit 2; }
api="repos/${GITHUB_REPOSITORY:?GITHUB_REPOSITORY}/actions"
max=${MAX_RERUNS:-6}
max_lost=${MAX_LOST:-2}
poll=${POLL_SECONDS:-60}

wanted_attempt=1
reruns=0
lost=0
unread=0
while :; do
  if ! state=$(gh api "$api/runs/$run" \
    --jq '"\(.status) \(.conclusion // "none") \(.run_attempt)"'); then
    unread=$((unread + 1))
    [ "$unread" -lt 10 ] || { echo "::error::could not read run $run"; exit 1; }
    sleep "$poll"
    continue
  fi
  unread=0
  read -r status conclusion attempt <<<"$state"
  if [ "$status" != completed ] || [ "$attempt" -lt "$wanted_attempt" ]; then
    sleep "$poll"
    continue
  fi
  if [ "$conclusion" != failure ] && { [ "$conclusion" != cancelled ] || [ "$reruns" -eq 0 ]; }; then
    echo "run $run finished as $conclusion after $reruns rerun(s)"
    exit 0
  fi
  job=$(gh api "$api/runs/$run/jobs?filter=latest&per_page=100" --jq \
    '[.jobs[] | select(.conclusion == "cancelled")] | if any(.[]; (.steps | length) > 0) then empty
      else ([.[] | select((.runner_id // 0) == 0)][0].id // empty) end')
  why="never got a runner"
  if [ -z "$job" ] && [ "$conclusion" = failure ] && [ "$lost" -lt "$max_lost" ]; then
    job=$(gh api "$api/runs/$run/jobs?filter=latest&per_page=100" --jq \
      '[.jobs[] | select(.conclusion == "failure" and (.steps | length) > 0
        and all(.steps[]; .conclusion != "failure") and any(.steps[]; .conclusion == null))][0].id // empty')
    why="lost its runner"
    [ -z "$job" ] || lost=$((lost + 1))
  fi
  if [ -z "$job" ]; then
    echo "run $run finished as $conclusion after $reruns rerun(s); no job is left to rerun"
    exit 0
  fi
  if [ "$reruns" -ge "$max" ]; then
    echo "::warning::run $run still has jobs without a runner after $reruns reruns"
    exit 0
  fi
  echo "rerunning job $job, which $why"
  gh api -X POST "$api/jobs/$job/rerun" --silent
  reruns=$((reruns + 1))
  wanted_attempt=$((attempt + 1))
done
