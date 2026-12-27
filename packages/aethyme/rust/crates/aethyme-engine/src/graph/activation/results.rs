//! Reading an activation map.

use super::*;

impl ActivationMap {
    pub fn activated_set(&self, min_activation: f64) -> std::collections::HashSet<String> {
        self.activations
            .iter()
            .filter(|node| node.activation >= min_activation)
            .map(|node| node.id.clone())
            .collect()
    }

    pub fn top_activated(&self, limit: usize) -> Vec<(String, f64)> {
        self.activations
            .iter()
            .take(limit)
            .map(|node| (node.id.clone(), node.activation))
            .collect()
    }
}
