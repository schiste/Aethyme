//! Finding the file a path stands for.

use super::*;

impl<'a> Resolver<'a> {
    pub(in crate::import_map) fn file(&self, path: &str) -> Option<u32> {
        self.index.get(path).copied()
    }

    /// Extension and `index` probing of an extensionless or `.js`-spelled base.
    pub(in crate::import_map) fn probe(&self, base: &str) -> Option<u32> {
        if let Some(found) = self.file(base) {
            return Some(found);
        }
        for (written, real) in [
            (".js", [".ts", ".tsx", ".jsx"].as_slice()),
            (".jsx", [".tsx"].as_slice()),
            (".mjs", [".mts"].as_slice()),
            (".cjs", [".cts"].as_slice()),
        ] {
            if let Some(stem) = base.strip_suffix(written) {
                for candidate in real {
                    if let Some(found) = self.file(&format!("{stem}{candidate}")) {
                        return Some(found);
                    }
                }
            }
        }
        for candidate in TS_EXTENSIONS {
            if let Some(found) = self.file(&format!("{base}{candidate}")) {
                return Some(found);
            }
        }
        for candidate in TS_EXTENSIONS {
            if let Some(found) = self.file(&format!("{base}/index{candidate}")) {
                return Some(found);
            }
        }
        None
    }

    /// A package entry as `package.json` names it: the file itself, or its
    /// source when the field points at build output.
    pub(in crate::import_map) fn probe_entry(&self, path: &str) -> Option<u32> {
        let path = normalize(path)?;
        if let Some(found) = self.probe(&path) {
            return Some(found);
        }
        if let Some(stem) = path.strip_suffix(".d.ts")
            && let Some(found) = self.probe(stem)
        {
            return Some(found);
        }
        let parts: Vec<&str> = path.split('/').collect();
        for (position, part) in parts.iter().enumerate() {
            if matches!(*part, "dist" | "lib" | "build" | "out" | "esm" | "cjs") {
                let mut mapped = parts.clone();
                mapped[position] = "src";
                let candidate = mapped.join("/");
                if let Some(found) = self.probe(&candidate) {
                    return Some(found);
                }
                if let Some(stem) = candidate.strip_suffix(".d.ts")
                    && let Some(found) = self.probe(stem)
                {
                    return Some(found);
                }
            }
        }
        None
    }
}
