//! Writing a map into the graph store.

use super::*;

impl StageProfiler {
    pub(super) fn report(&self) {
        if !self.enabled {
            return;
        }
        let total = self.started_at.elapsed();
        let mut top_line = format!("[profile] {}: ", self.command);
        let mut first_top = true;
        let mut subs_by_parent: std::collections::BTreeMap<String, Vec<(String, u128)>> =
            std::collections::BTreeMap::new();

        for entry in &self.stages {
            match entry {
                StageEntry::Top { name, ms } => {
                    if !first_top {
                        top_line.push(' ');
                    }
                    first_top = false;
                    top_line.push_str(name);
                    top_line.push('=');
                    top_line.push_str(&format!("{ms}ms"));
                }
                StageEntry::Sub { parent, name, ms } => {
                    subs_by_parent
                        .entry(parent.clone())
                        .or_default()
                        .push((name.clone(), *ms));
                }
            }
        }
        top_line.push_str(&format!(" total={}ms", total.as_millis()));
        eprintln!("{top_line}");

        for (parent, subs) in subs_by_parent {
            let mut sub_line = format!("[profile]   {parent}.* :");
            for (name, ms) in subs {
                sub_line.push(' ');
                sub_line.push_str(&name);
                sub_line.push('=');
                sub_line.push_str(&format!("{ms}ms"));
            }
            eprintln!("{sub_line}");
        }
    }
}
