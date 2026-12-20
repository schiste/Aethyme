//! Bounded traversal of the visible catalogue only. Paths never bridge a hidden node.
use super::*;
use std::collections::VecDeque;

const MAX_VISITS: usize = 256;
const MAX_LINKS: usize = 4096;

#[derive(Default)]
pub(super) struct Walk {
    pub via: BTreeMap<usize, (usize, usize, bool)>,
    pub truncated: bool,
}

pub(super) fn expand(c: &Catalog, seeds: &BTreeSet<usize>, op: &str) -> Walk {
    let _span = span("knowledge_links");
    let depth = match op {
        "neighborhood" => 1,
        "reading-list" => 2,
        "why" | "impact" => 4,
        _ => return Walk::default(),
    };
    let mut walk = Walk::default();
    if seeds.is_empty() {
        return walk;
    }
    let mut keys = BTreeMap::<&str, Vec<usize>>::new();
    for (i, f) in c.facts.iter().enumerate() {
        let v = &f.item;
        if !v.id.is_empty() {
            keys.entry(&v.id).or_default().push(i);
        }
        if !v.path.is_empty() && f.origin != "declared" {
            keys.entry(&v.path).or_default().push(i);
        }
    }
    let mut edges = BTreeMap::<usize, Vec<(usize, bool)>>::new();
    let mut budget = MAX_LINKS;
    'facts: for (i, f) in c.facts.iter().enumerate() {
        for target in &f.item.references {
            if budget == 0 {
                walk.truncated = true;
                break 'facts;
            }
            budget -= 1;
            for &j in keys.get(target.as_str()).into_iter().flatten() {
                if budget == 0 {
                    walk.truncated = true;
                    break 'facts;
                }
                budget -= 1;
                if i == j {
                    continue;
                }
                edges.entry(i).or_default().push((j, false));
                edges.entry(j).or_default().push((i, true));
            }
        }
    }
    let mut queue = VecDeque::new();
    let mut seen = BTreeSet::new();
    for &seed in seeds.iter().take(MAX_VISITS) {
        seen.insert(seed);
        queue.push_back((seed, 0));
    }
    walk.truncated |= seeds.len() > MAX_VISITS;
    while let Some((i, d)) = queue.pop_front() {
        if d >= depth {
            continue;
        }
        for &(j, incoming) in edges.get(&i).into_iter().flatten() {
            if seen.contains(&j) {
                continue;
            }
            if seen.len() >= MAX_VISITS {
                walk.truncated = true;
                return walk;
            }
            seen.insert(j);
            walk.via.insert(j, (i, d + 1, incoming));
            // Historical records remain discoverable without implying active dependencies.
            if !c.facts[j].item.historical {
                queue.push_back((j, d + 1));
            }
        }
    }
    walk
}

pub(super) fn explain(c: &Catalog, index: usize, walk: &Walk, row: &mut Value) {
    let Some(&(parent, depth, incoming)) = walk.via.get(&index) else {
        return;
    };
    let (from, to) = if incoming {
        (index, parent)
    } else {
        (parent, index)
    };
    let item = &c.facts[parent].item;
    let via = if item.id.is_empty() {
        &item.path
    } else {
        &item.id
    };
    let field = format!("edge:{}", c.facts[to].item.id);
    row["via"] = json!({"id":via.chars().take(128).collect::<String>(),"hops":depth,
        "direction":if incoming {"incoming"}else{"outgoing"},
        "relation":c.facts[from].item.fields.get(&field).map_or("references", String::as_str)});
}

#[cfg(test)]
mod tests;
