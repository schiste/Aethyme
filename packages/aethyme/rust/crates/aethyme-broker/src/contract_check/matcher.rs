//! Matching tracked symbols on removed lines.

use super::*;

/// Bound storage before allocating the literal index and prefix tables. A large regex
/// set can fall back to scanning every NFA state for every input byte; direct
/// literal searches avoid that path without changing the boundary contract.
pub(super) fn build_symbol_matcher(
    tracked: &BTreeSet<String>,
    matcher_size_limit: usize,
) -> Result<TrackedSymbolMatcher<'_>, String> {
    let mut symbol_bytes = 0usize;
    let mut count = 0usize;
    for symbol in tracked.iter().filter(|s| !s.is_empty()) {
        symbol_bytes = symbol_bytes
            .checked_add(symbol.len())
            .ok_or_else(|| "tracked contract symbols exceed the size limit".to_string())?;
        count = count
            .checked_add(1)
            .ok_or_else(|| "tracked contract symbol count exceeds the size limit".to_string())?;
        if symbol_bytes > MAX_SYMBOL_PATTERN_BYTES {
            return Err(format!(
                "tracked contract symbols exceed the {MAX_SYMBOL_PATTERN_BYTES}-byte source limit"
            ));
        }
    }
    let retained_bytes = count
        .checked_mul(std::mem::size_of::<&str>() + std::mem::size_of::<Vec<usize>>())
        .and_then(|bytes| {
            symbol_bytes
                .checked_mul(1 + std::mem::size_of::<usize>())
                .and_then(|source| bytes.checked_add(source))
        })
        .ok_or_else(|| "tracked contract symbol index exceeds the size limit".to_string())?;
    if retained_bytes > matcher_size_limit {
        return Err(format!(
            "tracked contract symbol index exceeds the {matcher_size_limit}-byte limit"
        ));
    }
    let mut symbols = Vec::new();
    symbols
        .try_reserve_exact(count)
        .map_err(|error| format!("could not allocate tracked contract symbol index: {error}"))?;
    let allocated_bytes = symbols
        .capacity()
        .checked_mul(std::mem::size_of::<&str>())
        .and_then(|bytes| bytes.checked_add(symbol_bytes))
        .ok_or_else(|| "tracked contract symbol index exceeds the size limit".to_string())?;
    if allocated_bytes > matcher_size_limit {
        return Err(format!(
            "tracked contract symbol index exceeds the {matcher_size_limit}-byte limit"
        ));
    }
    symbols.extend(tracked.iter().map(String::as_str).filter(|s| !s.is_empty()));
    let mut fallbacks = Vec::new();
    fallbacks
        .try_reserve_exact(count)
        .map_err(|error| format!("could not allocate tracked contract fallback index: {error}"))?;
    let mut allocated_bytes = symbols
        .capacity()
        .checked_mul(std::mem::size_of::<&str>())
        .and_then(|bytes| {
            fallbacks
                .capacity()
                .checked_mul(std::mem::size_of::<Vec<usize>>())
                .and_then(|index| bytes.checked_add(index))
        })
        .and_then(|bytes| bytes.checked_add(symbol_bytes))
        .ok_or_else(|| "tracked contract fallback index exceeds the size limit".to_string())?;
    for symbol in &symbols {
        let fallback = build_literal_fallback(symbol)?;
        allocated_bytes = fallback
            .capacity()
            .checked_mul(std::mem::size_of::<usize>())
            .and_then(|bytes| allocated_bytes.checked_add(bytes))
            .ok_or_else(|| "tracked contract fallback index exceeds the size limit".to_string())?;
        if allocated_bytes > matcher_size_limit {
            return Err(format!(
                "tracked contract fallback index exceeds the {matcher_size_limit}-byte limit"
            ));
        }
        fallbacks.push(fallback);
    }
    Ok(TrackedSymbolMatcher { symbols, fallbacks })
}

/// KMP prefix lengths guarantee linear work even for overlapping, rejected
/// occurrences. Build once per literal, within the index's preflight budget.
pub(super) fn build_literal_fallback(symbol: &str) -> Result<Vec<usize>, String> {
    let bytes = symbol.as_bytes();
    let mut fallback = Vec::new();
    fallback.try_reserve_exact(bytes.len()).map_err(|error| {
        format!("could not allocate tracked contract literal fallback: {error}")
    })?;
    fallback.resize(bytes.len(), 0);
    let mut matched = 0;
    for offset in 1..bytes.len() {
        while matched > 0 && bytes[offset] != bytes[matched] {
            matched = fallback[matched - 1];
        }
        if bytes[offset] == bytes[matched] {
            matched += 1;
        }
        fallback[offset] = matched;
    }
    Ok(fallback)
}

/// Count non-overlapping, boundary-delimited occurrences in a line. Counting
/// occurrences instead of matching lines preserves the result when text is
/// wrapped or unwrapped, and exposes a removal from a repeated declaration.
pub(super) fn literal_symbol_match_count(body: &str, symbol: &str, fallback: &[usize]) -> usize {
    if symbol.is_empty() || !body.contains(symbol) {
        return 0;
    }
    let is_word = |character: char| character.is_alphanumeric() || matches!(character, '_' | '-');
    let boundary_matches = |start: usize, end: usize| {
        body[..start]
            .chars()
            .next_back()
            .is_none_or(|c| !is_word(c))
            && body[end..].chars().next().is_none_or(|c| !is_word(c))
    };
    let pattern = symbol.as_bytes();
    let mut matched = 0;
    let mut count = 0;
    for (offset, byte) in body.as_bytes().iter().enumerate() {
        while matched > 0 && *byte != pattern[matched] {
            matched = fallback[matched - 1];
        }
        if *byte == pattern[matched] {
            matched += 1;
        }
        if matched == pattern.len() {
            let end = offset + 1;
            if boundary_matches(end - pattern.len(), end) {
                count += 1;
                matched = 0;
            } else {
                matched = fallback[matched - 1];
            }
        }
    }
    count
}

#[cfg(test)]
pub(super) fn literal_symbol_matches(body: &str, symbol: &str, fallback: &[usize]) -> bool {
    literal_symbol_match_count(body, symbol, fallback) > 0
}
