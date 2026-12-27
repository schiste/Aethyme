//! Which areas and files to start with.

use super::*;

/// Language-agnostic boilerplate lines to skip when describing entry points.
const BOILERPLATE: &[&str] = &[
    // PHP
    "<?php",
    "<?",
    "declare(strict_types",
    // JS/TS
    "'use strict'",
    "\"use strict\"",
    "Object.defineProperty(exports",
    // Python
    "#!/usr/bin/env python",
    "# -*- coding:",
    // Ruby
    "# frozen_string_literal:",
    // Rust
    "#![allow(",
    "#![deny(",
    "#![cfg(",
    // Go
    "//go:build",
    // Generic
    "/*",
    "*/",
];

/// Is this line boilerplate that should be skipped?
fn is_boilerplate(trimmed: &str) -> bool {
    if trimmed.is_empty() {
        return true;
    }
    // Direct prefix matches
    for pattern in BOILERPLATE {
        if trimmed.starts_with(pattern) {
            return true;
        }
    }
    // Comment-only lines (all languages)
    if trimmed.starts_with("//") || trimmed.starts_with('#') || trimmed.starts_with('*') {
        return true;
    }
    // Bare braces/parens
    if trimmed == "{" || trimmed == "}" || trimmed == "(" || trimmed == ")" {
        return true;
    }
    // Package/module declarations (Go, Java, Rust)
    if trimmed.starts_with("package ") || trimmed.starts_with("module ") {
        return true;
    }
    false
}

/// Describe a root-level entry point by reading past boilerplate.
/// Works across PHP, JS/TS, Python, Ruby, Rust, Go, Java.
pub(super) fn describe_entry_point(root: &Path, path: &str) -> String {
    let content = match fs::read_to_string(root.join(path)) {
        Ok(c) => c,
        Err(_) => return "source file".to_string(),
    };

    // Strategy 1: Look for doc comments (/** ... */, """ ... """, /// ..., # ...)
    if let Some(desc) = extract_doc_comment(&content) {
        return desc;
    }

    // Strategy 2: Look for Python/Ruby module docstring
    if let Some(desc) = extract_module_docstring(&content) {
        return desc;
    }

    // Strategy 3: First meaningful (non-boilerplate) line
    let meaningful = content
        .lines()
        .map(|l| l.trim())
        .find(|l| !is_boilerplate(l));

    if let Some(line) = meaningful {
        return line.chars().take(100).collect();
    }

    "source file".to_string()
}
