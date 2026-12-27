//! Port of `src/autofixers/fixers/selector_inserter.py`.
//!
//! Adds `data-ui` attributes to interactive JSX/Vue elements.

use crate::fix::fixers::base::Fixer;
use crate::walk;
use regex::Regex;
use std::path::{Path, PathBuf};

mod naming;
mod report;
mod rewrite;
#[cfg(test)]
use naming::kebab_from_camel;

const INTERACTIVE_ELEMENTS: [&str; 10] = [
    "button", "a", "input", "select", "textarea", "Button", "Link", "Input", "Select", "TextArea",
];

const FIXABLE_SUFFIXES: [&str; 5] = [".tsx", ".jsx", ".vue", ".ts", ".js"];

/// The attribute patterns consulted, in order, for the third segment of
/// the generated selector name. All require DOUBLE quotes, so
/// single-quoted attributes never contribute.
const ATTR_PATTERNS: [&str; 5] = [
    r#"type="([^"]+)""#,
    r#"name="([^"]+)""#,
    r#"id="([^"]+)""#,
    r#"className="([^"]+)""#,
    r#"class="([^"]+)""#,
];

pub struct SelectorInserter {
    repo_path: PathBuf,
    jsx_element: Regex,
    vue_template: Regex,
    attr_patterns: Vec<Regex>,
}

impl SelectorInserter {
    pub fn new(repo_path: &Path) -> Self {
        SelectorInserter {
            repo_path: repo_path.to_path_buf(),
            jsx_element: Regex::new(r"(?m)<([\w.]+)(\s+[^>]*?)?(/?>)").unwrap(),
            vue_template: Regex::new(r"(?s)<template>(.*?)</template>").unwrap(),
            attr_patterns: ATTR_PATTERNS
                .iter()
                .map(|p| Regex::new(p).unwrap())
                .collect(),
        }
    }
}

