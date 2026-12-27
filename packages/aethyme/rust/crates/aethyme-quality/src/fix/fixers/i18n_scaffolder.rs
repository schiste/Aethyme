//! Port of `src/autofixers/fixers/i18n_scaffolder.py`.
//!
//! Wraps hardcoded JSX text and string props in `t("...")` calls and
//! scaffolds the `useTranslation` import plus hook.

use crate::fix::fixers::base::Fixer;
use crate::walk;
use regex::Regex;
use std::path::{Path, PathBuf};

mod detection;
mod report;
mod rewrite;
#[cfg(test)]
use detection::py_islower;

const FIXABLE_SUFFIXES: [&str; 3] = [".tsx", ".jsx", ".vue"];

const CODE_INDICATORS: [&str; 14] = [
    "${", "{{", "{", "}", "(", ")", "function", "const", "let", "var", "===", "!==", "&&", "||",
];

const IMPORT_STATEMENT: &str = "import { useTranslation } from 'react-i18next';\n";
const HOOK_STATEMENT: &str = "\n  const { t } = useTranslation();\n";

pub struct I18nScaffolder {
    repo_path: PathBuf,
    jsx_text: Regex,
    string_literal: Regex,
    i18n_patterns: Vec<Regex>,
    camel_start: Regex,
    non_word: Regex,
    whitespace_run: Regex,
    first_import: Regex,
    component_head: Regex,
    open_brace: Regex,
}

impl I18nScaffolder {
    pub fn new(repo_path: &Path) -> Self {
        I18nScaffolder {
            repo_path: repo_path.to_path_buf(),
            jsx_text: Regex::new(r">\s*([A-Z][^<>{}\n]{3,50})\s*<").unwrap(),
            string_literal: Regex::new(
                r#"(?:title|label|placeholder|text|message|description|alt)\s*[=:]\s*["']([^"']{3,})["']"#,
            )
            .unwrap(),
            i18n_patterns: [
                r"\bt\s*\(",
                r"\btranslate\s*\(",
                r"\bi18n\b",
                r"\$t\s*\(",
                r"\bformatMessage\s*\(",
            ]
            .iter()
            .map(|p| Regex::new(p).unwrap())
            .collect(),
            camel_start: Regex::new(r"^[a-z]+[A-Z]").unwrap(),
            // NOTE on \w: CPython's \w for str patterns follows
            // str.isalnum(), which additionally covers Nl and No (e.g.
            // roman numerals, vulgar fractions); the regex crate's \w
            // is Alphabetic + M + Nd + Pc + Join_Control. The
            // difference only shows up on those exotic categories.
            non_word: Regex::new(r"[^\w\s]").unwrap(),
            whitespace_run: Regex::new(r"\s+").unwrap(),
            first_import: Regex::new(r"(?m)^import\s").unwrap(),
            component_head: Regex::new(
                r"(export\s+(?:default\s+)?function\s+\w+|const\s+\w+\s*=\s*\([^)]*\)\s*=>)",
            )
            .unwrap(),
            open_brace: Regex::new(r"\{").unwrap(),
        }
    }
}

