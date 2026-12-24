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
# A run cancelled as a whole (by a person or a newer run) is left alone, and
# so is a job that failed on a runner.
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
  if [ "$conclusion" != failure ]; then
    echo "run $run finished as $conclusion after $reruns rerun(s)"
    exit 0
  fi
  job=$(gh api "$api/runs/$run/jobs?filter=latest&per_page=100" --jq \
    '[.jobs[] | select(.conclusion == "cancelled" and .runner_id == 0 and (.steps | length) == 0)][0].id // empty')
  if [ -z "$job" ]; then
    echo "run $run failed, but no job was left without a runner; nothing to rerun"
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
