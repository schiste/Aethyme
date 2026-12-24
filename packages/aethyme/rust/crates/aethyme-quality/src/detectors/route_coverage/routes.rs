//! Finding route declarations.

use super::{RouteCoverageDetector, patterns};
use crate::walk::{py_suffix, read_file_safe, rglob_all, should_skip_file};
use std::path::{Path, PathBuf};

pub(super) struct RouteDefinition {
    pub(super) method: String,
    pub(super) path: String,
    pub(super) file: PathBuf,
    pub(super) line: usize,
}

impl RouteCoverageDetector {
    pub(super) fn find_routes(&self, repo_path: &Path) -> Vec<RouteDefinition> {
        let patterns = patterns();
        let mut routes = Vec::new();

        for entry in rglob_all(repo_path) {
            if !entry.is_file {
                continue;
            }
            if should_skip_file(&entry.path) {
                continue;
            }
            let suffix = py_suffix(&entry.path);

            if suffix == ".py" {
                let Some(content) = read_file_safe(&entry.path) else {
                    continue;
                };
                if content.is_empty() {
                    continue;
                }
                for (line_num, line) in content.split('\n').enumerate() {
                    let line_num = line_num + 1;
                    // FastAPI routes (first, like the Python order).
                    if let Some(caps) = patterns.fastapi.captures(line) {
                        routes.push(RouteDefinition {
                            method: caps[2].to_uppercase(),
                            path: caps[3].to_string(),
                            file: entry.path.clone(),
                            line: line_num,
                        });
                    }
                    // Flask routes: one route per listed method.
                    if let Some(caps) = patterns.flask.captures(line) {
                        for method in caps[2].split(',') {
                            let method = method.trim_matches(|c| c == ' ' || c == '"' || c == '\'');
                            routes.push(RouteDefinition {
                                method: method.to_uppercase(),
                                path: caps[1].to_string(),
                                file: entry.path.clone(),
                                line: line_num,
                            });
                        }
                    }
                }
            } else if suffix == ".ts" || suffix == ".js" {
                let Some(content) = read_file_safe(&entry.path) else {
                    continue;
                };
                if content.is_empty() {
                    continue;
                }
                for (line_num, line) in content.split('\n').enumerate() {
                    let line_num = line_num + 1;
                    if let Some(caps) = patterns.express.captures(line) {
                        routes.push(RouteDefinition {
                            method: caps[2].to_uppercase(),
                            path: caps[3].to_string(),
                            file: entry.path.clone(),
                            line: line_num,
                        });
                    }
                }
            }
        }

        routes
    }
}
