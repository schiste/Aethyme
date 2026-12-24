//! Fan-in and cycle membership of the built graph.

use super::Graph;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

impl Graph {
    // Compute incoming edges and strongly connected components once rather
    // than traversing the entire graph for every file.
    pub(super) fn index(&mut self) {
        let mut reverse: BTreeMap<PathBuf, BTreeSet<PathBuf>> = self
            .edges
            .keys()
            .map(|p| (p.clone(), BTreeSet::new()))
            .collect();
        for (from, targets) in &self.edges {
            for target in targets {
                reverse
                    .entry(target.clone())
                    .or_default()
                    .insert(from.clone());
            }
        }
        self.fan_in = reverse.iter().map(|(p, v)| (p.clone(), v.len())).collect();
        let mut visited = BTreeSet::new();
        let mut order = Vec::new();
        for start in self.edges.keys() {
            let mut stack = vec![(start.clone(), false)];
            while let Some((node, done)) = stack.pop() {
                if done {
                    order.push(node);
                    continue;
                }
                if !visited.insert(node.clone()) {
                    continue;
                }
                stack.push((node.clone(), true));
                stack.extend(
                    self.edges
                        .get(&node)
                        .into_iter()
                        .flatten()
                        .map(|n| (n.clone(), false)),
                );
            }
        }
        visited.clear();
        while let Some(start) = order.pop() {
            if visited.contains(&start) {
                continue;
            }
            let mut component = Vec::new();
            let mut stack = vec![start];
            while let Some(node) = stack.pop() {
                if !visited.insert(node.clone()) {
                    continue;
                }
                stack.extend(reverse.get(&node).into_iter().flatten().cloned());
                component.push(node);
            }
            if component.len() > 1 {
                self.cycle_members.extend(component);
            }
        }
    }

    pub fn fan_in(&self, file: &Path) -> usize {
        self.fan_in.get(file).copied().unwrap_or(0)
    }

    pub fn in_cycle(&self, file: &Path) -> bool {
        self.cycle_members.contains(file)
    }
}
