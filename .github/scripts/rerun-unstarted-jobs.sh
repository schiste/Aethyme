#!/usr/bin/env bash
# Rerun the jobs of a finished run that GitHub cancelled for lack of a runner.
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
# Needs GH_TOKEN with `actions: write`, and GITHUB_REPOSITORY. MAX_RERUNS
# (default 6) bounds the reruns, POLL_SECONDS (default 60) spaces the reads.
set -euo pipefail

run=${1:?run id}
[[ "$run" =~ ^[0-9]+$ ]] || { echo "::error::run id must be a number"; exit 2; }
api="repos/${GITHUB_REPOSITORY:?GITHUB_REPOSITORY}/actions"
max=${MAX_RERUNS:-6}
poll=${POLL_SECONDS:-60}

wanted_attempt=1
reruns=0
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
  if [ -z "$job" ]; then
    echo "run $run finished as $conclusion after $reruns rerun(s); no job is left to rerun"
    exit 0
  fi
  if [ "$reruns" -ge "$max" ]; then
    echo "::warning::run $run still has jobs without a runner after $reruns reruns"
    exit 0
  fi
  echo "rerunning job $job, which never got a runner"
  gh api -X POST "$api/jobs/$job/rerun" --silent
  reruns=$((reruns + 1))
  wanted_attempt=$((attempt + 1))
done