impl Fixer for SelectorInserter {
    fn fix_type(&self) -> &'static str {
        "selector_insert"
    }

    fn can_fix(&self, file_path: &Path) -> bool {
        FIXABLE_SUFFIXES.contains(&walk::py_suffix(file_path).to_lowercase().as_str())
    }

    /// Port of `fix`. Note the asymmetry the Python has and this
    /// preserves: `can_fix` lowercases the suffix, but the dispatch
    /// here compares the suffix VERBATIM, so a `.TSX` file passes the
    /// gate and is then silently not handled. `.ts` and `.js` are
    /// accepted by `can_fix` and never dispatched at all.
    fn fix(&self, file_path: &Path, content: &str) -> Option<String> {
        if !INTERACTIVE_ELEMENTS.iter().any(|e| content.contains(e)) {
            return None;
        }
        let suffix = walk::py_suffix(file_path);
        if suffix == ".tsx" || suffix == ".jsx" {
            let (new_content, changed) = self.fix_jsx(content, file_path)?;
            return if changed { Some(new_content) } else { None };
        }
        if suffix == ".vue" {
            let (new_content, changed) = self.fix_vue(content, file_path)?;
            return if changed { Some(new_content) } else { None };
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fix::fixers::base::process_directory;
    use crate::testsupport::tmpdir;
    use std::fs;

    fn fixer() -> SelectorInserter {
        SelectorInserter::new(Path::new("/repo"))
    }

    #[test]
    fn can_fix_component_files() {
        let f = fixer();
        for name in [
            "Button.tsx",
            "Form.jsx",
            "Component.vue",
            "a.ts",
            "a.js",
            "A.TSX",
        ] {
            assert!(f.can_fix(Path::new(name)), "{name}");
        }
        for name in ["utils.py", "README.md", "a"] {
            assert!(!f.can_fix(Path::new(name)), "{name}");
        }
    }

    #[test]
    fn adds_data_ui_to_buttons() {
        let f = fixer();
        let result = f
            .fix(
                Path::new("Button.tsx"),
                "export function MyButton() {\n  return <button onClick={handleClick}>Click</button>;\n}\n",
            )
            .unwrap();
        assert!(result.contains("data-ui="), "{result}");
    }

    #[test]
    fn generates_meaningful_selector_names() {
        let f = fixer();
        let result = f
            .fix(
                Path::new("LoginForm.tsx"),
                "\nexport function LoginForm() {\n  return <button type=\"submit\">Continue</button>;\n}\n",
            )
            .unwrap();
        assert!(
            result.contains(r#"data-ui="login-form-button-submit""#),
            "{result}"
        );
    }

    #[test]
    fn skips_elements_that_already_have_selectors() {
        let f = fixer();
        assert_eq!(
            f.fix(
                Path::new("Button.tsx"),
                r#"<button data-ui="my-button">Click</button>"#
            ),
            None
        );
        assert_eq!(
            f.fix(
                Path::new("Button.tsx"),
                r#"<button data-testid="my-button">Click</button>"#
            ),
            None
        );
    }

    #[test]
    fn skips_non_interactive_elements() {
        let f = fixer();
        assert_eq!(f.fix(Path::new("Widget.tsx"), "<div>Plain</div>"), None);
    }

    #[test]
    fn namespaced_components_use_the_last_segment() {
        let f = fixer();
        let result = f
            .fix(Path::new("Panel.tsx"), "<Foo.Button>Go</Foo.Button>")
            .unwrap();
        assert!(
            result.contains(r#"<Foo.Button data-ui="panel-button">"#),
            "{result}"
        );
    }

    #[test]
    fn index_files_drop_the_component_segment() {
        let f = fixer();
        let result = f
            .fix(Path::new("index.tsx"), "<button>Idx</button>")
            .unwrap();
        // parts == ["button"] -> the "element" filler is appended.
        assert!(result.contains(r#"data-ui="button-element""#), "{result}");
    }

    #[test]
    fn self_closing_elements_keep_their_slash() {
        let f = fixer();
        let result = f
            .fix(Path::new("Form.tsx"), r#"<input name="email" />"#)
            .unwrap();
        assert_eq!(
            result,
            r#"<input name="email" data-ui="form-input-email"/>"#
        );
    }

    #[test]
    fn single_quoted_attributes_do_not_contribute_a_segment() {
        // Every attribute pattern requires double quotes.
        let f = fixer();
        let result = f
            .fix(Path::new("Form.tsx"), "<input type='text' />")
            .unwrap();
        assert_eq!(result, r#"<input type='text' data-ui="form-input"/>"#);
    }

    #[test]
    fn class_values_drop_btn_prefixes_and_take_the_first_token() {
        let f = fixer();
        let result = f
            .fix(
                Path::new("Bar.tsx"),
                r#"<button className="btn-primary large">Go</button>"#,
            )
            .unwrap();
        assert!(
            result.contains(r#"data-ui="bar-button-primary""#),
            "{result}"
        );
    }

    #[test]
    fn selector_name_is_capped_at_three_segments() {
        let f = fixer();
        let result = f
            .fix(
                Path::new("VeryLongComponentName.tsx"),
                r#"<button id="save">Go</button>"#,
            )
            .unwrap();
        assert!(
            result.contains(r#"data-ui="very-long-component-name-button-save""#),
            "{result}"
        );
    }

    #[test]
    fn whitespace_only_attribute_value_skips_the_whole_file() {
        // Python raises IndexError from value.split()[0]; process_file
        // swallows it and the file is skipped.
        let f = fixer();
        assert_eq!(
            f.fix(Path::new("Bad.tsx"), "<button class=\" \">Go</button>"),
            None
        );
    }

    #[test]
    fn repeated_identical_elements_are_each_rewritten() {
        let f = fixer();
        let result = f
            .fix(
                Path::new("Dup.jsx"),
                "<button>Same</button>\n<button>Same</button>\n",
            )
            .unwrap();
        assert_eq!(
            result,
            "<button data-ui=\"dup-button\">Same</button>\n<button data-ui=\"dup-button\">Same</button>\n"
        );
    }

    #[test]
    fn vue_files_are_fixed_inside_the_template_block_only() {
        let f = fixer();
        let result = f
            .fix(
                Path::new("Widget.vue"),
                "<template>\n  <button>Go</button>\n</template>\n<script>const a = <button>x</button></script>\n",
            )
            .unwrap();
        assert_eq!(
            result,
            "<template>\n  <button data-ui=\"widget-button\">Go</button>\n</template>\n<script>const a = <button>x</button></script>\n"
        );
    }

    #[test]
    fn vue_without_a_template_block_is_untouched() {
        let f = fixer();
        assert_eq!(
            f.fix(
                Path::new("NoTemplate.vue"),
                "<script>const a = <button>x</button></script>"
            ),
            None
        );
    }

    #[test]
    fn ts_and_js_pass_can_fix_but_are_never_dispatched() {
        let f = fixer();
        assert!(f.can_fix(Path::new("a.ts")));
        assert_eq!(f.fix(Path::new("a.ts"), "<button>x</button>"), None);
        assert_eq!(f.fix(Path::new("a.js"), "<button>x</button>"), None);
        // Uppercase suffix: can_fix lowercases, fix does not.
        assert_eq!(f.fix(Path::new("A.TSX"), "<button>x</button>"), None);
    }

    #[test]
    fn find_missing_selectors_reports_file_line_and_element() {
        let tmp = tmpdir("selectors-find");
        fs::write(
            tmp.join("Component.tsx"),
            "\nexport function Component() {\n  return <button>Click</button>;\n}\n",
        )
        .unwrap();
        let f = SelectorInserter::new(&tmp);
        let missing = f.find_missing_selectors();
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].0, "Component.tsx");
        assert_eq!(missing[0].1, 3);
        assert_eq!(missing[0].2, "button");
    }

    #[test]
    fn process_directory_walks_and_proposes() {
        let tmp = tmpdir("selectors-walk");
        fs::write(tmp.join("Panel.tsx"), "<button>Go</button>").unwrap();
        fs::write(tmp.join("plain.py"), "<button>Go</button>").unwrap();
        let f = SelectorInserter::new(&tmp);
        let fixes = process_directory(&f, &tmp);
        assert_eq!(fixes.len(), 1);
        assert_eq!(fixes[0].fix_type, "selector_insert");
        assert!(fixes[0].file_path.ends_with("Panel.tsx"));
    }

    #[test]
    fn kebab_conversion_matches_the_python_regex() {
        assert_eq!(kebab_from_camel("LoginForm"), "login-form");
        assert_eq!(kebab_from_camel("ABC"), "a-b-c");
        assert_eq!(kebab_from_camel("lower"), "lower");
        assert_eq!(kebab_from_camel("aB"), "a-b");
        assert_eq!(kebab_from_camel(""), "");
    }

    #[test]
    fn a_vue_template_with_nothing_to_change_is_left_alone() {
        let content = "<template>\n  <div>hello</div>\n</template>\n";
        assert_eq!(fixer().fix(Path::new("View.vue"), content), None);
    }

    #[test]
    fn missing_selector_report_skips_what_it_cannot_or_need_not_read() {
        let tmp = tmpdir("selectors-skips");
        fs::write(tmp.join("notes.md"), "<button>Go</button>\n").unwrap();
        fs::write(tmp.join("binary.tsx"), [0xff_u8, 0xfe, 0x00]).unwrap();
        fs::write(
            tmp.join("View.tsx"),
            "<Card>x</Card>\n<button data-testid=\"go\">Go</button>\n<button>Stop</button>\n",
        )
        .unwrap();
        let missing = SelectorInserter::new(&tmp).find_missing_selectors();
        assert_eq!(missing.len(), 1, "{missing:?}");
        assert_eq!((missing[0].1, missing[0].2.as_str()), (3, "button"));
    }

    #[test]
    fn markup_without_interactive_elements_is_not_parsed() {
        assert_eq!(fixer().fix(Path::new("View.tsx"), "<div />\n"), None);
    }
}
