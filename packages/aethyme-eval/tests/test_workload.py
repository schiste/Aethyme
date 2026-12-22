from __future__ import annotations

import unittest

from aethyme_eval.workload import generate_workload


class WorkloadTests(unittest.TestCase):
    def test_seeded_selection_is_repeatable_and_repository_balanced(self) -> None:
        cases = [
            {"id": f"{repo}-{index}", "repo": repo, "question": f"question {index}", "answers": []}
            for repo in ("alpha", "beta", "gamma")
            for index in range(5)
        ]
        first = generate_workload(cases, count=9, seed=2450)
        repeated = generate_workload(cases, count=9, seed=2450)
        self.assertEqual(first, repeated)
        counts = {repo: sum(row["repo"] == repo for row in first["cases"]) for repo in ("alpha", "beta", "gamma")}
        self.assertEqual(counts, {"alpha": 3, "beta": 3, "gamma": 3})
