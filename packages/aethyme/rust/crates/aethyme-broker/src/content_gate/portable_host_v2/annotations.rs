//! Validating native annotations.

use super::*;

// These annotations are host assertions. Validate bounds and shape without
// asserting their correspondence to the original CMS or authorizing publication.
pub(super) fn validate_native_annotations(
    projection: &Value,
    text: &str,
) -> Result<(), &'static str> {
    if projection
        .get("literal_text")
        .is_some_and(|v| !v.is_null() && !v.is_string())
    {
        return Err("invalid host literal text");
    }
    let mut counts = [None; 3];
    for (slot, key) in [(0, "headings"), (1, "link_destinations"), (2, "lists")] {
        if let Some(value) = projection.get(key).filter(|v| !v.is_null()) {
            let values = value.as_array().ok_or("invalid host observations")?;
            if values.len() > LIMIT {
                return Err("host observation limit exceeded");
            }
            if key == "link_destinations" && values.iter().any(|v| !v.is_string()) {
                return Err("invalid host links");
            }
            if key == "lists" {
                for list in values {
                    fields(list, &["item_count", "depth"], &[])?;
                    for field in ["item_count", "depth"] {
                        list[field]
                            .as_u64()
                            .and_then(|v| usize::try_from(v).ok())
                            .ok_or("invalid host list")?;
                    }
                }
            }
            counts[slot] = Some(values.len());
        }
    }
    let Some(native) = projection.get("native_source_map").filter(|v| !v.is_null()) else {
        return Ok(());
    };
    fields(
        native,
        &["spans"],
        &["heading_paths", "link_paths", "list_paths"],
    )?;
    let valid_path = |value: &Value| -> bool {
        value.as_array().is_some_and(|parts| {
            !parts.is_empty()
                && parts.len() <= 32
                && parts.iter().all(|part| {
                    part.as_str()
                        .is_some_and(|s| !s.is_empty() && s.len() <= 256)
                        || part.as_u64().is_some_and(|n| n <= 9_007_199_254_740_991)
                })
        })
    };
    for (key, count) in [
        ("heading_paths", counts[0]),
        ("link_paths", counts[1]),
        ("list_paths", counts[2]),
    ] {
        if let Some(value) = native.get(key).filter(|v| !v.is_null()) {
            let paths = value.as_array().ok_or("invalid native paths")?;
            if paths.len() > LIMIT
                || Some(paths.len()) != count
                || paths
                    .iter()
                    .any(|path| !path.is_null() && !valid_path(path))
            {
                return Err("invalid native paths");
            }
        }
    }
    let spans = native["spans"].as_array().ok_or("invalid native spans")?;
    if spans.len() > LIMIT {
        return Err("native span limit exceeded");
    }
    let mut previous_end = 0usize;
    for span in spans {
        fields(span, &["start", "end", "path"], &["utf16_start"])?;
        let start = span["start"]
            .as_u64()
            .and_then(|v| usize::try_from(v).ok())
            .ok_or("invalid native span")?;
        let end = span["end"]
            .as_u64()
            .and_then(|v| usize::try_from(v).ok())
            .ok_or("invalid native span")?;
        if start < previous_end || end <= start || !valid_path(&span["path"]) {
            return Err("invalid native span");
        }
        let segment = text.get(start..end).ok_or("invalid native span range")?;
        let offset = match span.get("utf16_start") {
            None => 0,
            Some(v) => v.as_u64().ok_or("invalid native UTF-16 offset")?,
        };
        if offset
            .checked_add(segment.encode_utf16().count() as u64)
            .is_none_or(|end| end > 9_007_199_254_740_991)
        {
            return Err("invalid native UTF-16 offset");
        }
        previous_end = end;
    }
    Ok(())
}
