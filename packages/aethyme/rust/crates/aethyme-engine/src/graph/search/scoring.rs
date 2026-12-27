//! Scoring a symbol against a query.

use super::*;

/// Score one symbol against the full token set. Returns `Some((score,
/// matched_tokens))` when the symbol has at least some signal; `None`
/// otherwise. The `matched_tokens` vec is used in the SearchHit's
/// reason field (joined by `+`) so consumers can see WHICH tokens led
/// to the match.
///
/// Signals (Balanced weights):
///
/// - Name (via component split): NAME_BASE per matched token +
///   NAME_COMPOUND_PER_EXTRA per ADDITIONAL token beyond the first.
///   1 matched token = 100, 2 = 250, 3 = 400, 4 = 550.
/// - File path: PATH_PER_TOKEN per distinct token whose 4-char stem
///   appears in the path string.
/// - Area name: AREA_PER_TOKEN per distinct token matched on area.
/// - Basename exact: BASENAME_EXACT_BONUS when any token equals the
///   filename without extension.
pub(crate) fn score_symbol(
    name: &str,
    file_path: &str,
    area_name: Option<&str>,
    lowered_tokens: &[String],
) -> Option<(i32, Vec<String>)> {
    // Name match via acronym-aware components.
    let components = split_components(name);
    let component_lowers: Vec<String> = components.iter().map(|c| c.to_ascii_lowercase()).collect();
    let mut name_matched_tokens: Vec<String> = Vec::new();
    let name_lower = name.to_ascii_lowercase();
    for token in lowered_tokens {
        if (name_lower == *token
            || name_lower.contains(token.as_str())
            || component_lowers.iter().any(|c| shares_stem(c, token)))
            && !name_matched_tokens.contains(token)
        {
            name_matched_tokens.push(token.clone());
        }
    }
    let name_score = match name_matched_tokens.len() {
        0 => 0,
        n => NAME_BASE + NAME_COMPOUND_PER_EXTRA * (n as i32 - 1),
    };

    // Path match: each token whose 4-char stem appears as a substring
    // of the file_path scores once. We use plain substring here
    // (rather than the component-split + stem-share path-name uses)
    // because file paths are heterogeneous (slashes, dots, mixed
    // case, ints) and component splitting would over-fragment them.
    let path_lower = file_path.to_ascii_lowercase();
    let mut path_matched_tokens: Vec<String> = Vec::new();
    for token in lowered_tokens {
        if token.len() >= MIN_STEM_LEN
            && path_lower.contains(token.as_str())
            && !path_matched_tokens.contains(token)
        {
            path_matched_tokens.push(token.clone());
        }
    }
    let path_score = path_matched_tokens.len() as i32 * PATH_PER_TOKEN;

    // Area match: same logic, against area name (already lowercased
    // in the lookup table).
    let area_score = area_name
        .map(|a| {
            lowered_tokens
                .iter()
                .filter(|t| t.len() >= MIN_STEM_LEN && a.contains(t.as_str()))
                .count() as i32
                * AREA_PER_TOKEN
        })
        .unwrap_or(0);

    // Basename exact match: filename without extension equals any
    // single token.
    let basename_lower = file_path
        .rsplit('/')
        .next()
        .unwrap_or(file_path)
        .split('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let basename_bonus = if !basename_lower.is_empty() && lowered_tokens.contains(&basename_lower) {
        BASENAME_EXACT_BONUS
    } else {
        0
    };

    let total = name_score + path_score + area_score + basename_bonus;
    if total == 0 {
        None
    } else {
        // Surface the tokens that contributed to NAME signal in the
        // reason (highest-signal source). Path/area-only matches get
        // an empty token list, which renders as ""—still informative
        // because the score reflects the location signal.
        Some((total, name_matched_tokens))
    }
}

/// Split a symbol name into matchable components. Acronym-aware.
///
/// Boundaries:
///   - lowercase followed by uppercase: `doViewUpdates` -> `do | View | Updates`
///   - uppercase-run followed by uppercase-then-lowercase:
///     `HTTPResponse` -> `HTTP | Response`,
///     `XMLHttpRequest` -> `XML | Http | Request`
///   - underscores and dots: `parse_html_tag` -> `parse | html | tag`,
///     `Foo.Bar` -> `Foo | Bar`
///
/// Numbers are NOT treated as boundaries (Foo123 stays together).
/// Empty components (e.g. leading/trailing underscores) are dropped.
pub(super) fn split_components(name: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut current = String::new();

    let chars: Vec<char> = name.chars().collect();
    let n = chars.len();

    for i in 0..n {
        let ch = chars[i];

        // Underscore / dot are hard boundaries, not included in any
        // component.
        if ch == '_' || ch == '.' {
            if !current.is_empty() {
                out.push(std::mem::take(&mut current));
            }
            continue;
        }

        if current.is_empty() {
            current.push(ch);
            continue;
        }

        let prev = chars[i - 1];

        // lowercase-or-digit -> uppercase transition (camelCase
        // boundary). Treating digits like lowercase here means
        // `foo123Bar` splits at the `B` (boundary between digit `3`
        // and uppercase `B`), giving [foo123, Bar]. Without this,
        // `B` wouldn't split (prev `3` is neither lowercase nor
        // uppercase), and the symbol would stay glued. We do NOT
        // split before/after digits in other directions (`Foo123`
        // stays together — the "acronym-aware" preset doesn't split
        // on digit boundaries, only across them).
        let lc_uc = (prev.is_ascii_lowercase() || prev.is_ascii_digit()) && ch.is_ascii_uppercase();
        // uppercase-run ending: previous char was uppercase, current
        // is uppercase, AND the NEXT char is lowercase. That marks
        // the boundary inside an acronym followed by a CamelWord —
        // e.g. `HTTPResponse` at position `P` (prev `T`, ch `P`,
        // next `R` is uppercase → stay together) … wait, that's
        // wrong. Let me redo: we want to split BEFORE the `R` in
        // `HTTPResponse` (prev=`P`, ch=`R`, next=`e`). So the
        // condition is: prev uppercase + ch uppercase + next
        // lowercase.
        let acronym_break = prev.is_ascii_uppercase()
            && ch.is_ascii_uppercase()
            && i + 1 < n
            && chars[i + 1].is_ascii_lowercase();

        if lc_uc || acronym_break {
            out.push(std::mem::take(&mut current));
        }
        current.push(ch);
    }

    if !current.is_empty() {
        out.push(current);
    }

    out
}

/// True iff `a` and `b` share a case-insensitive prefix of length
/// `MIN_STEM_LEN`. Both strings must be at least `MIN_STEM_LEN`
/// characters; otherwise the function returns false (we don't match
/// 1-3 char strings against anything — those are too generic).
///
/// Examples (MIN_STEM_LEN = 4):
///   shares_stem("view", "viewing")    -> true  (both >=4, share "view")
///   shares_stem("viewing", "viewed")  -> true  (share "view")
///   shares_stem("page", "pages")      -> true  (share "page")
///   shares_stem("vie",  "viewing")    -> false ("vie" < MIN_STEM_LEN)
///   shares_stem("view", "review")     -> false (different prefixes)
pub(super) fn shares_stem(a: &str, b: &str) -> bool {
    if a.len() < MIN_STEM_LEN || b.len() < MIN_STEM_LEN {
        return false;
    }
    let a_prefix: String = a.chars().take(MIN_STEM_LEN).collect();
    let b_prefix: String = b.chars().take(MIN_STEM_LEN).collect();
    a_prefix.eq_ignore_ascii_case(&b_prefix)
}