impl Fixer for I18nScaffolder {
    fn fix_type(&self) -> &'static str {
        "i18n_scaffold"
    }

    fn can_fix(&self, file_path: &Path) -> bool {
        FIXABLE_SUFFIXES.contains(&walk::py_suffix(file_path).to_lowercase().as_str())
    }

    fn fix(&self, file_path: &Path, content: &str) -> Option<String> {
        if self.has_i18n(content) {
            return None;
        }
        let (new_content, changes_made) = self.fix_jsx_strings(content, file_path);
        if changes_made {
            Some(new_content)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fix::fixers::base::process_directory;
    use crate::testsupport::tmpdir;
    use std::fs;

    fn fixer() -> I18nScaffolder {
        I18nScaffolder::new(Path::new("/repo"))
    }

    #[test]
    fn can_fix_component_files() {
        let f = fixer();
        for name in ["Component.tsx", "Component.jsx", "Widget.vue", "A.TSX"] {
            assert!(f.can_fix(Path::new(name)), "{name}");
        }
        for name in ["README.md", "script.ts", "script.js"] {
            assert!(!f.can_fix(Path::new(name)), "{name}");
        }
    }

    #[test]
    fn generates_i18n_keys_from_jsx_text() {
        let f = fixer();
        let result = f
            .fix(
                Path::new("UserGreeting.tsx"),
                "\nexport function UserGreeting() {\n  return <h1>Welcome Back</h1>;\n}\n",
            )
            .unwrap();
        assert!(
            result.contains(r#"t("usergreeting.welcome_back")"#),
            "{result}"
        );
    }

    #[test]
    fn rewrites_string_props() {
        let f = fixer();
        let result = f
            .fix(
                Path::new("Component.tsx"),
                "\nexport function Component() {\n  return <Widget label=\"Welcome to our app\" />;\n}\n",
            )
            .unwrap();
        assert!(
            result.contains(r#"label={t("component.welcome_to_our_app")}"#),
            "{result}"
        );
    }

    #[test]
    fn skips_files_that_already_use_i18n() {
        let f = fixer();
        assert_eq!(
            f.fix(
                Path::new("Component.tsx"),
                "\nimport { useTranslation } from 'react-i18next';\n\nexport function Component() {\n  const { t } = useTranslation();\n  return <h1>{t('greeting')}</h1>;\n}\n",
            ),
            None
        );
        for marker in ["translate(", "i18n ", "$t(", "formatMessage("] {
            let content = format!("const x = {marker};\nreturn <h1>Some Plain Text</h1>;");
            assert_eq!(f.fix(Path::new("C.tsx"), &content), None, "{marker}");
        }
    }

    #[test]
    fn skips_code_like_strings() {
        let f = fixer();
        assert_eq!(
            f.fix(
                Path::new("Component.tsx"),
                "\nexport function Component() {\n  return <Widget label=\"camelCaseVariable\" />;\n}\n",
            ),
            None
        );
        // Underscores, lowercase-single-word, parens/braces, too short,
        // too long — all rejected.
        for text in [
            "snake_case_here",
            "lowercase",
            "Has (parens) here",
            "Has {braces} here",
            "ab",
            &"L".repeat(101),
        ] {
            assert!(f.is_likely_code(text), "{text}");
        }
        for text in ["Welcome Back", "Dashboard Home", "Hello, World!"] {
            assert!(!f.is_likely_code(text), "{text}");
        }
    }

    #[test]
    fn leading_whitespace_before_jsx_text_drops_the_replacement() {
        // The needle is rebuilt from the unstripped capture, but the
        // regex consumed the leading space outside the group, so the
        // needle is not a substring and the fix is silently skipped.
        let f = fixer();
        assert_eq!(f.fix(Path::new("C.tsx"), "<h1> Welcome Back </h1>"), None);
        // Without the leading space it applies.
        assert!(f.fix(Path::new("C.tsx"), "<h1>Welcome Back</h1>").is_some());
    }

    #[test]
    fn scaffolds_the_import_and_hook_when_imports_exist() {
        let f = fixer();
        let result = f
            .fix(
                Path::new("Panel.tsx"),
                "import React from 'react';\nexport function Panel() {\n  return <h1>Save Your Changes</h1>;\n}\n",
            )
            .unwrap();
        assert!(result.starts_with(IMPORT_STATEMENT), "{result}");
        assert!(result.contains(HOOK_STATEMENT), "{result}");
    }

    #[test]
    fn without_an_import_no_scaffolding_is_added() {
        let f = fixer();
        let result = f
            .fix(
                Path::new("Bare.tsx"),
                "export const a = <h1>No Import Here</h1>;\n",
            )
            .unwrap();
        assert!(!result.contains("useTranslation"), "{result}");
        assert!(result.contains(r#"{t("bare.no_import_here")}"#), "{result}");
    }

    #[test]
    fn arrow_components_get_the_hook_too() {
        let f = fixer();
        let result = f
            .fix(
                Path::new("Arrow.tsx"),
                "import React from 'react';\nconst Arrow = (props) => {\n  return <h1>Arrow Component Text</h1>;\n};\n",
            )
            .unwrap();
        assert!(result.contains(HOOK_STATEMENT), "{result}");
    }

    #[test]
    fn long_keys_are_truncated_to_four_segments() {
        let f = fixer();
        let key = f.generate_i18n_key(
            "One Two Three Four Five Six Seven Eight Nine Ten",
            Path::new("Ns.tsx"),
        );
        assert_eq!(key, "ns.one_two_three_four");
    }

    #[test]
    fn punctuation_is_stripped_from_keys() {
        let f = fixer();
        assert_eq!(
            f.generate_i18n_key("Hello, World!", Path::new("Greet.tsx")),
            "greet.hello_world"
        );
    }

    #[test]
    fn colon_style_props_produce_the_python_quirk() {
        // `old_literal.split("=")[0]` is the whole literal when there
        // is no "=", so the rewrite keeps the original text and appends
        // the call.
        let f = fixer();
        let result = f
            .fix(
                Path::new("Cfg.tsx"),
                "const o = { label: \"Some Plain Words\" };\n",
            )
            .unwrap();
        assert!(
            result.contains(r#"label: "Some Plain Words"={t("cfg.some_plain_words")}"#),
            "{result}"
        );
    }

    #[test]
    fn duplicate_texts_each_consume_one_occurrence() {
        let f = fixer();
        let result = f
            .fix(
                Path::new("Dup.jsx"),
                "<div><h1>Same Text Here</h1><h2>Same Text Here</h2></div>",
            )
            .unwrap();
        assert_eq!(result.matches(r#"{t("dup.same_text_here")}"#).count(), 2);
    }

    #[test]
    fn find_hardcoded_strings_reports_text_and_line() {
        let tmp = tmpdir("i18n-find");
        fs::write(
            tmp.join("Greeting.tsx"),
            "\nexport function Greeting() {\n  return <h1>Welcome Back</h1>;\n}\n",
        )
        .unwrap();
        let f = I18nScaffolder::new(&tmp);
        let hardcoded = f.find_hardcoded_strings();
        assert!(
            hardcoded
                .iter()
                .any(|h| h.2 == "Welcome Back" && h.3 == "jsx_text")
        );
        assert_eq!(hardcoded[0].0, "Greeting.tsx");
        assert_eq!(hardcoded[0].1, 3);
    }

    #[test]
    fn process_directory_walks_and_proposes() {
        let tmp = tmpdir("i18n-walk");
        fs::write(
            tmp.join("Panel.tsx"),
            "import React from 'react';\nexport function Panel() { return <h1>Save Your Work</h1>; }\n",
        )
        .unwrap();
        fs::write(tmp.join("skip.ts"), "<h1>Not Scanned Text</h1>").unwrap();
        let f = I18nScaffolder::new(&tmp);
        let fixes = process_directory(&f, &tmp);
        assert_eq!(fixes.len(), 1);
        assert_eq!(fixes[0].fix_type, "i18n_scaffold");
    }

    #[test]
    fn islower_matches_cpython() {
        assert!(py_islower("lowercase"));
        assert!(!py_islower("Mixed"));
        assert!(!py_islower("123"));
        assert!(py_islower("abc123"));
        assert!(!py_islower(""));
    }

    #[test]
    fn code_like_jsx_text_is_left_alone_and_a_bodiless_component_gets_no_hook() {
        let tmp = tmpdir("i18n-no-brace");
        let fixer = I18nScaffolder::new(&tmp);
        assert_eq!(
            fixer.fix(Path::new("A.tsx"), "<p>Snake_case_name</p>\n"),
            None
        );
        // The only component has no brace after its head to put a hook in.
        let fixed = fixer
            .fix(
                Path::new("A.tsx"),
                "import x from 'y';\n<Input label=\"Save your work\" />\nconst A = () => null;\n",
            )
            .unwrap();
        assert!(fixed.contains("{t(\"a.save_your_work\")}"), "{fixed}");
        assert!(!fixed.contains("useTranslation();"), "{fixed}");
    }

    #[test]
    fn the_report_skips_unreadable_translated_and_code_like_files() {
        let tmp = tmpdir("i18n-report-skips");
        fs::write(tmp.join("notes.md"), "<p>Plain prose here</p>\n").unwrap();
        fs::write(tmp.join("binary.tsx"), [0xff_u8, 0xfe]).unwrap();
        fs::write(
            tmp.join("Done.tsx"),
            "<h1>{t('done.title')}</h1>\n<p>Already handled here</p>\n",
        )
        .unwrap();
        fs::write(tmp.join("Code.tsx"), "<p>Snake_case_name</p>\n").unwrap();
        assert_eq!(I18nScaffolder::new(&tmp).find_hardcoded_strings(), vec![]);
    }
}
