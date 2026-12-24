//! Importers, tests and docs of one path, nearest first.

use std::collections::HashSet;

use super::{
    BARREL_DEPTH, EdgeKind, FileClass, ImportQuery, Lang, MAX_RELATED_PER_LIST,
    MAX_TRANSITIVE_HOPS, MAX_TRANSITIVE_VISITS, Related, RelatedHit, reached_rank, reason_rank,
    scope_wide_kind,
};

impl<'a> ImportQuery<'a> {
    /// Importers, tests and docs of `path`, with barrels made transparent.
    pub fn related(&self, path: &str) -> Related {
        let Some(target) = self.map.file_index(path) else {
            return Related {
                path: path.to_string(),
                known: false,
                language: None,
                importers: Vec::new(),
                tests: Vec::new(),
                docs: Vec::new(),
                importers_total: 0,
                tests_total: 0,
                docs_total: 0,
                truncated: false,
                scope_wide: None,
            };
        };
        let target = target as u32;
        let language = self.map.files[target as usize].lang;

        // Code importers of `target`, directly and through barrels.
        let mut code: Vec<(u32, &'static str, Option<u32>)> = Vec::new();
        let mut test_hits: Vec<(u32, &'static str, Option<u32>)> = Vec::new();
        let mut docs: Vec<RelatedHit> = Vec::new();
        let mut seen: HashSet<u32> = HashSet::new();
        seen.insert(target);
        // Barrels already followed: a file may import `current` through one
        // edge kind (a type-only re-export) and re-export it through another.
        let mut followed: HashSet<u32> = HashSet::new();
        // (file, via barrel, depth)
        let mut frontier: Vec<(u32, Option<u32>, usize)> = vec![(target, None, 0)];
        while let Some((current, via, depth)) = frontier.pop() {
            // Scripts and tests read manifests and tool configuration for
            // incidental reasons (a version, a path, a script name), so a
            // string literal naming one says little about what a change to it
            // affects. Those files are reported as `scope_wide` instead.
            let incidental_reads = scope_wide_kind(self.path(current)).is_some();
            for (source, kind) in &self.inbound[current as usize] {
                if incidental_reads && *kind == EdgeKind::DataRef {
                    continue;
                }
                let source = *source;
                match (self.class(source), kind) {
                    (FileClass::Doc, EdgeKind::DocLink) => {
                        if current == target && seen.insert(source) {
                            docs.push(RelatedHit {
                                path: self.path(source).to_string(),
                                reason: "doc_link".into(),
                                via: None,
                                reached: "import".into(),
                            });
                        }
                    }
                    (_, EdgeKind::DocLink) => {}
                    (FileClass::Test, kind) => {
                        if seen.insert(source) {
                            let reason = match (kind, via) {
                                (EdgeKind::DataRef, _) => "data",
                                (EdgeKind::Mock, _) => "mock",
                                (_, None) => "direct",
                                (_, Some(_)) => "barrel",
                            };
                            test_hits.push((source, reason, via));
                        }
                    }
                    (_, kind) => {
                        if seen.insert(source) {
                            let reason = match (kind, via) {
                                (EdgeKind::DataRef, _) => "data",
                                (_, Some(_)) => "barrel",
                                (_, None) => "direct",
                            };
                            code.push((source, reason, via));
                        }
                        // A file that re-exports what it imports lets its own
                        // importers reach `current`.
                        if *kind == EdgeKind::Reexport
                            && depth < BARREL_DEPTH
                            && followed.insert(source)
                        {
                            frontier.push((source, Some(source), depth + 1));
                        }
                    }
                }
            }
        }

        // Two hops: tests of the direct (non-barrel) code importers.
        // Import-reached importers first, so a test that is reachable both
        // ways is credited to the import path.
        let data_importers: HashSet<u32> = code
            .iter()
            .filter(|(_, reason, _)| *reason == "data")
            .map(|(index, _, _)| *index)
            .collect();
        let mut direct_code: Vec<u32> = code.iter().map(|(index, _, _)| *index).collect();
        direct_code.sort_by_key(|index| data_importers.contains(index));
        // One walk over every importer, nearest first. A test that imports a
        // reached file is `two_hop` when that file is a direct importer (or
        // re-exports one) and `transitive` beyond, the way a test runner's own
        // "related" selection follows imports to any depth.
        // Python stays at two hops: its importers beyond that are mostly
        // package hubs and `__init__` re-exports, which pytest's own impact
        // selection does not follow either (measured on replayed pull
        // requests: depth 3+ added tests with no CI selection).
        let max_hops = if language == Lang::Python {
            0
        } else {
            MAX_TRANSITIVE_HOPS
        };
        let mut walked: HashSet<u32> = HashSet::new();
        let mut visits = 0usize;
        for importer in direct_code {
            if !walked.insert(importer) {
                continue;
            }
            let mut inner: Vec<(u32, usize, usize)> = vec![(importer, 0, 0)];
            let mut cursor = 0;
            while cursor < inner.len() {
                let (current, hops, barrels) = inner[cursor];
                cursor += 1;
                visits += 1;
                if visits > MAX_TRANSITIVE_VISITS {
                    break;
                }
                for (source, kind) in &self.inbound[current as usize] {
                    if *kind == EdgeKind::DocLink {
                        continue;
                    }
                    if self.class(*source) == FileClass::Test {
                        if seen.insert(*source) {
                            let reason = if hops == 0 { "two_hop" } else { "transitive" };
                            test_hits.push((*source, reason, Some(importer)));
                        }
                    } else if *kind != EdgeKind::DataRef && !walked.contains(source) {
                        let reexport = *kind == EdgeKind::Reexport;
                        let (hops, barrels) = if reexport {
                            (hops, barrels + 1)
                        } else {
                            (hops + 1, barrels)
                        };
                        if barrels <= BARREL_DEPTH && hops <= max_hops && walked.insert(*source) {
                            inner.push((*source, hops, barrels));
                        }
                    }
                }
            }
        }

        // Naming-convention siblings: foo.ts <-> foo.test.ts, x.py <-> tests/test_x.py.
        for sibling in self.siblings(target) {
            if seen.insert(sibling) {
                test_hits.push((sibling, "sibling", None));
            }
        }

        let hit = |(index, reason, via): (u32, &'static str, Option<u32>)| RelatedHit {
            path: self.path(index).to_string(),
            reason: reason.to_string(),
            via: via.map(|barrel| self.path(barrel).to_string()),
            reached: match (reason, via) {
                ("data", _) => "data",
                ("two_hop" | "transitive", Some(importer))
                    if data_importers.contains(&importer) =>
                {
                    "data_2hop"
                }
                _ => "import",
            }
            .to_string(),
        };
        let rank = reason_rank;
        // Nearest first: import distance, then how much of the directory path
        // the file shares with the target, then the path for a stable order.
        let proximity = |candidate: &str| {
            std::cmp::Reverse(
                candidate
                    .split('/')
                    .zip(path.split('/'))
                    .take_while(|(a, b)| a == b)
                    .count(),
            )
        };
        // Two hops through a reader that names many data files say less than
        // through one that names a few: the wide reader is a registry, and
        // most of what imports it does not exercise this file.
        let breadth = |reason: &str, via: Option<u32>| -> u32 {
            match (reason, via) {
                ("two_hop", Some(reader)) => (1 + self.data_reads[reader as usize]).ilog2(),
                _ => 0,
            }
        };
        let order = |a: &(RelatedHit, u32), b: &(RelatedHit, u32)| {
            (
                reached_rank(&a.0.reached),
                rank(&a.0.reason),
                a.1,
                proximity(&a.0.path),
                &a.0.path,
            )
                .cmp(&(
                    reached_rank(&b.0.reached),
                    rank(&b.0.reason),
                    b.1,
                    proximity(&b.0.path),
                    &b.0.path,
                ))
        };
        let sorted = |hits: Vec<(u32, &'static str, Option<u32>)>| -> Vec<RelatedHit> {
            let mut keyed: Vec<(RelatedHit, u32)> = hits
                .into_iter()
                .map(|candidate| {
                    let width = breadth(candidate.1, candidate.2);
                    (hit(candidate), width)
                })
                .collect();
            keyed.sort_by(order);
            keyed.into_iter().map(|(hit, _)| hit).collect()
        };
        let mut importers: Vec<RelatedHit> = sorted(code);
        let mut tests: Vec<RelatedHit> = sorted(test_hits);
        docs.sort_by(|a, b| a.path.cmp(&b.path));
        let (importers_total, tests_total, docs_total) = (importers.len(), tests.len(), docs.len());
        importers.truncate(MAX_RELATED_PER_LIST);
        tests.truncate(MAX_RELATED_PER_LIST);
        docs.truncate(MAX_RELATED_PER_LIST);
        let truncated = importers_total > MAX_RELATED_PER_LIST
            || tests_total > MAX_RELATED_PER_LIST
            || docs_total > MAX_RELATED_PER_LIST;
        Related {
            path: path.to_string(),
            known: true,
            language: Some(language.as_str().to_string()),
            importers,
            tests,
            docs,
            importers_total,
            tests_total,
            docs_total,
            truncated,
            scope_wide: self.scope_wide(path),
        }
    }
}
