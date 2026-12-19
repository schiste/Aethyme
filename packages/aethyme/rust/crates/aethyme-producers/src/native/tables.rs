use super::*;

fn cells(line: &str) -> Vec<String> {
    let mut cell = String::new();
    let mut out = Vec::new();
    let mut escaped = false;
    for c in line.trim().trim_start_matches('|').chars() {
        if escaped {
            if c != '|' {
                cell.push('\\');
            }
            cell.push(c);
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == '|' {
            out.push(cell.trim().to_owned());
            cell.clear();
        } else {
            cell.push(c);
        }
    }
    if !cell.trim().is_empty() {
        out.push(cell.trim().to_owned());
    }
    out
}

pub(super) fn row(header: &mut Vec<String>, line: &str, mut item: Item) -> Option<Item> {
    let values = cells(line);
    if values.first().is_some_and(|v| v.eq_ignore_ascii_case("id")) {
        *header = values.iter().map(|s| s.to_ascii_lowercase()).collect();
        return None;
    }
    if header.len() != values.len()
        || values
            .first()
            .is_none_or(|v| v.is_empty() || v.trim_matches(['-', ':']).is_empty())
    {
        return None;
    }
    item.kind = "inventory";
    item.id = values[0].clone();
    item.fields = header.iter().cloned().zip(values).collect();
    item.title = item.fields.get("feature").unwrap_or(&item.id).clone();
    if let Some(owner) = item.fields.get("owner") {
        item.owner = Some(owner.clone());
    }
    Some(item)
}
