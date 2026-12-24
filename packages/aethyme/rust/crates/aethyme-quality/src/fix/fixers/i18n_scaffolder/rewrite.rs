//! Keys and the rewrite of hardcoded strings.

use super::{HOOK_STATEMENT, I18nScaffolder, IMPORT_STATEMENT};
use crate::util::py_strip;
use std::path::Path;

impl I18nScaffolder {
    /// Port of `_generate_i18n_key`.
    pub(super) fn generate_i18n_key(&self, text: &str, file_path: &Path) -> String {
        let namespace = file_path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase();
        let lowered = text.to_lowercase();
        let key = self.non_word.replace_all(&lowered, "");
        let key = self.whitespace_run.replace_all(&key, "_").to_string();
        let key = if key.chars().count() > 40 {
            key.split('_').take(4).collect::<Vec<_>>().join("_")
        } else {
            key
        };
        format!("{namespace}.{key}")
    }

    /// Port of `_fix_jsx_strings`.
    pub(super) fn fix_jsx_strings(&self, content: &str, file_path: &Path) -> (String, bool) {
        let mut new_content = content.to_string();
        let mut changes_made = false;
        let mut replacements: Vec<(String, String)> = Vec::new();

        for caps in self.jsx_text.captures_iter(content) {
            let raw = caps.get(1).unwrap().as_str();
            let text = py_strip(raw);
            if self.is_likely_code(text) {
                continue;
            }
            let key = self.generate_i18n_key(text, file_path);
            // The needle is built from the UNSTRIPPED capture, while
            // the regex consumed surrounding whitespace OUTSIDE the
            // group. When the source had leading space (`> Text <`),
            // the reconstructed `>Text <` is not a substring and the
            // replacement is silently dropped below.
            replacements.push((format!(">{raw}<"), format!(">{{t(\"{key}\")}}<")));
        }

        for caps in self.string_literal.captures_iter(content) {
            let raw = caps.get(1).unwrap().as_str();
            let text = py_strip(raw);
            if self.is_likely_code(text) {
                continue;
            }
            let key = self.generate_i18n_key(text, file_path);
            let old_literal = caps.get(0).unwrap().as_str();
            // `old_literal.split("=")[0].strip()` — for a colon-style
            // property (`label: "x"`) there is no `=`, so this is the
            // WHOLE literal and the rewrite produces
            // `label: "x"={t("...")}`. Preserved.
            let prop_name = py_strip(old_literal.split('=').next().unwrap_or(""));
            replacements.push((
                old_literal.to_string(),
                format!("{prop_name}={{t(\"{key}\")}}"),
            ));
        }

        for (old, new) in &replacements {
            if !new_content.contains(old.as_str()) {
                continue;
            }
            new_content = new_content.replacen(old.as_str(), new, 1);
            changes_made = true;
        }

        if changes_made && new_content.contains("import") {
            if let Some(m) = self.first_import.find(&new_content)
                && !new_content.contains(IMPORT_STATEMENT)
            {
                let start = m.start();
                new_content = format!(
                    "{}{}{}",
                    &new_content[..start],
                    IMPORT_STATEMENT,
                    &new_content[start..]
                );
            }

            if let Some(m) = self.component_head.find(&new_content) {
                let start = m.end();
                if let Some(brace) = self.open_brace.find(&new_content[start..]) {
                    let pos = start + brace.end();
                    if !new_content.contains(HOOK_STATEMENT) {
                        new_content = format!(
                            "{}{}{}",
                            &new_content[..pos],
                            HOOK_STATEMENT,
                            &new_content[pos..]
                        );
                    }
                }
            }
        }

        (new_content, changes_made)
    }
}
