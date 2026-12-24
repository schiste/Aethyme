use super::*;

pub(super) fn parse_value(rest: &str) -> Result<String, &'static str> {
    let rest = rest.trim_start();
    let mut chars = rest.chars();
    match chars.next() {
        None => Ok(String::new()),
        Some('\'') => {
            let body: String = chars.collect();
            let Some(end) = body.find('\'') else {
                return Err("unterminated single quote");
            };
            trailing_is_comment(&body[end + 1..])?;
            Ok(body[..end].to_string())
        }
        Some('"') => {
            let mut value = String::new();
            let mut escaped = false;
            let mut closed_at = None;
            let body: Vec<char> = chars.collect();
            for (index, c) in body.iter().enumerate() {
                if escaped {
                    value.push(match c {
                        'n' => '\n',
                        't' => '\t',
                        'r' => '\r',
                        other => *other,
                    });
                    escaped = false;
                } else if *c == '\\' {
                    escaped = true;
                } else if *c == '"' {
                    closed_at = Some(index);
                    break;
                } else {
                    value.push(*c);
                }
            }
            let Some(end) = closed_at else {
                return Err("unterminated double quote");
            };
            let tail: String = body[end + 1..].iter().collect();
            trailing_is_comment(&tail)?;
            Ok(value)
        }
        Some(_) => {
            // Unquoted: a `#` after whitespace starts a comment.
            let mut value = rest;
            if let Some(position) = rest
                .char_indices()
                .find(|(index, c)| {
                    *c == '#' && rest[..*index].ends_with(|p: char| p.is_whitespace())
                })
                .map(|(index, _)| index)
            {
                value = &rest[..position];
            }
            Ok(value.trim_end().to_string())
        }
    }
}

pub(super) fn trailing_is_comment(tail: &str) -> Result<(), &'static str> {
    let tail = tail.trim_start();
    if tail.is_empty() || tail.starts_with('#') {
        Ok(())
    } else {
        Err("unexpected text after closing quote")
    }
}
