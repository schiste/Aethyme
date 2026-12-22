import json

import pytest

from aethyme_eval.retrieval.qualify import qualify


def case(n=30):
    tasks, results_a, results_b = [], {}, {}
    for i in range(n):
        ident, rev, path = f"q{i}", f"{i:040x}", f"src/{i}.rs"
        tasks.append(
            {
                "id": ident,
                "playground": f"Playground/p{i}",
                "revision": rev,
                "question": f"where {i}?",
                "split": "heldout",
                "k": 1,
                "slices": ["api"],
                "grades": {path: 3},
                "aliases": {},
                "evidence": {"answer": [[path, 1, 2]]},
                "answers": [["answer"]],
            }
        )
        result = {
            "revision": rev,
            "ranked": [path],
            "candidates": [path],
            "claims": {"answer": [[path, 1, 2]]},
            "abstain": False,
            "tokens": 2,
        }
        results_a[ident] = result
        results_b[ident] = result
    frozen = json.dumps(tasks, separators=(",", ":")).encode()
    return (
        frozen,
        {
            "split": "heldout",
            "sha256": __import__("hashlib").sha256(frozen).hexdigest(),
            "results": results_a,
        },
        {
            "split": "heldout",
            "sha256": __import__("hashlib").sha256(frozen).hexdigest(),
            "results": results_b,
        },
    )


def test_qualified_requires_full_heldout_coverage():
    data = case()
    assert not qualify(*data)["accepted"]
    # A model of the external metadata check. These fixtures never qualify real runs.
    provenance = {
        "manifest_sha256": data[1]["sha256"],
        "reviewers": ["fixture-A", "fixture-B"],
        "attestation_sha256": "d" * 64,
        "status": "independent-human-reviewed",
        "independent": True,
        "blinded": True,
        "agent_generated": False,
    }
    assert not qualify(*data, provenance=provenance | {"agent_generated": True})["accepted"]
    report = qualify(*data, provenance=provenance)
    assert report["accepted"]
    assert report["slices"]["api"]["precision"]["n"] == 30


def test_insufficient_evidence_is_inconclusive():
    report = qualify(*case(29))
    assert not report["accepted"]
    assert report["status"] == "inconclusive"
    assert report["reasons"]


def test_tuning_or_duplicate_prompt_cannot_enter_heldout():
    frozen, base, candidate = case()
    tasks = json.loads(frozen)
    tasks[0]["split"] = "tuning"
    frozen = json.dumps(tasks).encode()
    base["sha256"] = candidate["sha256"] = __import__("hashlib").sha256(frozen).hexdigest()
    with pytest.raises(ValueError):
        qualify(frozen, base, candidate)


def test_leakage_and_unknowns():
    frozen, a, b = case(31)
    with pytest.raises(ValueError):
        qualify(frozen, a, b, training=[{"question": " WHERE   0? ", "id": "different"}])
    b["results"]["q0"] = {**b["results"]["q0"], "candidates": ["unjudged", "src/0.rs"]}
    assert qualify(frozen, a, b)["status"] == "inconclusive"
    b["results"]["q0"] = {**a["results"]["q0"], "ranked": []}
    assert qualify(frozen, a, b)["status"] == "rejected-regression"


def test_collector_join_does_not_estimate_candidate_recall():
    import hashlib

    tasks = json.loads(case(1)[0])
    t = tasks[0]
    t["knowledge_revision"] = "a" * 64
    manifest = {
        "schema_version": 1,
        "git_head": t["revision"],
        "revision": t["knowledge_revision"],
        "tasks": [{"id": t["id"], "question": t["question"]}],
    }
    digest = hashlib.sha256(
        json.dumps(manifest, sort_keys=True, separators=(",", ":")).encode()
    ).hexdigest()
    arm = {
        **manifest,
        "split": "heldout",
        "binary_sha256": "b" * 64,
        "manifest_sha256": digest,
        "results": {
            "q0": {
                "status": "partial",
                "revision": t["knowledge_revision"],
                "ranked": ["src/0.rs"],
                "citations": [{"path": "src/0.rs"}],
            }
        },
    }
    frozen = json.dumps(tasks).encode()
    report = qualify(frozen, arm, arm | {"binary_sha256": "c" * 64}, rank_only=True)
    assert report["status"] == "inconclusive"
    assert "candidate_recall" not in report["slices"]["all"]
    with pytest.raises(ValueError):
        qualify(
            frozen, arm, arm | {"manifest_sha256": "x", "binary_sha256": "c" * 64}, rank_only=True
        )
