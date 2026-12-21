from scripts.selection_experiment import select


def test_order():
    rows = [{"path": p, "id": i} for i, p in enumerate(["a", "a", "b", "a"])]
    assert select(rows, 3) == [rows[0], rows[2], rows[1]]
    assert len(select(rows, 5)) == 4
