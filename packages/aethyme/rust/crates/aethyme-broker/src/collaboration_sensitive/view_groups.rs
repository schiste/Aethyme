//! Grouping and validating view items.

use super::*;

#[derive(Debug)]
pub(super) struct ViewGroup {
    pub(super) relative_root: String,
    pub(super) items: Vec<FileItem>,
}

pub(super) struct LockedViewPin {
    pub(super) item: FileItem,
    pub(super) _file: File,
}

#[derive(Debug)]
pub(super) enum ViewBlock {
    Busy,
    Unclassified,
}

fn split_view_item(relative_path: &str) -> Option<(&str, &str)> {
    let suffix = relative_path.strip_prefix("views/")?;
    let (name, suffix) = suffix.split_once('/')?;
    if name.is_empty() || name == "." || name == ".." {
        return None;
    }
    Some((name, suffix))
}

pub(super) fn view_groups(items: &[FileItem]) -> (Vec<ViewGroup>, Vec<String>) {
    let mut grouped = BTreeMap::<String, Vec<FileItem>>::new();
    let mut unknown = Vec::new();
    for item in items {
        if item.relative_path == "views/" {
            continue;
        }
        if !item.relative_path.starts_with("views/") {
            continue;
        }
        let Some((name, _)) = split_view_item(&item.relative_path) else {
            unknown.push(item.relative_path.clone());
            continue;
        };
        grouped
            .entry(name.to_owned())
            .or_default()
            .push(item.clone());
    }
    let groups = grouped
        .into_iter()
        .map(|(name, mut items)| {
            items.sort_by(|left, right| left.relative_path.cmp(&right.relative_path));
            ViewGroup {
                relative_root: format!("views/{name}/"),
                items,
            }
        })
        .collect();
    (groups, unknown)
}

fn parse_generation_component(component: &str) -> Option<u64> {
    let number = component.strip_prefix("gen-")?.parse::<u64>().ok()?;
    (number > 0 && component == format!("gen-{number}")).then_some(number)
}

pub(super) fn validate_view_inventory(group: &ViewGroup) -> Result<BTreeSet<u64>, ()> {
    let mut generations = BTreeSet::new();
    let mut has_root = false;
    let mut has_current = false;
    let mut has_holds = false;
    let mut has_hold_entries = false;
    let mut generation_rows = BTreeSet::new();
    let mut pin_rows = BTreeSet::new();
    let mut manifest_rows = BTreeSet::new();
    let mut facts_rows = BTreeSet::new();

    for item in &group.items {
        let Some(relative) = item.relative_path.strip_prefix(&group.relative_root) else {
            return Err(());
        };
        if relative.is_empty() {
            if !is_directory_item(&item.relative_path) {
                return Err(());
            }
            has_root = true;
            continue;
        }
        let trimmed = relative.strip_suffix('/').unwrap_or(relative);
        let components = trimmed.split('/').collect::<Vec<_>>();
        if components
            .iter()
            .any(|part| part.is_empty() || *part == "." || *part == "..")
        {
            return Err(());
        }
        match components.as_slice() {
            ["CURRENT"] if !is_directory_item(&item.relative_path) => has_current = true,
            [".lifecycle.lock"] | [".build.lock"] | ["RETIRED"]
                if !is_directory_item(&item.relative_path) => {}
            ["holds"] if is_directory_item(&item.relative_path) => has_holds = true,
            ["holds", _] if !is_directory_item(&item.relative_path) => {
                has_hold_entries = true;
            }
            [generation] if is_directory_item(&item.relative_path) => {
                let number = parse_generation_component(generation).ok_or(())?;
                generations.insert(number);
                generation_rows.insert(number);
            }
            [generation, ".pin"] if !is_directory_item(&item.relative_path) => {
                let number = parse_generation_component(generation).ok_or(())?;
                generations.insert(number);
                pin_rows.insert(number);
            }
            [generation, "manifest.json"] if !is_directory_item(&item.relative_path) => {
                let number = parse_generation_component(generation).ok_or(())?;
                generations.insert(number);
                manifest_rows.insert(number);
            }
            [generation, "facts"] if is_directory_item(&item.relative_path) => {
                let number = parse_generation_component(generation).ok_or(())?;
                generations.insert(number);
                facts_rows.insert(number);
            }
            [generation, "facts", ..] if components.len() > 2 => {
                let number = parse_generation_component(generation).ok_or(())?;
                generations.insert(number);
            }
            _ => return Err(()),
        }
    }
    if !has_root || !has_current || generations.is_empty() || has_hold_entries && !has_holds {
        return Err(());
    }
    if generations.iter().any(|number| {
        !generation_rows.contains(number)
            || !pin_rows.contains(number)
            || !manifest_rows.contains(number)
            || !facts_rows.contains(number)
    }) {
        return Err(());
    }
    Ok(generations)
}
