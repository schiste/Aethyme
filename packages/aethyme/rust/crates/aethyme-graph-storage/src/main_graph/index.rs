//! The reverse index of a map.

use std::collections::HashSet;

use super::{EdgeKind, FileClass, ImportMap, ImportQuery};

impl<'a> ImportQuery<'a> {
    pub(super) fn new(map: &'a ImportMap) -> Self {
        let mut inbound: Vec<Vec<(u32, EdgeKind)>> = vec![Vec::new(); map.files.len()];
        let mut data_reads = vec![0_u32; map.files.len()];
        for (source, file) in map.files.iter().enumerate() {
            let mut data_targets: HashSet<u32> = HashSet::new();
            for reference in &file.refs {
                for target in &reference.targets {
                    let list = &mut inbound[*target as usize];
                    let entry = (source as u32, reference.kind);
                    if !list.contains(&entry) {
                        list.push(entry);
                    }
                    if reference.kind == EdgeKind::DataRef {
                        data_targets.insert(*target);
                    }
                }
            }
            data_reads[source] = data_targets.len() as u32;
        }
        // A file that reads a data file and also imports the code is listed
        // by its import edge: data edges come last.
        for list in &mut inbound {
            list.sort_by_key(|(_, kind)| *kind == EdgeKind::DataRef);
        }
        Self {
            map,
            inbound,
            data_reads,
        }
    }

    pub fn map(&self) -> &ImportMap {
        self.map
    }

    pub(super) fn class(&self, index: u32) -> FileClass {
        self.map.files[index as usize].class
    }

    pub(super) fn path(&self, index: u32) -> &str {
        &self.map.files[index as usize].path
    }
}
