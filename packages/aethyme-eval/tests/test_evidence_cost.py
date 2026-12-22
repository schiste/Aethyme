"""A smaller token total can still cost more."""

import hashlib
import json

import pytest

from aethyme_eval.retrieval.evidence_trials import ARMS, compare


def trial():
    pins = {"seed": 1, "budget": 200, "revision": "abc", "verifier": "unit"}
    tasks = [
        dict(
            pins,
            id=str(i),
            negative=False,
            historical=False,
            nanousd_per_token={"uncached_input": 10, "cached_input": 1, "output": 20},
        )
        for i in range(2)
    ]
    frozen = json.dumps(tasks).encode()
    runs = {}
    for arm in ARMS:
        usage = (
            {"uncached_input": 0, "cached_input": 90, "output": 10}
            if arm == "off"
            else {"uncached_input": 60, "cached_input": 0, "output": 10}
        )
        runs[arm] = {
            "sha256": hashlib.sha256(frozen).hexdigest(),
            "results": {
                t["id"]: dict(
                    pins,
                    usage=usage,
                    tokens=sum(usage.values()),
                    verdict="passed" if i else "failed",
                )
                for i, t in enumerate(tasks)
            },
        }
    return frozen, runs


def test_cache_price_and_failures():
    report = compare(*trial())["comparisons"]["graph"]["all"]
    assert report["tokens_per_verified_success"]["candidate"] == 140
    assert report["paired_usage"]["candidate"]["nanousd_per_verified_success"] == 1600
    assert report["paired_usage"]["off"]["nanousd_per_verified_success"] == 580


def test_missing_or_unverified():
    frozen, runs = trial()
    del runs["graph"]["results"]["1"]["usage"]
    pair = compare(frozen, runs)["comparisons"]["graph"]["all"]["paired_usage"]
    assert pair["known_pairs"] == pair["unmeasured_pairs"] == 1
    assert pair["candidate"]["nanousd_per_verified_success"] is None
    assert pair["off"]["nanousd"] == 290


@pytest.mark.parametrize("value", [-1, False, 59, 61, None])
def test_bad_token_breakdown(value):
    frozen, runs = trial()
    runs["brief"]["results"]["1"]["usage"]["uncached_input"] = value
    with pytest.raises(ValueError):
        compare(frozen, runs)
