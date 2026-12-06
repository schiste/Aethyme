#!/usr/bin/env python3
"""Evaluate review-base provenance through the public CLI in a disposable Playground."""
import argparse
import json
from pathlib import Path
import shlex
import shutil

from broker_action_matrix import WORKTREE_REPO, action_playground
from broker_concurrent_submit import (
    MAX_BINARY_BYTES,
    canonical_json_bytes,
    commit_file,
    hash_file,
    run_git,
    start_session,
    validate_output_path,
)

POLICY = b'''
[review.trigger]
enabled = true
[review.trigger.default_schedule]
freshness = "head_and_base"
[[review.trigger.rule]]
name = "always-code-review"
require = ["code"]
[review.routing]
enabled = true
[review.routing.default_route]
backend = "record"
'''


def evaluate(binary, git, output):
    with action_playground('review-live-base', binary, git, output, 60) as playground:
        root, repo, runner = (playground[key] for key in ('root', 'repo', 'runner'))
        policy_path = '.aethyme/config.toml'
        stored_base = playground['baseline_commit']
        live_base = commit_file(
            runner, git, repo, policy_path, (repo / policy_path).read_bytes() + POLICY,
            'chore: configure Playground review freshness', 'policy',
        )
        run_git(runner, git, repo, 'publish-target', 'push', 'origin', 'main')
        session = start_session(runner, binary, repo, root, 'review', 'author', live_base)
        head = commit_file(
            runner, git, Path(session['worktree']), 'tracked.txt', b'new candidate\n',
            'chore: change the candidate', 'head',
        )

        snapshot_path = root / 'pr-snapshot.json'
        change_path = root / 'pr-change.json'
        changes = {'headRefOid': head, 'baseRefOid': stored_base,
                   'files': [{'path': 'tracked.txt', 'additions': 1, 'deletions': 1}],
                   'changedFiles': 1, 'labels': [], 'comments': [], 'commits': []}
        change_path.write_bytes(canonical_json_bytes(changes))
        (root / 'bin' / 'gh').write_text(
            '#!/bin/sh\n'
            'case "$1 $2" in\n'
            f'  "api graphql") cat {shlex.quote(str(snapshot_path))} ;;\n'
            f'  "pr view") cat {shlex.quote(str(change_path))} ;;\n'
            '  "api user") printf "%s\\n" "playground" ;;\n'
            '  "api repos/playground/latency/pulls/7"|"api repos/playground/latency/pulls/8")\n'
            '    printf "%s\\n" "MEMBER" ;;\n'
            '  "pr diff") exit 0 ;;\n'
            '  *) exit 64 ;;\n'
            'esac\n',
            encoding='utf-8',
        )

        cases = []
        for pr, label, expected_base in [
            ('7', 'advanced-target', live_base),
            ('8', 'unavailable-target', None),
        ]:
            target = {'name': 'main', 'target': {'oid': expected_base}} if expected_base else None
            snapshot_path.write_bytes(canonical_json_bytes({'data': {'repository': {
                'pullRequest': {
                    'headRefOid': head, 'baseRefName': 'main', 'baseRef': target,
                    'baseRefOid': stored_base, 'isDraft': False, 'state': 'OPEN',
                    'isCrossRepository': False, 'reviews': {'totalCount': 0},
                },
            }}}))
            review = runner.run(
                [str(binary), 'broker', 'advanced', 'review', 'run', '--session',
                 str(session['id']), '--repo', WORKTREE_REPO, '--pr', pr,
                 '--from-provider', '--head', head, '--base', 'main', '--json'],
                repo, label,
            )
            ledger = runner.run(
                [str(binary), 'broker', 'advanced', 'review', 'ledger', '--repo',
                 WORKTREE_REPO, '--pr', pr, '--json'],
                repo, f'{label}:ledger',
            )
            rows = json.loads(ledger['stdout'])
            if not (len(rows) == 1 and rows[0]['review_type'] == 'code'
                    and rows[0]['head_commit'] == head and rows[0]['base_commit'] == expected_base):
                raise RuntimeError(f'{label}: review ledger did not record the expected base evidence')
            cases.append({'case': label, 'recorded_base': rows[0]['base_commit'],
                          'duration_ms': review['duration_ms']})

        metrics_path = repo / '.aethyme/logs/command-metrics.jsonl'
        if metrics_path.stat().st_size > 1024 * 1024:
            raise RuntimeError('Playground command metrics exceeded 1 MiB')
        metrics = []
        for line in metrics_path.read_text(encoding='utf-8').splitlines():
            row = json.loads(line)
            counts = {name: count for name, count in row.get('phase_counts', {}).items()
                      if name.startswith('review_run_')}
            times = {name: duration for name, duration in row.get('phase_timings_ms', {}).items()
                     if name.startswith('review_run_')}
            # The compact telemetry format omits a count of one for timed phases.
            for name in times:
                counts.setdefault(name, 1)
            if counts.get('review_run_snapshot_read'):
                metrics.append({'counts': counts, 'timings_ms': times})
        if len(metrics) != 2 or [m['counts'].get('review_run_base_unproven', 0) for m in metrics] != [0, 1]:
            raise RuntimeError('Playground metrics did not distinguish live and unproven bases')
        for case, phases in zip(cases, metrics):
            case['phases'] = phases
        return {'cases': cases, 'stored_base': stored_base, 'live_base': live_base, 'head': head}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', required=True, type=Path)
    parser.add_argument('--output', required=True, type=Path)
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    identity = hash_file(binary, MAX_BINARY_BYTES)
    output = validate_output_path(args.output, Path(__file__).resolve().parents[4])
    git = shutil.which('git')
    if git is None:
        raise RuntimeError('Git is required')
    result = evaluate(binary, git, output)
    summary = {'schema_version': 1, 'binary': identity, **result}
    (output / 'summary.json').write_bytes(canonical_json_bytes(summary))
    print(json.dumps(summary, indent=2))


if __name__ == '__main__':
    main()
