//! The option to use when the file asked for is not in the list.

use serde_json::Value;

const ADVICE: &str = "Not here? Search again with names the code is likely to use: \
                      --words \"<functions, types, files, options>\".";

/// A question often describes code in words the code does not contain. The
/// agent reading this can guess the names, and searching them beside the
/// question finds the file far more often. `None` when words were given or the
/// answer did not come from the text search.
pub(super) fn retry_advice(answer: &Value) -> Option<String> {
    let text_search = "/observability/source_fallback/mode";
    let advise = answer.pointer(text_search).is_some()
        && answer.pointer("/request/parameters/words").is_none();
    advise.then(|| ADVICE.to_string())
}

#[cfg(test)]
#[test]
fn only_a_text_search_without_guessed_words_asks_for_them() {
    let mut answer = serde_json::json!({
        "request": {"parameters": {}},
        "observability": {"source_fallback": {"mode": "bounded_content_search"}},
    });
    assert!(retry_advice(&answer).unwrap().contains("--words"));
    answer["request"]["parameters"]["words"] = "rateLimit".into();
    assert_eq!(retry_advice(&answer), None);
    assert_eq!(retry_advice(&serde_json::json!({})), None);
}
