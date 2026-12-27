use super::*;

#[test]
fn an_absent_item_records_no_location() {
    let index = LineIndex::new("");
    let mut spans = ConfigSpans::default();
    record_item(&toml_edit::Item::None, "gone", &index, &mut spans);
    assert!(spans.is_empty());
}
