//! Tests paired with a source file by naming convention.

use super::{FileClass, ImportQuery};

impl<'a> ImportQuery<'a> {
    /// Test files whose name pairs with `target`'s.
    pub(super) fn siblings(&self, target: u32) -> Vec<u32> {
        let file = &self.map.files[target as usize];
        if file.class == FileClass::Test || file.class == FileClass::Doc {
            return Vec::new();
        }
        let path = file.path.as_str();
        let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
        let Some((stem, ext)) = name.rsplit_once('.') else {
            return Vec::new();
        };
        let mut candidates: Vec<String> = Vec::new();
        let join = |directory: &str, file_name: String| {
            if directory.is_empty() {
                file_name
            } else {
                format!("{directory}/{file_name}")
            }
        };
        match ext {
            "py" => {
                for directory in [
                    dir.to_string(),
                    join(dir, "tests".into()),
                    join(dir, "test".into()),
                ] {
                    candidates.push(join(&directory, format!("test_{stem}.py")));
                    candidates.push(join(&directory, format!("{stem}_test.py")));
                }
            }
            "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "mts" | "cts" => {
                for directory in [
                    dir.to_string(),
                    join(dir, "__tests__".into()),
                    join(dir, "tests".into()),
                ] {
                    for marker in ["test", "spec"] {
                        for test_ext in ["ts", "tsx", "js", "jsx", "mjs", "mts"] {
                            candidates
                                .push(join(&directory, format!("{stem}.{marker}.{test_ext}")));
                        }
                    }
                }
            }
            _ => {}
        }
        candidates
            .iter()
            .filter_map(|candidate| self.map.file_index(candidate))
            .map(|index| index as u32)
            .filter(|index| self.class(*index) == FileClass::Test)
            .collect()
    }
}
