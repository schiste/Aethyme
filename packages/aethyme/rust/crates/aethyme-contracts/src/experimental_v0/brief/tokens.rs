//! The `aethyme-brief-tokens/v0` counting rule.

/// Count `text` under `aethyme-brief-tokens/v0`.
pub fn count_tokens(text: &str) -> usize {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Class {
        Letter,
        Digit,
        TwoByte,
    }
    let per_token = |class| match class {
        Class::Letter => 4,
        Class::Digit | Class::TwoByte => 2,
    };
    let mut total = 0;
    let mut run: Option<(Class, usize)> = None;
    for ch in text.chars() {
        let class = match ch {
            'A'..='Z' | 'a'..='z' => Some(Class::Letter),
            '0'..='9' => Some(Class::Digit),
            '\u{80}'..='\u{7FF}' => Some(Class::TwoByte),
            _ => None,
        };
        if let (Some((current, length)), Some(next)) = (run, class)
            && current == next
        {
            run = Some((current, length + 1));
            continue;
        }
        if let Some((current, length)) = run.take() {
            total += length.div_ceil(per_token(current));
        }
        match class {
            Some(next) => run = Some((next, 1)),
            None if matches!(ch, ' ' | '\t' | '\n' | '\r') => {}
            None => total += 1,
        }
    }
    if let Some((current, length)) = run {
        total += length.div_ceil(per_token(current));
    }
    total
}
