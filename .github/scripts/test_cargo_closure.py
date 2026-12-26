"""Small deterministic fixtures for production dependency reachability."""

import contextlib
import io
import json
import subprocess
import sys
import unittest
from pathlib import Path
from unittest.mock import patch

from cargo_closure import inspect_graph, main


def graph():
    return {
        "workspace_members": ["app", "kit"],
        "packages": [
            {"name": name, "id": key, "version": version}
            for key, name, version in (
                ("app", "example", "1"),
                ("kit", "aethyme-testkit", "1"),
                ("a", "helper", "1"),
                ("b", "helper", "2"),
                ("bench", "criterion", "0.5.1"),
            )
        ],
        "resolve": {"nodes": [
            {"id": key, "deps": []} for key in ["app", "kit", "a", "b", "bench"]
        ]},
    }


def link(data, source, target, *kinds):
    nodes = data["resolve"]["nodes"]
    entry = next(node for node in nodes if node["id"] == source)
    entry["deps"].append({
        "name": "renamed",
        "pkg": target,
        "dep_kinds": [{"kind": kind, "target": "cfg(windows)"} for kind in kinds],
    })


class CargoClosureTests(unittest.TestCase):
    def test_dev_edges_and_unused_versions_are_excluded(self):
        data = graph()
        link(data, "app", "kit", "dev")
        link(data, "app", "a", None)
        link(data, "a", "bench", "dev")
        link(data, "kit", "bench", None)
        link(data, "b", "kit", None)
        self.assertEqual(inspect_graph(data), (2, {}, []))

    def test_indirect_build_and_mixed_edges_report_the_full_path(self):
        data = graph()
        link(data, "app", "a", None)
        link(data, "a", "bench", "dev", "build")
        link(data, "a", "b", None)
        link(data, "b", "a", None)
        link(data, "b", "kit", "build")
        count, duplicates, paths = inspect_graph(data)
        self.assertEqual(count, 5)
        self.assertEqual(duplicates, {"helper": ["1", "2"]})
        self.assertEqual(paths, [
            "example@1 -> helper@1 -> criterion@0.5.1",
            "example@1 -> helper@1 -> helper@2 -> aethyme-testkit@1",
        ])

    def test_indirect_dependency_fails_the_command(self):
        data = graph()
        link(data, "app", "a", None)
        link(data, "a", "bench", "build")
        output = io.StringIO()
        with patch("subprocess.check_output", return_value=json.dumps(data)):
            with contextlib.redirect_stdout(output):
                self.assertEqual(main(), 1)
        self.assertIn("example@1 -> helper@1 -> criterion@0.5.1", output.getvalue())

    def test_changed_gate_runs_the_contract_job(self):
        script = Path(__file__).with_name("pr-regression.py")
        for path in ("cargo_closure.py", "test_cargo_closure.py"):
            jobs = subprocess.check_output(
                [sys.executable, str(script)], input=f".github/scripts/{path}\0".encode()
            )
            self.assertEqual(jobs, b"contracts=true\n")

    def test_a_workspace_with_only_the_test_harness_has_no_production_proof(self):
        data = graph()
        data["workspace_members"] = ["kit"]
        with self.assertRaisesRegex(ValueError, "production"):
            inspect_graph(data)

    def test_unresolved_edge_fails_closed(self):
        data = graph()
        link(data, "app", "bench")
        with self.assertRaisesRegex(ValueError, "Unresolved edge"):
            inspect_graph(data)

    def test_missing_resolution_is_not_a_pass(self):
        data = graph()
        data["resolve"] = None
        with self.assertRaises(ValueError):
            inspect_graph(data)


if __name__ == "__main__":
    unittest.main()
