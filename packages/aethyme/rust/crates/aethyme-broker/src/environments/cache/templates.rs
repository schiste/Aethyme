//! Looking up cached templates.

use super::{TEMPLATES, TemplateMarker, repository_dir, short};
use crate::environments::lifecycle::Lifecycle;
use std::path::PathBuf;

impl Lifecycle {
    /// The marker and exclusive key of one template digest.
    pub(super) fn template_marker(
        &self,
        repository: &str,
        component: &str,
        digest: &str,
    ) -> (PathBuf, String) {
        let marker = self
            .cache_root()
            .join(TEMPLATES)
            .join(repository_dir(repository))
            .join(component)
            .join(format!("{}.json", short(digest)));
        let key = format!("aethyme-env-template:{repository}:{component}:{digest}");
        (marker, key)
    }

    /// Whether the template for `digest` is published.
    pub fn template_exists(&self, repository: &str, component: &str, digest: &str) -> bool {
        self.template_marker(repository, component, digest)
            .0
            .is_file()
    }

    /// The newest published template of a component other than `except`, with
    /// its full digest: what a prebuild can derive the next one from.
    pub fn newest_template(
        &self,
        repository: &str,
        component: &str,
        except: Option<&str>,
    ) -> Option<(TemplateMarker, String)> {
        let directory = self
            .cache_root()
            .join(TEMPLATES)
            .join(repository_dir(repository))
            .join(component);
        std::fs::read_dir(directory)
            .ok()?
            .flatten()
            .filter_map(|entry| {
                let marker: TemplateMarker =
                    serde_json::from_slice(&std::fs::read(entry.path()).ok()?).ok()?;
                let digest = marker.key.rsplit_once(':')?.1.to_string();
                (digest.len() == 64 && Some(digest.as_str()) != except).then_some((marker, digest))
            })
            .max_by(|(a, _), (b, _)| a.created_at.cmp(&b.created_at).then(a.key.cmp(&b.key)))
    }
}
