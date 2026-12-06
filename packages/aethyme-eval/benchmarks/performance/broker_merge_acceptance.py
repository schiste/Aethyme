#!/usr/bin/env python3
"""Evaluate repository-owned merge acceptance in a disposable Playground."""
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


def evaluate(binary, git, output):
    with action_playground('merge-acceptance', binary, git, output, 60) as playground:
        root = playground['root']
        repo = playground['repo']
        runner = playground['runner']
        config_path = '.aethyme/config.toml'
        config = (repo / config_path).read_bytes()
        base = commit_file(
            runner, git, repo, config_path,
            config + b'\n[merge_acceptance]\nrequired_reviews = ["maintainer"]\n',
            'chore: configure Playground merge acceptance', 'policy',
        )
        pushed = runner.run([git, 'push', 'origin', 'main'], repo, 'publish-policy')
        if pushed['exit_code'] != 0:
            raise RuntimeError('Playground policy push failed')
        run_git(runner, git, repo, 'set-origin-default', 'symbolic-ref',
                'refs/remotes/origin/HEAD', 'refs/remotes/origin/main')
        session = start_session(runner, binary, repo, root, 'acceptance', 'author', base)
        worktree = Path(session['worktree'])
        # The proposed change removes the policy from the head, exercising policy provenance.
        head = commit_file(
            runner, git, worktree, config_path, config, 'chore: propose policy removal', 'head',
        )
        witness = root / 'merge-argv'
        provider_refs = root / 'provider-refs.json'
        gh = root / 'bin' / 'gh'
        gh.write_text(
            '#!/bin/sh\n'
            'case "$1 $2" in\n'
            f'  "api graphql") cat {shlex.quote(str(provider_refs))} ;;\n'
            f'  "pr merge") printf "%s\\n" "$@" >> {shlex.quote(str(witness))} ;;\n'
            '  *) exit 64 ;;\n'
            'esac\n',
            encoding='utf-8',
        )

        def merge(label, candidate, expected_refusal=None):
            provider_refs.write_bytes(canonical_json_bytes({'data': {'repository': {
                'pullRequest': {
                    'baseRefName': 'main',
                    'baseRefOid': playground['baseline_commit'],
                    'baseRef': {'name': 'main', 'target': {'oid': base}},
                    'headRefName': session['branch'], 'headRefOid': candidate,
                },
            }}}))
            argv = [
                str(binary), 'broker', 'advanced', 'gh', '--session', str(session['id']),
                '--repo', WORKTREE_REPO, '--reason', 'synthetic Playground evaluation',
                '--', 'pr', 'merge', '7', '--squash',
            ]
            receipt_count = len(runner.receipts.rows)
            try:
                row = runner.run(argv, worktree, label)
            except RuntimeError:
                if expected_refusal is None or len(runner.receipts.rows) != receipt_count + 1:
                    raise
                row = runner.receipts.rows[-1]
                if row['exit_code'] != 3 or row['failure'] != 'command exited with status 3':
                    raise
            if expected_refusal is None:
                expected = ['pr', 'merge', '7', '--squash', '--match-head-commit', candidate]
                if row['exit_code'] != 0 or not witness.exists():
                    raise RuntimeError(f'{label}: exact passing review did not admit the merge')
                if witness.read_text(encoding='utf-8').splitlines() != expected:
                    raise RuntimeError(f'{label}: provider write used unexpected arguments')
                witness.unlink()
            elif (row['exit_code'] == 0 or expected_refusal not in row['stderr']
                  or witness.exists()):
                raise RuntimeError(f'{label}: missing expected refusal or provider was invoked')
            return {'case': label, 'duration_ms': row['duration_ms']}

        cases = []
        refusal = 'required review "maintainer" has no passing completion'
        cases.append(merge('missing-review', head, refusal))
        recorded = runner.run(
            [str(binary), 'broker', 'advanced', 'review', 'state', '--repo',
             WORKTREE_REPO, '--pr', '7', '--type', 'maintainer', '--state', 'satisfied',
             '--completed-for-commit', head, '--verdict', 'pass',
             '--reviewer-provider', 'playground', '--json'],
            worktree, 'record-exact-passing-review',
        )
        if recorded['exit_code'] != 0:
            raise RuntimeError('Playground review completion failed')
        cases.append(merge('exact-review', head))
        next_head = commit_file(
            runner, git, worktree, 'tracked.txt', b'new candidate\n',
            'chore: change the candidate', 'next-head',
        )
        cases.append(merge('stale-review', next_head, refusal))
        metrics_path = repo / '.aethyme/logs/command-metrics.jsonl'
        if metrics_path.stat().st_size > 1024 * 1024:
            raise RuntimeError('Playground command metrics exceeded 1 MiB')
        metrics = []
        for line in metrics_path.read_text(encoding='utf-8').splitlines():
            row = json.loads(line)
            counts = {name: count for name, count in row.get('phase_counts', {}).items()
                      if name.startswith('pr_merge_acceptance')}
            if counts:
                timings = {name: duration for name, duration in
                           row.get('phase_timings_ms', {}).items()
                           if name.startswith('pr_merge_acceptance')}
                metrics.append({'counts': counts, 'timings_ms': timings})
        outcomes = ['refused', 'pass', 'refused']
        if len(metrics) != len(outcomes) or any(
            row['counts'].get(f'pr_merge_acceptance_{outcome}') != 1
            for row, outcome in zip(metrics, outcomes)
        ):
            raise RuntimeError('Playground command metrics omitted merge acceptance outcomes')
        for case, phases in zip(cases, metrics):
            case['phases'] = phases
        return {'cases': cases, 'policy_base': base, 'reviewed_head': head, 'new_head': next_head}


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
