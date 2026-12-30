use super::tokens::MAX_TOKEN_BYTES;
use super::*;

#[test]
fn text_becomes_the_tokens_of_the_published_model() {
    let ids = |text: &str| {
        let mut ids = Vec::<u32>::new();
        for_each_token(text, |id| ids.push(id));
        ids
    };
    // From the model's own tokenizer.
    assert_eq!(
        ids("def compute_retryDelay(attempt):"),
        [6252, 8161, 40, 58603, 11, 8177, 12, 29]
    );
    assert!(ids("").is_empty());
    assert!(
        ids(&"x".repeat(200)).is_empty(),
        "a word too long is skipped"
    );
    let vocabulary = include_str!("vocabulary.txt");
    assert_eq!(vocabulary.lines().count(), 62_500);
    assert!(
        vocabulary
            .lines()
            .all(|token| token.len() <= MAX_TOKEN_BYTES)
    );
}

#[test]
fn a_file_close_in_meaning_comes_before_one_that_is_not() {
    let repo = tempfile::tempdir().unwrap();
    for (path, text) in [
        (
            "a.py",
            "def draw_circle(canvas, radius):\n    canvas.arc(0, 0, radius)\n",
        ),
        (
            "b.py",
            "def compute_retry_delay(attempt):\n    return base * 2 ** attempt\n",
        ),
    ] {
        std::fs::write(repo.path().join(path), text).unwrap();
    }
    let question = "How long do we wait before we try the request again?";
    let order = closest_first(
        repo.path(),
        &["missing.py", "a.py", "b.py"],
        question,
        |_| 1.0,
    );
    assert_eq!(order, [2, 1, 0]);
    let weight = |path: &str| if path == "b.py" { 0.0 } else { 1.0 };
    let order = closest_first(repo.path(), &["a.py", "b.py"], question, weight);
    assert_eq!(order, [0, 1]);
}
