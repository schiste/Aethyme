"""Reconcile both budget dimensions across committed ledger transitions."""

import pytest
from test_improve import fixture

from aethyme_eval.improve import execute
from aethyme_eval.improve.cycle import cycle


@pytest.mark.parametrize(("field", "limit"), [("cost", "budget"), ("duration_ms", "max_ms")])
def test_fractional_charges_at_the_exact_cap(tmp_path, field, limit):
    bundle = fixture()
    bundle["plan"][limit] = 0.3
    for action, amount in (("baseline", 0.1), ("run", 0.2), ("verify", 0)):
        bundle[action][field] = amount
    ledger = tmp_path / "ledger.db"
    verified = cycle(ledger, bundle)
    assert verified["stage"] == "verified"
    assert verified[field] == 0.3
    (stored,) = execute(ledger, "history", {})
    assert stored[field] == 0.3


@pytest.mark.parametrize(("field", "limit"), [("cost", "budget"), ("duration_ms", "max_ms")])
@pytest.mark.parametrize("tiny", [1e-20, 1e-100])
def test_subtotal_hidden_by_float_rounding_still_blocks_overspend(tmp_path, field, limit, tiny):
    bundle = fixture()
    bundle["plan"][limit] = 1
    bundle["baseline"][field] = 0.5
    bundle["run"][field] = tiny
    bundle["verify"][field] = 0.5
    ledger = tmp_path / "ledger.db"
    with pytest.raises(ValueError, match="over budget"):
        cycle(ledger, bundle)
    (saved,) = execute(ledger, "history", {})
    assert saved["stage"] == "compare" and saved[field] == 0.5
    plan = execute(ledger, "plan", bundle["plan"])
    retry = bundle["verify"] | {"id": plan["id"], "pin": plan["pin"], field: 0.4}
    verified = execute(ledger, "verify", retry)
    assert verified[field] == 0.9 and verified["stage"] == "verified"
