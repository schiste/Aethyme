from scripts.evaluation_cycle import relevant


def test_filter_conservative():
    assert relevant([]) and relevant(None)
    assert relevant([".aethyme/knowledge/manifest.json"])
    assert relevant([".github/ISSUE_TEMPLATE/a", "packages/aethyme/rust/Cargo.toml"])
    assert relevant([".github/ISSUE_TEMPLATE/../../bad"])
    assert not relevant([".github/ISSUE_TEMPLATE/config.yml"])
