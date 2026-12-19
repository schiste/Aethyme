"""M1 package gate. Run explicitly after assembling all five siblings.

Uses synthetic local controls only. Never count fixture scores as quality evidence.
"""

import hashlib
import json

from knowledge_profiles import UNKNOWN, simulate
from test_compare import _aggregate, _baseline, compare_aggregates
from test_improve import fixture
from test_knowledge import compare as agent_compare
from test_maintenance import evaluate, example
from test_retrieval import OUTPUT, TASK
from test_retrieval import compare as retrieve

from aethyme_eval.improve.cycle import cycle

pytest_plugins = ("test_knowledge",)


def test_package_replay(tmp_path, sample):
    tasks = [
        TASK | {"id": str(i), "question": f"Which rule applies to fixture {i}?"} for i in range(30)
    ]
    frozen = json.dumps(tasks).encode()
    left = {
        "split": "tuning",
        "sha256": hashlib.sha256(frozen).hexdigest(),
        "results": {t["id"]: OUTPUT for t in tasks},
    }
    right = left | {"results": {t["id"]: OUTPUT | {"ranked": ["route", "policy"]} for t in tasks}}
    retrieval = retrieve(frozen, left, right, "tuning")
    events, predictions = example()
    for event in events:
        predictions[event["id"]]["stages"] = event["labels"]
    workload = {
        "source": "simulation",
        "qualified": False,
        "unknown_physical_metrics": list(UNKNOWN),
        "samples": 1,
        "rows": [simulate(10, "disjoint", "warm")],
    }
    records = sample

    def observe(tokens):
        control = _aggregate("control-cto-off", tokens=100)
        return {
            "sentinel": compare_aggregates(
                [control, _aggregate("explore", tokens=tokens)],
                _baseline(control, _aggregate("explore", tokens=100)),
            ),
            "retrieval": retrieval,
            "maintenance": evaluate(events, predictions),
            "agent": agent_compare(records),
            "profile": workload,
        }

    for i in range(2):
        bundle = fixture()
        bundle["run"]["report"] = observe(100)
        if i:
            records["receipts"][
                next(j for j, t in enumerate(records["trials"]) if t["arm"] == "candidate")
            ]["hidden"] = False
        bundle["verify"]["report"] = observe(98)
        history = cycle(tmp_path / f"case{i}.db", json.loads(json.dumps(bundle)))
        assert history["decision"] == "improved"
        assert history["verification"] == ("regressed" if i else "improved")
        assert not history["verified_gain"]
        assert (
            history["quality"]["recall"]["delta"] == history["quality"]["precision"]["delta"] == 0.5
        )
        assert TASK["question"] not in json.dumps(history)
