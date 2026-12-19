pub(crate) fn enabled() -> bool {
    std::env::var("AETHYME_KNOWLEDGE_M0").is_ok_and(|value| value == "1")
}
