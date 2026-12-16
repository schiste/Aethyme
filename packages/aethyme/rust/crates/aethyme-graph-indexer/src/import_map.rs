//! Import/test/doc map extraction and resolution.
//!
//! This is the file-level companion to the symbol indexer: for every tracked
//! file of one commit it records which other files it imports, re-exports,
//! mocks or links to. It deliberately builds no symbols, fragments or
//! per-file artifacts, so a full build is dominated by reading blobs and
//! parsing import statements.
//!
//! The caller supplies the commit's tree ([`TreeEntry`]) and a
//! [`BlobReader`]; nothing here touches a working tree. A previous
//! [`ImportMap`] makes the build incremental: only blobs whose object id
//! changed are read and parsed, and every reference is then re-resolved from
//! the stored specifiers, so an added or deleted target is picked up without
//! re-reading its importers.
//!
//! Languages: TypeScript, TSX, JavaScript (ESM, CommonJS `require`, dynamic
//! `import()`, `vi.mock`/`jest.mock` and friends, `export ... from`,
//! re-exported bindings), Python (absolute, relative, function-local
//! imports) and Markdown (links and backticked repository paths). Code that
//! names a data file (a JSON import, or a string literal such as
//! `readFileSync('config/x.json')` or `Path(__file__).parent / 'x.json'`)
//! gets a [`EdgeKind::DataRef`] edge, but only when the literal resolves to a
//! tracked file. A literal that resolves to nothing is an edge to nothing: it
//! is kept as a specifier with no targets so that an overlay can resolve it
//! when the file appears, but it is never counted as an edge, as an unresolved
//! local reference or as an import. Resolution
//! follows `tsconfig*.json` `baseUrl`/`paths` (nearest wins, `extends`
//! followed), workspace packages from `package.json`, extension and `index`
//! probing, and Python source roots.
//!
//! Rust (`mod x;` with `#[path]`, `use` through `crate`, `self`, `super`,
//! sibling modules and workspace crates read from `Cargo.toml`) and PHP
//! (`use` through `composer.json` PSR-4 maps, constant `require`/`include`
//! paths) are read too. An external crate or class resolves to nothing.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::{Duration, Instant};

use aethyme_graph_storage::main_graph::{
    EdgeKind, FileClass, ImportMap, Lang, LanguageCoverage, MAIN_GRAPH_SCHEMA_VERSION, MapFile,
    RawRef,
};
use oxc_allocator::Allocator;
use oxc_ast::ast::{
    Argument, CallExpression, Expression, ImportDeclarationSpecifier, ImportExpression,
    ModuleExportName, Statement, StringLiteral, TemplateLiteral,
};
use oxc_ast_visit::{Visit, walk};
use oxc_parser::Parser;
use oxc_span::SourceType as OxcSourceType;
use rayon::prelude::*;
use ruff_python_ast::statement_visitor::{StatementVisitor, walk_stmt};
use ruff_python_ast::visitor::{Visitor as ExprVisitor, walk_expr};
use ruff_python_ast::{Expr, Stmt, StmtImport, StmtImportFrom};
use ruff_python_parser::parse_module;

mod lang_clock;
mod manifest_signature;
mod php_dynamic;
mod php_extract;
mod php_include;
mod php_model;
mod php_names;
mod rust_cargo;
mod rust_dirs;
mod rust_extract;
mod rust_items;
mod rust_model;
mod rust_nodes;
mod rust_paths;
mod rust_use;
mod rust_walk;

use lang_clock::LangClock;
pub use manifest_signature::{is_signed_manifest, manifest_signature};
use php_model::PhpModel;
use rust_model::RustModel;

/// A blob larger than this is listed in the map but not parsed (bundles,
/// generated code, lockfiles).
pub const MAX_PARSE_BYTES: u64 = 1 << 20;
/// Cumulative blob bytes held in memory while a chunk is extracted.
const CHUNK_BYTES: u64 = 32 << 20;
const CHUNK_FILES: usize = 4096;
const MAX_CONFIG_BYTES: u64 = 512 << 10;
const MAX_CONFIG_FILES: usize = 2000;
/// An overlay of at most this many parsed files is extracted on one thread.
const INLINE_EXTRACT_FILES: usize = 24;

/// One blob of the commit's tree.
#[derive(Debug, Clone)]
pub struct TreeEntry {
    pub path: String,
    pub oid: [u8; 20],
    pub size: u64,
}

/// Reads blob contents by object id, in order. Implemented over a long-lived
/// `git cat-file --batch`; a test double serves fixtures.
pub trait BlobReader {
    fn read_blobs(&mut self, oids: &[[u8; 20]]) -> Result<Vec<Vec<u8>>, String>;
}

#[derive(Debug, Clone)]
pub struct BuildOptions {
    /// Extra Python source roots (repository-relative directories), tried
    /// after the derived ones.
    pub python_roots: Vec<String>,
    /// Extraction threads. The default is 2: the builder runs in the
    /// background.
    pub threads: usize,
    /// Ignore the previous map even when it is usable.
    pub force_full: bool,
}

impl Default for BuildOptions {
    fn default() -> Self {
        Self {
            python_roots: Vec::new(),
            threads: 2,
            force_full: false,
        }
    }
}

/// What a build did and how long each part took.
#[derive(Debug, Clone, Default)]
pub struct BuildStats {
    pub files: usize,
    pub parsed_files: usize,
    pub files_reparsed: usize,
    pub files_reused: usize,
    pub edges: usize,
    pub unresolved_local: usize,
    /// Edges that point at a data file because code names its path.
    pub data_edges: usize,
    pub incremental: bool,
    /// Why a previous map was not reused, when one was offered.
    pub full_reason: Option<&'static str>,
    pub read: Duration,
    pub extract: Duration,
    pub resolve: Duration,
    /// Time on the Rust and PHP passes (extraction, module tree, resolution),
    /// summed over threads.
    pub rust: Duration,
    pub php: Duration,
    pub coverage: BTreeMap<String, LanguageCoverage>,
}

// --- classification -------------------------------------------------------

fn extension(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.').map_or("", |(_, ext)| ext)
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The parser a path is sent to.
pub fn lang_of(path: &str) -> Lang {
    let name = file_name(path);
    if name.ends_with(".min.js") || path.contains("/node_modules/") {
        return Lang::Unparsed;
    }
    match extension(path) {
        "ts" | "tsx" | "mts" | "cts" => Lang::TypeScript,
        "js" | "jsx" | "mjs" | "cjs" => Lang::JavaScript,
        "py" => Lang::Python,
        "rs" => Lang::Rust,
        "php" => Lang::Php,
        "md" | "mdx" => Lang::Markdown,
        _ => Lang::Unparsed,
    }
}

/// Role of a file: test, doc, source, config or other.
pub fn classify(path: &str, lang: Lang) -> FileClass {
    let name = file_name(path);
    let ext = extension(path);
    if matches!(ext, "md" | "mdx" | "rst") {
        return FileClass::Doc;
    }
    let code = matches!(
        lang,
        Lang::TypeScript | Lang::JavaScript | Lang::Python | Lang::Rust | Lang::Php
    );
    if code {
        let directory = path.rsplit_once('/').map_or("", |(directory, _)| directory);
        let in_test_dir = directory.split('/').any(|segment| {
            matches!(
                segment,
                "__tests__" | "tests" | "test" | "e2e" | "__e2e__" | "spec" | "specs" | "cypress"
            )
        });
        let named_test = name.contains(".test.")
            || name.contains(".spec.")
            || name.contains(".e2e.")
            || (ext == "py" && (name.starts_with("test_") || name.ends_with("_test.py")))
            || (ext == "rs" && (name == "tests.rs" || name.ends_with("_test.rs")))
            || (ext == "php" && name.ends_with("Test.php"));
        if name == "conftest.py" {
            return FileClass::Other;
        }
        if in_test_dir || named_test {
            return FileClass::Test;
        }
        return FileClass::Source;
    }
    if matches!(
        ext,
        "json" | "yml" | "yaml" | "toml" | "ini" | "cfg" | "env"
    ) {
        return FileClass::Config;
    }
    FileClass::Other
}

/// Whether a change to `path` changes how every other file resolves, so a map
/// built before it cannot be patched file by file.
pub fn affects_resolution(path: &str) -> bool {
    is_config_path(path) || is_python_root_marker(path)
}

fn is_config_path(path: &str) -> bool {
    let name = file_name(path);
    name == "package.json"
        || name == "Cargo.toml"
        || name == "composer.json"
        || ((name.starts_with("tsconfig") || name.starts_with("jsconfig"))
            && name.ends_with(".json"))
}

fn is_python_root_marker(path: &str) -> bool {
    matches!(
        file_name(path),
        "manage.py" | "pyproject.toml" | "setup.py" | "setup.cfg" | "pytest.ini" | "conftest.py"
    )
}

// --- extraction -----------------------------------------------------------

/// Longest specifier kept. Real module paths are far shorter; a longer one is
/// noise or an attempt to make resolution expensive.
const MAX_SPEC_BYTES: usize = 1024;

thread_local! {
    /// Whether the extraction running on this thread dropped a specifier for
    /// its length. Read through [`extract_refs_checked`].
    static DROPPED_LONG_SPEC: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// In `RawRef::names` of a Rust or PHP reference that should have named a file
/// of this repository (or a dependency it declares) and found nothing: a
/// missing module or include, a `#[path]` outside the package, a path whose
/// first segment nothing declares, a class under a PSR-4 prefix with no file.
/// A boundary check cannot call a file with such a reference clean.
pub const UNRESOLVED_LOCAL: &str = "unresolved-local";

fn set_unresolved_local(reference: &mut RawRef, flag: bool) {
    reference.names.retain(|name| name != UNRESOLVED_LOCAL);
    if flag {
        reference.names.push(UNRESOLVED_LOCAL.to_string());
    }
}

/// Mark the extraction running on this thread as incomplete: it read fewer
/// references than the file makes. See [`extract_refs_checked`].
pub(super) fn note_incomplete() {
    DROPPED_LONG_SPEC.with(|dropped| dropped.set(true));
}

fn push_ref(refs: &mut Vec<RawRef>, kind: EdgeKind, spec: &str, names: Vec<String>) {
    if spec.len() > MAX_SPEC_BYTES {
        DROPPED_LONG_SPEC.with(|dropped| dropped.set(true));
    }
    if spec.is_empty()
        || spec.len() > MAX_SPEC_BYTES
        || refs
            .iter()
            .any(|r| r.kind == kind && r.spec == spec && r.names == names)
    {
        return;
    }
    refs.push(RawRef {
        kind,
        spec: spec.to_string(),
        names,
        targets: Vec::new(),
    });
}

/// Deepest bracket nesting a file may have and still be parsed. The parsers
/// recurse per level, so a pathological file would overflow a thread's stack
/// and abort the whole process; real code stays far below this.
const MAX_NESTING: usize = 256;

/// Stack of each extraction thread, for the parsers' recursion.
const EXTRACT_STACK_BYTES: usize = 64 * 1024 * 1024;

/// Whether bracket nesting stays within [`MAX_NESTING`]. Quotes and comments
/// are not tracked: over-counting only skips a file that is hostile anyway.
fn nesting_within_limit(bytes: &[u8]) -> bool {
    let mut depth = 0_usize;
    for byte in bytes {
        match byte {
            b'(' | b'[' | b'{' => {
                depth += 1;
                if depth > MAX_NESTING {
                    return false;
                }
            }
            b')' | b']' | b'}' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    true
}

/// Extensions of the files a string literal may name to count as reading data.
const DATA_EXTENSIONS: [&str; 13] = [
    "json", "jsonc", "yml", "yaml", "toml", "csv", "tsv", "ndjson", "jsonl", "xml", "sql",
    "graphql", "gql",
];

/// Whether `text` mentions any data extension at all; a cheap gate so files
/// that cannot name a data file skip the string walk.
fn mentions_data_extension(text: &str) -> bool {
    DATA_EXTENSIONS
        .iter()
        .any(|ext| text.contains(&format!(".{ext}")))
}

/// A string literal that could be the path of a data file: a short single
/// token ending in a data extension, with no glob, placeholder or scheme.
fn is_data_path_literal(literal: &str) -> bool {
    literal.len() <= 200
        && !literal.contains(|c: char| {
            c.is_whitespace() || matches!(c, '*' | '{' | '}' | '$' | '?' | '#' | '\\' | '<' | '>')
        })
        && !literal.contains("://")
        && !literal.starts_with('/')
        && !literal.starts_with('@')
        && !literal.starts_with("node:")
        && literal
            .rsplit_once('.')
            .is_some_and(|(stem, ext)| !stem.is_empty() && DATA_EXTENSIONS.contains(&ext))
}

fn push_data_literal(refs: &mut Vec<RawRef>, literal: &str) {
    if is_data_path_literal(literal) {
        push_ref(refs, EdgeKind::DataRef, literal, Vec::new());
    }
}

/// A data-path literal that is also the specifier of an import is already an
/// import edge; drop the duplicate.
fn drop_duplicate_data_refs(refs: &mut Vec<RawRef>) {
    let specs: HashSet<String> = refs
        .iter()
        .filter(|reference| reference.kind != EdgeKind::DataRef)
        .map(|reference| reference.spec.clone())
        .collect();
    refs.retain(|reference| {
        reference.kind != EdgeKind::DataRef || !specs.contains(&reference.spec)
    });
}

/// [`extract_refs`], and whether the answer is incomplete: a specifier was
/// dropped for its length, or the file was skipped for its bracket nesting.
/// Either way the references of that file read as fewer than it makes, so a
/// caller that must not read "no import" as "clean" treats it as unknown.
pub fn extract_refs_checked(path: &str, lang: Lang, bytes: &[u8]) -> (Vec<RawRef>, bool) {
    DROPPED_LONG_SPEC.with(|dropped| dropped.set(false));
    let skipped_for_nesting = is_nesting_checked(lang) && !nesting_within_limit(bytes);
    let refs = extract_refs(path, lang, bytes);
    let dropped = DROPPED_LONG_SPEC.with(|dropped| dropped.replace(false));
    (refs, dropped || skipped_for_nesting)
}

/// The references one file makes, unresolved.
pub fn extract_refs(path: &str, lang: Lang, bytes: &[u8]) -> Vec<RawRef> {
    if is_nesting_checked(lang) && !nesting_within_limit(bytes) {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(bytes);
    match lang {
        Lang::TypeScript | Lang::JavaScript => extract_js(path, &text),
        Lang::Python => extract_python(&text),
        Lang::Rust => rust_extract::extract_rust(&text),
        Lang::Php => php_extract::extract_php(&text),
        Lang::Markdown => extract_markdown(&text),
        Lang::Unparsed => Vec::new(),
    }
}

/// Languages whose parsers recurse per bracket level.
fn is_nesting_checked(lang: Lang) -> bool {
    matches!(
        lang,
        Lang::TypeScript | Lang::JavaScript | Lang::Python | Lang::Rust | Lang::Php
    )
}

fn js_source_type(path: &str) -> OxcSourceType {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".ts") || lower.ends_with(".mts") || lower.ends_with(".cts") {
        return OxcSourceType::default().with_typescript(true);
    }
    if lower.ends_with(".tsx") {
        return OxcSourceType::default()
            .with_typescript(true)
            .with_jsx(true);
    }
    let mut source = OxcSourceType::default().with_jsx(true);
    if lower.ends_with(".cjs") {
        source = source.with_script(true);
    }
    source
}

struct JsCollector {
    refs: Vec<RawRef>,
}

fn string_of(expression: &Expression<'_>) -> Option<String> {
    match expression.without_parentheses() {
        Expression::StringLiteral(literal) => Some(literal.value.as_str().to_string()),
        Expression::TemplateLiteral(template)
            if template.expressions.is_empty() && template.quasis.len() == 1 =>
        {
            template.quasis[0]
                .value
                .cooked
                .as_ref()
                .map(|cooked| cooked.as_str().to_string())
        }
        _ => None,
    }
}

fn first_string_argument(call: &CallExpression<'_>) -> Option<String> {
    match call.arguments.first()? {
        Argument::SpreadElement(_) => None,
        argument => argument.as_expression().and_then(string_of),
    }
}

impl<'a> Visit<'a> for JsCollector {
    fn visit_string_literal(&mut self, literal: &StringLiteral<'a>) {
        push_data_literal(&mut self.refs, literal.value.as_str());
    }

    fn visit_template_literal(&mut self, template: &TemplateLiteral<'a>) {
        if template.expressions.is_empty()
            && template.quasis.len() == 1
            && let Some(cooked) = &template.quasis[0].value.cooked
        {
            push_data_literal(&mut self.refs, cooked.as_str());
        }
        walk::walk_template_literal(self, template);
    }

    fn visit_import_expression(&mut self, expression: &ImportExpression<'a>) {
        if let Some(spec) = string_of(&expression.source) {
            push_ref(&mut self.refs, EdgeKind::Dynamic, &spec, Vec::new());
        }
        walk::walk_import_expression(self, expression);
    }

    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        match call.callee.without_parentheses() {
            Expression::Identifier(identifier) if identifier.name.as_str() == "require" => {
                if let Some(spec) = first_string_argument(call) {
                    push_ref(&mut self.refs, EdgeKind::Import, &spec, Vec::new());
                }
            }
            Expression::StaticMemberExpression(member) => {
                let object = match member.object.without_parentheses() {
                    Expression::Identifier(identifier) => identifier.name.as_str(),
                    _ => "",
                };
                if matches!(object, "vi" | "jest" | "vitest")
                    && matches!(
                        member.property.name.as_str(),
                        "mock"
                            | "doMock"
                            | "unmock"
                            | "importActual"
                            | "importMock"
                            | "requireActual"
                            | "requireMock"
                    )
                    && let Some(spec) = first_string_argument(call)
                {
                    push_ref(&mut self.refs, EdgeKind::Mock, &spec, Vec::new());
                }
            }
            _ => {}
        }
        walk::walk_call_expression(self, call);
    }
}

fn extract_js(path: &str, text: &str) -> Vec<RawRef> {
    // Files with none of these words cannot hold a reference we extract.
    if !(text.contains("import")
        || text.contains("export")
        || text.contains("require")
        || mentions_data_extension(text))
    {
        return Vec::new();
    }
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, text, js_source_type(path)).parse();
    let mut refs = Vec::new();
    let mut exported_locals: HashSet<String> = HashSet::new();
    let mut imports: Vec<(usize, Vec<String>)> = Vec::new();
    for statement in &parsed.program.body {
        match statement {
            Statement::ImportDeclaration(import) => {
                let kind = if import.import_kind.is_type() {
                    EdgeKind::TypeImport
                } else {
                    EdgeKind::Import
                };
                let locals: Vec<String> = import
                    .specifiers
                    .iter()
                    .flatten()
                    .map(|specifier| match specifier {
                        ImportDeclarationSpecifier::ImportDefaultSpecifier(s) => {
                            s.local.name.as_str().to_string()
                        }
                        ImportDeclarationSpecifier::ImportNamespaceSpecifier(s) => {
                            s.local.name.as_str().to_string()
                        }
                        ImportDeclarationSpecifier::ImportSpecifier(s) => {
                            s.local.name.as_str().to_string()
                        }
                    })
                    .collect();
                push_ref(&mut refs, kind, import.source.value.as_str(), Vec::new());
                imports.push((refs.len(), locals));
            }
            Statement::ExportAllDeclaration(export) => {
                let kind = if export.export_kind.is_type() {
                    EdgeKind::TypeImport
                } else {
                    EdgeKind::Reexport
                };
                push_ref(&mut refs, kind, export.source.value.as_str(), Vec::new());
            }
            Statement::ExportNamedDeclaration(export) => match &export.source {
                Some(source) => {
                    let kind = if export.export_kind.is_type() {
                        EdgeKind::TypeImport
                    } else {
                        EdgeKind::Reexport
                    };
                    push_ref(&mut refs, kind, source.value.as_str(), Vec::new());
                }
                None if export.declaration.is_none() => {
                    for specifier in &export.specifiers {
                        if let ModuleExportName::IdentifierReference(name) = &specifier.local {
                            exported_locals.insert(name.name.as_str().to_string());
                        }
                    }
                }
                None => {}
            },
            Statement::ExportDefaultDeclaration(export) => {
                if let Some(Expression::Identifier(name)) = export
                    .declaration
                    .as_expression()
                    .map(Expression::without_parentheses)
                {
                    exported_locals.insert(name.name.as_str().to_string());
                }
            }
            _ => {}
        }
    }
    // `import { A } from "./a"; export { A };` re-exports `./a`.
    if !exported_locals.is_empty() {
        for (after, locals) in &imports {
            if locals.iter().any(|local| exported_locals.contains(local))
                && let Some(reference) = refs.get_mut(after - 1)
                && reference.kind == EdgeKind::Import
            {
                reference.kind = EdgeKind::Reexport;
            }
        }
    }
    let mut collector = JsCollector { refs };
    collector.visit_program(&parsed.program);
    drop_duplicate_data_refs(&mut collector.refs);
    collector.refs
}

struct PyCollector {
    function_depth: u32,
    refs: Vec<RawRef>,
}

impl<'a> StatementVisitor<'a> for PyCollector {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        let kind = if self.function_depth > 0 {
            EdgeKind::PyLocal
        } else {
            EdgeKind::Import
        };
        match stmt {
            Stmt::Import(StmtImport { names, .. }) => {
                for alias in names {
                    push_ref(&mut self.refs, kind, alias.name.as_str(), Vec::new());
                }
            }
            Stmt::ImportFrom(StmtImportFrom {
                module,
                names,
                level,
                ..
            }) => {
                let spec = format!(
                    "{}{}",
                    ".".repeat(*level as usize),
                    module.as_ref().map_or("", |module| module.as_str())
                );
                let imported: Vec<String> = names
                    .iter()
                    .map(|alias| alias.name.as_str())
                    .filter(|name| *name != "*")
                    .map(str::to_string)
                    .collect();
                push_ref(&mut self.refs, kind, &spec, imported);
            }
            Stmt::FunctionDef(_) => {
                self.function_depth += 1;
                walk_stmt(self, stmt);
                self.function_depth -= 1;
            }
            _ => walk_stmt(self, stmt),
        }
    }
}

/// String literals that name a data file.
struct PyStrings {
    refs: Vec<RawRef>,
}

impl<'a> ExprVisitor<'a> for PyStrings {
    fn visit_expr(&mut self, expr: &'a Expr) {
        if let Expr::StringLiteral(literal) = expr {
            push_data_literal(&mut self.refs, literal.value.to_str());
        }
        walk_expr(self, expr);
    }
}

fn extract_python(text: &str) -> Vec<RawRef> {
    let imports = text.contains("import ");
    let data = mentions_data_extension(text);
    if !(imports || data) {
        return Vec::new();
    }
    let Ok(parsed) = parse_module(text) else {
        return Vec::new();
    };
    let mut collector = PyCollector {
        function_depth: 0,
        refs: Vec::new(),
    };
    if imports {
        StatementVisitor::visit_body(&mut collector, &parsed.syntax().body);
    }
    if data {
        let mut strings = PyStrings { refs: Vec::new() };
        ExprVisitor::visit_body(&mut strings, &parsed.syntax().body);
        for reference in strings.refs {
            push_ref(
                &mut collector.refs,
                EdgeKind::DataRef,
                &reference.spec,
                Vec::new(),
            );
        }
    }
    collector.refs
}

/// `](target)` links and backticked repository paths.
fn extract_markdown(text: &str) -> Vec<RawRef> {
    let mut refs = Vec::new();
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b']' if bytes.get(index + 1) == Some(&b'(') => {
                let start = index + 2;
                let end = bytes[start..]
                    .iter()
                    .position(|byte| matches!(byte, b')' | b' ' | b'\n' | b'"' | b'\''))
                    .map_or(bytes.len(), |offset| start + offset);
                if let Some(target) = text.get(start..end) {
                    let target = target.trim_matches(|c| c == '<' || c == '>');
                    if !is_external_link(target) {
                        push_ref(&mut refs, EdgeKind::DocLink, target, Vec::new());
                    }
                }
                index = end.max(index + 1);
            }
            b'`' if bytes.get(index + 1) != Some(&b'`') => {
                let start = index + 1;
                let end = bytes[start..]
                    .iter()
                    .position(|byte| matches!(byte, b'`' | b'\n'))
                    .map_or(bytes.len(), |offset| start + offset);
                if bytes.get(end) == Some(&b'`')
                    && let Some(span) = text.get(start..end)
                    && looks_like_repo_path(span)
                {
                    push_ref(&mut refs, EdgeKind::DocLink, span, Vec::new());
                }
                index = end + 1;
            }
            _ => index += 1,
        }
    }
    refs
}

fn is_external_link(target: &str) -> bool {
    target.is_empty()
        || target.starts_with('#')
        || target.contains("://")
        || target.starts_with("mailto:")
        || target.starts_with("tel:")
}

fn looks_like_repo_path(span: &str) -> bool {
    if span.len() > 200 || span.contains(char::is_whitespace) || span.contains("://") {
        return false;
    }
    let span = span.split(['#', ':']).next().unwrap_or(span);
    span.contains('/')
        && matches!(
            extension(span),
            "py" | "ts"
                | "tsx"
                | "js"
                | "jsx"
                | "mjs"
                | "cjs"
                | "mts"
                | "md"
                | "mdx"
                | "json"
                | "yml"
                | "yaml"
                | "toml"
                | "sh"
                | "rs"
                | "sql"
                | "css"
        )
}

// --- path helpers ---------------------------------------------------------

fn dirname(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(directory, _)| directory)
}

fn join(directory: &str, relative: &str) -> String {
    if directory.is_empty() {
        relative.to_string()
    } else if relative.is_empty() {
        directory.to_string()
    } else {
        format!("{directory}/{relative}")
    }
}

/// Collapse `.` and `..`; `None` when the path leaves the repository.
fn normalize(path: &str) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => parts.push(other),
        }
    }
    Some(parts.join("/"))
}

// --- resolution -----------------------------------------------------------

const TS_EXTENSIONS: [&str; 10] = [
    ".ts", ".tsx", ".mts", ".cts", ".d.ts", ".js", ".jsx", ".mjs", ".cjs", ".json",
];

#[derive(Debug, Default, Clone)]
struct TsConfig {
    dir: String,
    /// `baseUrl`, resolved against the repository, when set.
    base_url: Option<String>,
    /// Directory `paths` targets are relative to.
    paths_base: String,
    paths: Vec<(String, Vec<String>)>,
}

#[derive(Debug, Default, Clone)]
struct Package {
    dir: String,
    root_entries: Vec<String>,
    exports: Vec<(String, Vec<String>)>,
}

/// Strip `//` and `/* */` comments and trailing commas from JSON with comments.
fn strip_jsonc(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    let mut in_string = false;
    while index < bytes.len() {
        let byte = bytes[index];
        if in_string {
            out.push(byte);
            if byte == b'\\' && index + 1 < bytes.len() {
                out.push(bytes[index + 1]);
                index += 2;
                continue;
            }
            if byte == b'"' {
                in_string = false;
            }
            index += 1;
            continue;
        }
        match byte {
            b'"' => {
                in_string = true;
                out.push(byte);
                index += 1;
            }
            b'/' if bytes.get(index + 1) == Some(&b'/') => {
                while index < bytes.len() && bytes[index] != b'\n' {
                    index += 1;
                }
            }
            b'/' if bytes.get(index + 1) == Some(&b'*') => {
                index += 2;
                while index + 1 < bytes.len() && !(bytes[index] == b'*' && bytes[index + 1] == b'/')
                {
                    index += 1;
                }
                index += 2;
            }
            _ => {
                out.push(byte);
                index += 1;
            }
        }
    }
    // Trailing commas before `}` or `]`.
    let mut cleaned = Vec::with_capacity(out.len());
    let mut in_string = false;
    let mut index = 0;
    while index < out.len() {
        let byte = out[index];
        if in_string {
            cleaned.push(byte);
            if byte == b'\\' && index + 1 < out.len() {
                cleaned.push(out[index + 1]);
                index += 2;
                continue;
            }
            if byte == b'"' {
                in_string = false;
            }
        } else if byte == b'"' {
            in_string = true;
            cleaned.push(byte);
        } else if byte == b',' {
            let next = out[index + 1..]
                .iter()
                .find(|candidate| !candidate.is_ascii_whitespace());
            if !matches!(next, Some(b'}') | Some(b']')) {
                cleaned.push(byte);
            }
        } else {
            cleaned.push(byte);
        }
        index += 1;
    }
    String::from_utf8_lossy(&cleaned).into_owned()
}

fn json_of(bytes: &[u8]) -> Option<serde_json::Value> {
    let text = String::from_utf8_lossy(bytes);
    let text = text.trim_start_matches('\u{feff}');
    serde_json::from_str(&strip_jsonc(text)).ok()
}

fn collect_strings(value: &serde_json::Value, out: &mut Vec<String>) {
    match value {
        serde_json::Value::String(text) => out.push(text.clone()),
        serde_json::Value::Array(items) => items.iter().for_each(|item| collect_strings(item, out)),
        serde_json::Value::Object(map) => map.values().for_each(|item| collect_strings(item, out)),
        _ => {}
    }
}

struct Resolver<'a> {
    /// Owned when the map is being built (its files are then rewritten),
    /// borrowed for an overlay, which must not copy 15,000 paths to resolve a
    /// handful of references.
    index: HashMap<Cow<'a, str>, u32>,
    ts_chain: HashMap<String, Vec<usize>>,
    ts_configs: Vec<TsConfig>,
    packages: HashMap<String, Package>,
    python_global_roots: Vec<String>,
    python_conftest_roots: Vec<String>,
    rust: RustModel,
    php: PhpModel,
    clock: &'a LangClock,
}

impl<'a> Resolver<'a> {
    fn new(
        index: HashMap<Cow<'a, str>, u32>,
        configs: &HashMap<String, Vec<u8>>,
        options: &BuildOptions,
        ts_directories: &HashSet<&str>,
        (files, clock): (&[MapFile], &'a LangClock),
    ) -> Self {
        let mut ts_configs: Vec<TsConfig> = Vec::new();
        let mut packages: HashMap<String, Package> = HashMap::new();
        let mut loader = TsConfigLoader::new(configs);
        let mut paths: Vec<&String> = configs.keys().collect();
        paths.sort();
        for path in paths {
            let name = file_name(path);
            if name == "package.json" {
                if let Some((package_name, package)) = parse_package(path, &configs[path]) {
                    packages.entry(package_name).or_insert(package);
                }
            } else if matches!(name, "Cargo.toml" | "composer.json") {
                continue;
            } else if let Some(config) = loader.load(path) {
                ts_configs.push(config);
            }
        }
        // Configs per directory, then each directory's ancestor chain.
        let mut by_dir: HashMap<&str, Vec<usize>> = HashMap::new();
        for (position, config) in ts_configs.iter().enumerate() {
            by_dir
                .entry(config.dir.as_str())
                .or_default()
                .push(position);
        }
        let mut ts_chain: HashMap<String, Vec<usize>> = HashMap::new();
        for directory in ts_directories {
            let mut chain = Vec::new();
            let mut current: &str = directory;
            loop {
                if let Some(found) = by_dir.get(current) {
                    chain.extend(found);
                }
                if current.is_empty() {
                    break;
                }
                current = dirname(current);
            }
            ts_chain.insert((*directory).to_string(), chain);
        }

        let mut python_global_roots: Vec<String> = vec![String::new()];
        let mut python_conftest_roots: Vec<String> = Vec::new();
        for path in index.keys() {
            if !is_python_root_marker(path) {
                continue;
            }
            let directory = dirname(path).to_string();
            if file_name(path) == "conftest.py" {
                python_conftest_roots.push(directory);
            } else {
                python_global_roots.push(directory.clone());
                python_global_roots.push(join(&directory, "src"));
            }
        }
        python_global_roots.extend(options.python_roots.iter().cloned());
        python_global_roots.sort();
        python_global_roots.dedup();
        python_conftest_roots.sort();
        python_conftest_roots.dedup();
        let lookup = |path: &str| index.get(path).copied();
        let rust = clock.time(Lang::Rust, || RustModel::build(configs, &lookup, files));
        let php = clock.time(Lang::Php, || PhpModel::build(configs));
        Self {
            index,
            ts_chain,
            ts_configs,
            packages,
            python_global_roots,
            python_conftest_roots,
            rust,
            php,
            clock,
        }
    }

    fn file(&self, path: &str) -> Option<u32> {
        self.index.get(path).copied()
    }

    /// Extension and `index` probing of an extensionless or `.js`-spelled base.
    fn probe(&self, base: &str) -> Option<u32> {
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
    fn probe_entry(&self, path: &str) -> Option<u32> {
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

    fn resolve_ts(&self, from: &str, spec: &str) -> Option<u32> {
        let spec = spec.split(['?', '#']).next().unwrap_or(spec);
        if spec.starts_with("./") || spec.starts_with("../") || spec == "." || spec == ".." {
            let base = normalize(&join(dirname(from), spec))?;
            return self.probe(&base);
        }
        if spec.starts_with('/') || spec.starts_with("node:") {
            return None;
        }
        if let Some(chain) = self.ts_chain.get(dirname(from)) {
            for position in chain {
                let config = &self.ts_configs[*position];
                if let Some(found) = self.resolve_alias(config, spec) {
                    return Some(found);
                }
            }
        }
        self.resolve_package(spec)
    }

    fn resolve_alias(&self, config: &TsConfig, spec: &str) -> Option<u32> {
        let mut matches: Vec<(usize, &Vec<String>, String)> = Vec::new();
        for (pattern, targets) in &config.paths {
            match pattern.split_once('*') {
                Some((prefix, suffix)) => {
                    if spec.len() >= prefix.len() + suffix.len()
                        && spec.starts_with(prefix)
                        && spec.ends_with(suffix)
                    {
                        let captured = &spec[prefix.len()..spec.len() - suffix.len()];
                        matches.push((prefix.len(), targets, captured.to_string()));
                    }
                }
                None if pattern == spec => matches.push((usize::MAX, targets, String::new())),
                None => {}
            }
        }
        matches.sort_by_key(|entry| std::cmp::Reverse(entry.0));
        for (_, targets, captured) in matches {
            for target in targets {
                let replaced = target.replacen('*', &captured, 1);
                if let Some(path) = normalize(&join(&config.paths_base, &replaced))
                    && let Some(found) = self.probe(&path)
                {
                    return Some(found);
                }
            }
        }
        if let Some(base_url) = &config.base_url
            && let Some(path) = normalize(&join(base_url, spec))
        {
            return self.probe(&path);
        }
        None
    }

    fn resolve_package(&self, spec: &str) -> Option<u32> {
        if self.packages.is_empty() || spec.len() > MAX_SPEC_BYTES {
            return None;
        }
        // A package name is the first segment, or the first two for `@scope/name`.
        let name_segments = if spec.starts_with('@') { 2 } else { 1 };
        let mut boundary = None;
        let mut seen = 0;
        for (index, byte) in spec.bytes().enumerate() {
            if byte == b'/' {
                seen += 1;
                if seen == name_segments {
                    boundary = Some(index);
                    break;
                }
            }
        }
        let (name, subpath) = match boundary {
            Some(index) => (&spec[..index], &spec[index + 1..]),
            // No further slash: the whole specifier is the name, which for a
            // scoped one needs its single `/`.
            None if name_segments == 1 || seen == 1 => (spec, ""),
            None => return None,
        };
        let package = self.packages.get(name)?;
        self.resolve_in_package(package, subpath)
    }

    fn resolve_in_package(&self, package: &Package, subpath: &str) -> Option<u32> {
        let key = if subpath.is_empty() {
            ".".to_string()
        } else {
            format!("./{subpath}")
        };
        for (pattern, targets) in &package.exports {
            let captured = match pattern.split_once('*') {
                Some((prefix, suffix)) => {
                    if key.len() >= prefix.len() + suffix.len()
                        && key.starts_with(prefix)
                        && key.ends_with(suffix)
                    {
                        Some(key[prefix.len()..key.len() - suffix.len()].to_string())
                    } else {
                        None
                    }
                }
                None if *pattern == key => Some(String::new()),
                None => None,
            };
            if let Some(captured) = captured {
                for target in targets {
                    let target = target.replacen('*', &captured, 1);
                    if let Some(found) = self.probe_entry(&join(&package.dir, &target)) {
                        return Some(found);
                    }
                }
            }
        }
        if subpath.is_empty() {
            for entry in &package.root_entries {
                if let Some(found) = self.probe_entry(&join(&package.dir, entry)) {
                    return Some(found);
                }
            }
            return self
                .probe(&join(&package.dir, "src/index"))
                .or_else(|| self.probe(&join(&package.dir, "index")));
        }
        self.probe(&join(&package.dir, subpath))
            .or_else(|| self.probe(&join(&join(&package.dir, "src"), subpath)))
    }

    fn resolve_python(&self, from: &str, spec: &str, names: &[String]) -> Vec<u32> {
        let level = spec.bytes().take_while(|byte| *byte == b'.').count();
        let rest = &spec[level..];
        let module_path = rest.replace('.', "/");
        let mut bases: Vec<String> = Vec::new();
        if level > 0 {
            let mut directory = dirname(from).to_string();
            for _ in 1..level {
                directory = dirname(&directory).to_string();
            }
            bases.push(directory);
        } else {
            let directory = dirname(from);
            let is_ancestor = |root: &str| {
                root.is_empty() || directory == root || directory.starts_with(&format!("{root}/"))
            };
            let mut ordered: Vec<&String> = self
                .python_conftest_roots
                .iter()
                .filter(|root| is_ancestor(root))
                .collect();
            ordered.sort_by_key(|root| std::cmp::Reverse(root.len()));
            bases.extend(ordered.into_iter().cloned());
            let mut globals: Vec<&String> = self.python_global_roots.iter().collect();
            globals.sort_by_key(|root| {
                (
                    std::cmp::Reverse(is_ancestor(root)),
                    std::cmp::Reverse(root.len()),
                )
            });
            bases.extend(globals.into_iter().cloned());
        }
        for base in bases {
            let module = join(&base, &module_path);
            let mut found: Vec<u32> = Vec::new();
            if module_path.is_empty() {
                found.extend(self.file(&join(&module, "__init__.py")));
            } else {
                found.extend(
                    self.file(&format!("{module}.py"))
                        .or_else(|| self.file(&format!("{module}/__init__.py"))),
                );
            }
            for name in names {
                let submodule = join(&module, name);
                found.extend(
                    self.file(&format!("{submodule}.py"))
                        .or_else(|| self.file(&format!("{submodule}/__init__.py"))),
                );
            }
            if !found.is_empty() {
                found.sort_unstable();
                found.dedup();
                return found;
            }
        }
        Vec::new()
    }

    fn resolve_doc(&self, from: &str, spec: &str) -> Option<u32> {
        let spec = spec.split(['#', '?']).next().unwrap_or(spec);
        let spec = spec.trim_end_matches('/');
        if spec.is_empty() {
            return None;
        }
        let relative = normalize(&join(dirname(from), spec));
        for candidate in [relative, normalize(spec.trim_start_matches('/'))]
            .into_iter()
            .flatten()
        {
            if let Some(found) = self.file(&candidate)
                && self.index.get(from) != Some(&found)
            {
                return Some(found);
            }
        }
        None
    }

    /// A data-path literal, as a file of the tree: next to the file that
    /// names it, or (when it has a directory part) from the repository root.
    /// A bare name is only looked up next to the file, so `package.json` in a
    /// string does not bind to the root manifest from everywhere.
    fn resolve_data(&self, from: &str, literal: &str) -> Option<u32> {
        let literal = literal.trim();
        let beside = normalize(&join(dirname(from), literal));
        let from_root =
            (literal.contains('/') && !literal.starts_with("./") && !literal.starts_with("../"))
                .then(|| normalize(literal))
                .flatten();
        [beside, from_root]
            .into_iter()
            .flatten()
            .find_map(|candidate| self.file(&candidate))
    }

    /// [`Self::resolve`], and whether the reference should have named a file of
    /// this repository and found none (see [`UNRESOLVED_LOCAL`]).
    fn resolve_flagged(&self, from: &str, lang: Lang, reference: &RawRef) -> (Vec<u32>, bool) {
        let (found, flag) = match lang {
            Lang::Rust => self.clock.time(lang, || {
                self.rust.resolve(&|path| self.file(path), from, reference)
            }),
            Lang::Php => self.clock.time(lang, || {
                let (found, flag) = self.php.resolve(&|path| self.file(path), from, reference);
                (found.into_iter().collect(), flag)
            }),
            _ => return (self.resolve(from, lang, reference), false),
        };
        let own = self.index.get(from).copied();
        (
            found.into_iter().filter(|f| Some(*f) != own).collect(),
            flag,
        )
    }

    fn resolve(&self, from: &str, lang: Lang, reference: &RawRef) -> Vec<u32> {
        if reference.kind == EdgeKind::DataRef {
            return self
                .resolve_data(from, &reference.spec)
                .filter(|found| Some(*found) != self.index.get(from).copied())
                .into_iter()
                .collect();
        }
        let found = match lang {
            Lang::TypeScript | Lang::JavaScript => {
                self.resolve_ts(from, &reference.spec).into_iter().collect()
            }
            Lang::Python => self.resolve_python(from, &reference.spec, &reference.names),
            Lang::Rust | Lang::Php => Vec::new(),
            Lang::Markdown => self
                .resolve_doc(from, &reference.spec)
                .into_iter()
                .collect(),
            Lang::Unparsed => Vec::new(),
        };
        let own = self.index.get(from).copied();
        found
            .into_iter()
            .filter(|found| Some(*found) != own)
            .collect()
    }
}

fn parse_package(path: &str, bytes: &[u8]) -> Option<(String, Package)> {
    let value = json_of(bytes)?;
    let name = value.get("name")?.as_str()?.to_string();
    let mut package = Package {
        dir: dirname(path).to_string(),
        ..Package::default()
    };
    for field in ["types", "typings", "module", "main", "source"] {
        if let Some(entry) = value.get(field).and_then(|entry| entry.as_str()) {
            package.root_entries.push(entry.to_string());
        }
    }
    if let Some(exports) = value.get("exports") {
        match exports {
            serde_json::Value::Object(map) if map.keys().any(|key| key.starts_with('.')) => {
                for (key, target) in map {
                    let mut targets = Vec::new();
                    collect_strings(target, &mut targets);
                    package.exports.push((key.clone(), targets));
                }
            }
            other => {
                let mut targets = Vec::new();
                collect_strings(other, &mut targets);
                package.exports.push((".".to_string(), targets));
            }
        }
    }
    Some((name, package))
}

/// Most `extends` entries read from one tsconfig.
const MAX_EXTENDS_PER_FILE: usize = 8;
/// Longest `extends` chain followed.
const MAX_EXTENDS_DEPTH: usize = 5;
/// Most tsconfig loads in one build, memoised hits excluded.
const MAX_TSCONFIG_LOADS: usize = 5_000;

/// Loads tsconfigs once each, following `extends` without cycles.
struct TsConfigLoader<'a> {
    configs: &'a HashMap<String, Vec<u8>>,
    memo: HashMap<String, Option<TsConfig>>,
    active: Vec<String>,
    loads: usize,
}

impl<'a> TsConfigLoader<'a> {
    fn new(configs: &'a HashMap<String, Vec<u8>>) -> Self {
        Self {
            configs,
            memo: HashMap::new(),
            active: Vec::new(),
            loads: 0,
        }
    }

    fn load(&mut self, path: &str) -> Option<TsConfig> {
        if let Some(done) = self.memo.get(path) {
            return done.clone();
        }
        // A config already being loaded is a cycle: skip it, do not memoise.
        if self.active.iter().any(|open| open == path)
            || self.active.len() > MAX_EXTENDS_DEPTH
            || self.loads >= MAX_TSCONFIG_LOADS
        {
            return None;
        }
        self.loads += 1;
        self.active.push(path.to_string());
        let loaded = self.parse(path);
        self.active.pop();
        self.memo.insert(path.to_string(), loaded.clone());
        loaded
    }

    fn parse(&mut self, path: &str) -> Option<TsConfig> {
        let value = json_of(self.configs.get(path)?)?;
        let dir = dirname(path).to_string();
        let mut config = TsConfig {
            dir: dir.clone(),
            paths_base: dir.clone(),
            ..TsConfig::default()
        };
        let extended: Vec<String> = match value.get("extends") {
            Some(serde_json::Value::String(text)) => vec![text.clone()],
            Some(serde_json::Value::Array(items)) => items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .take(MAX_EXTENDS_PER_FILE)
                .collect(),
            _ => Vec::new(),
        };
        for parent in extended {
            if !parent.starts_with('.') {
                continue;
            }
            let Some(mut parent_path) = normalize(&join(&dir, &parent)) else {
                continue;
            };
            if !self.configs.contains_key(&parent_path) {
                parent_path.push_str(".json");
            }
            if let Some(parent_config) = self.load(&parent_path) {
                if parent_config.base_url.is_some() {
                    config.base_url = parent_config.base_url;
                }
                if !parent_config.paths.is_empty() {
                    config.paths = parent_config.paths;
                    config.paths_base = parent_config.paths_base;
                }
            }
        }
        let options = value.get("compilerOptions");
        if let Some(base_url) = options
            .and_then(|options| options.get("baseUrl"))
            .and_then(|base| base.as_str())
        {
            config.base_url = normalize(&join(&dir, base_url));
        }
        if let Some(paths) = options
            .and_then(|options| options.get("paths"))
            .and_then(|paths| paths.as_object())
        {
            config.paths = paths
                .iter()
                .map(|(pattern, targets)| {
                    let mut list = Vec::new();
                    collect_strings(targets, &mut list);
                    (pattern.clone(), list)
                })
                .collect();
            config.paths_base = config.base_url.clone().unwrap_or_else(|| dir.clone());
        }
        Some(config)
    }
}

// --- the build ------------------------------------------------------------

fn config_fingerprint(tree: &[TreeEntry]) -> String {
    let mut hasher = blake3::Hasher::new();
    for entry in tree {
        if is_config_path(&entry.path) {
            hasher.update(entry.path.as_bytes());
            hasher.update(&[0]);
            hasher.update(&entry.oid);
        } else if is_python_root_marker(&entry.path) {
            hasher.update(entry.path.as_bytes());
            hasher.update(&[1]);
        }
    }
    hasher.finalize().to_hex().to_string()
}

/// Build the map of `tree`, re-reading only blobs that `previous` does not
/// already describe.
///
/// `previous` is reused only when it was written under this schema and its
/// config fingerprint (every `tsconfig*.json`/`package.json` blob, and the
/// presence of Python root markers) still matches; otherwise every file is
/// read again and [`BuildStats::full_reason`] says why.
pub fn build_import_map(
    mut tree: Vec<TreeEntry>,
    previous: Option<&ImportMap>,
    options: &BuildOptions,
    reader: &mut dyn BlobReader,
) -> Result<(ImportMap, BuildStats), String> {
    tree.sort_by(|a, b| a.path.cmp(&b.path));
    tree.dedup_by(|a, b| a.path == b.path);
    let mut stats = BuildStats {
        files: tree.len(),
        ..BuildStats::default()
    };
    let fingerprint = config_fingerprint(&tree);
    let clock = LangClock::default();

    let reusable = match previous {
        None => None,
        Some(_) if options.force_full => {
            stats.full_reason = Some("forced");
            None
        }
        Some(map) if map.schema != MAIN_GRAPH_SCHEMA_VERSION => {
            stats.full_reason = Some("schema changed");
            None
        }
        Some(map) if map.config_fingerprint != fingerprint => {
            stats.full_reason = Some("resolution inputs changed");
            None
        }
        Some(map) => Some(map),
    };
    stats.incremental = reusable.is_some();
    let previous_files: HashMap<&str, &MapFile> = reusable
        .map(|map| {
            map.files
                .iter()
                .map(|file| (file.path.as_str(), file))
                .collect()
        })
        .unwrap_or_default();

    // Configs are small and always re-read: they drive every resolution.
    let read_started = Instant::now();
    let mut config_entries: Vec<&TreeEntry> = tree
        .iter()
        .filter(|entry| is_config_path(&entry.path) && entry.size <= MAX_CONFIG_BYTES)
        .take(MAX_CONFIG_FILES)
        .collect();
    config_entries.sort_by(|a, b| a.path.cmp(&b.path));
    let mut configs: HashMap<String, Vec<u8>> = HashMap::new();
    if !config_entries.is_empty() {
        let oids: Vec<[u8; 20]> = config_entries.iter().map(|entry| entry.oid).collect();
        let blobs = reader.read_blobs(&oids)?;
        for (entry, blob) in config_entries.iter().zip(blobs) {
            configs.insert(entry.path.clone(), blob);
        }
    }
    stats.read += read_started.elapsed();

    // Decide per file: reuse or read.
    let mut files: Vec<MapFile> = Vec::with_capacity(tree.len());
    let mut to_read: Vec<usize> = Vec::new();
    for (position, entry) in tree.iter().enumerate() {
        let lang = lang_of(&entry.path);
        let class = classify(&entry.path, lang);
        let mut file = MapFile {
            path: entry.path.clone(),
            class,
            lang,
            oid: [0; 20],
            refs: Vec::new(),
        };
        if lang != Lang::Unparsed {
            file.oid = entry.oid;
            stats.parsed_files += 1;
            match previous_files.get(entry.path.as_str()) {
                Some(old) if old.oid == entry.oid && old.lang == lang => {
                    file.refs = old
                        .refs
                        .iter()
                        .map(|reference| RawRef {
                            targets: Vec::new(),
                            ..reference.clone()
                        })
                        .collect();
                    stats.files_reused += 1;
                }
                _ if entry.size > MAX_PARSE_BYTES => {}
                _ => to_read.push(position),
            }
        }
        files.push(file);
    }

    // Read and extract in bounded chunks.
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(options.threads.max(1))
        .stack_size(EXTRACT_STACK_BYTES)
        .build()
        .map_err(|error| format!("cannot build the extraction pool: {error}"))?;
    let mut cursor = 0;
    while cursor < to_read.len() {
        let mut end = cursor;
        let mut bytes = 0;
        while end < to_read.len() && end - cursor < CHUNK_FILES && bytes < CHUNK_BYTES {
            bytes += tree[to_read[end]].size;
            end += 1;
        }
        let chunk = &to_read[cursor..end];
        let oids: Vec<[u8; 20]> = chunk.iter().map(|position| tree[*position].oid).collect();
        let started = Instant::now();
        let blobs = reader.read_blobs(&oids)?;
        stats.read += started.elapsed();
        if blobs.len() != chunk.len() {
            return Err("the blob reader returned the wrong number of blobs".into());
        }
        let started = Instant::now();
        let extracted: Vec<Vec<RawRef>> = pool.install(|| {
            chunk
                .par_iter()
                .zip(blobs.par_iter())
                .map(|(position, blob)| {
                    let lang = files[*position].lang;
                    clock.time(lang, || extract_refs(&tree[*position].path, lang, blob))
                })
                .collect()
        });
        stats.extract += started.elapsed();
        for (position, refs) in chunk.iter().zip(extracted) {
            files[*position].refs = refs;
            stats.files_reparsed += 1;
        }
        cursor = end;
    }

    // Resolve every reference against the final file set.
    let resolve_started = Instant::now();
    let index: HashMap<Cow<'_, str>, u32> = files
        .iter()
        .enumerate()
        .map(|(position, file)| (Cow::Owned(file.path.clone()), position as u32))
        .collect();
    let ts_directories: HashSet<&str> = files
        .iter()
        .filter(|file| matches!(file.lang, Lang::TypeScript | Lang::JavaScript))
        .map(|file| dirname(&file.path))
        .collect();
    let resolver = Resolver::new(index, &configs, options, &ts_directories, (&files, &clock));
    pool.install(|| {
        files.par_iter_mut().for_each(|file| {
            let (path, lang) = (file.path.clone(), file.lang);
            for reference in &mut file.refs {
                let (targets, flag) = resolver.resolve_flagged(&path, lang, reference);
                reference.targets = targets;
                set_unresolved_local(reference, flag);
            }
        });
    });
    stats.resolve = resolve_started.elapsed();

    for file in &files {
        if file.lang == Lang::Unparsed {
            continue;
        }
        let entry = stats
            .coverage
            .entry(file.lang.as_str().to_string())
            .or_default();
        entry.files += 1;
        for reference in &file.refs {
            if !reference.targets.is_empty() {
                entry.resolved_refs += 1;
                stats.edges += reference.targets.len();
                if reference.kind == EdgeKind::DataRef {
                    stats.data_edges += reference.targets.len();
                }
            } else if is_local_reference(file.lang, reference) {
                entry.unresolved_local_refs += 1;
                stats.unresolved_local += 1;
            }
        }
    }

    (stats.rust, stats.php) = clock.totals();

    // The blobs every reference was resolved with ride along in the map, so
    // an overlay need not read them from Git again.
    let mut config_blobs: Vec<(String, Vec<u8>)> = configs.into_iter().collect();
    config_blobs.sort_by(|a, b| a.0.cmp(&b.0));
    Ok((
        ImportMap {
            schema: MAIN_GRAPH_SCHEMA_VERSION,
            config_fingerprint: fingerprint,
            files,
            config_blobs,
        },
        stats,
    ))
}

/// Whether `reference` names a file of this repository, so that resolving to
/// nothing means a file is missing rather than a package is external.
fn is_local_reference(lang: Lang, reference: &RawRef) -> bool {
    if reference.kind == EdgeKind::DataRef {
        return false;
    }
    match lang {
        Lang::Rust => reference.spec.starts_with("mod "),
        Lang::Php => reference
            .names
            .iter()
            .any(|name| name == php_extract::INCLUDE),
        _ => reference.spec.starts_with('.') || reference.spec.starts_with("@/"),
    }
}

// --- patching a map -------------------------------------------------------

/// Whether `path` is a `tsconfig*.json`, `jsconfig*.json` or `package.json`.
pub fn is_resolution_config(path: &str) -> bool {
    is_config_path(path)
}

/// A change between the tree a map describes and a later tree.
#[derive(Debug, Clone)]
pub enum TreeChange {
    /// Added or modified, with the blob at the later tree.
    Upsert {
        path: String,
        oid: [u8; 20],
        /// Blob size; a blob over [`MAX_PARSE_BYTES`] is listed, not read.
        size: u64,
    },
    Delete {
        path: String,
    },
}

/// What [`overlay_import_map`] did.
#[derive(Debug, Clone, Default)]
pub struct OverlayStats {
    pub files_reparsed: usize,
    pub added: usize,
    pub deleted: usize,
    pub refs_resolved: usize,
    pub read: Duration,
    pub extract: Duration,
    pub resolve: Duration,
    /// Time on the Rust and PHP passes, summed over threads.
    pub rust: Duration,
    pub php: Duration,
}

/// Names a reference might be spelling when it points at `path`: the file
/// name, its stem, and for `index.*` / `__init__.py` the directory's name.
fn added_tokens(path: &str) -> Vec<String> {
    let name = file_name(path);
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    let mut tokens = vec![name.to_string(), stem.to_string()];
    if matches!(stem, "index" | "__init__" | "mod")
        && let Some(directory) = dirname(path).rsplit('/').next()
        && !directory.is_empty()
    {
        tokens.push(directory.to_string());
    }
    tokens
}

fn reference_mentions(reference: &RawRef, tokens: &HashSet<&str>) -> bool {
    let last = reference
        .spec
        .rsplit(['/', '.'])
        .find(|segment| !segment.is_empty())
        .unwrap_or("");
    let file = reference.spec.rsplit('/').next().unwrap_or("");
    // A Rust path or PHP class name spells the file it reaches among the
    // segments, not only at the end (`crate::a::b::Item` reaches `b.rs`).
    if reference.spec.contains("::")
        || reference.spec.contains('\\')
        || reference.spec.starts_with("mod ")
    {
        return reference
            .spec
            .split([':', '\\', ' '])
            .any(|segment| !segment.is_empty() && tokens.contains(segment));
    }
    tokens.contains(last)
        || tokens.contains(file)
        || reference
            .names
            .iter()
            .any(|name| tokens.contains(name.as_str()))
}

/// Patch `map` (the map of one tree) into the map of a nearby tree, given the
/// files that differ. Only the changed files are read and parsed.
///
/// The caller guarantees no `tsconfig*.json`, `package.json` or Python root
/// marker changed ([`affects_resolution`]); `config_blobs` are those files'
/// contents, in either tree. References of untouched files keep their targets
/// (re-numbered when files were added or removed) except those that lost a
/// target, and those that spell the name of an added file, which are resolved
/// again. That is exact apart from one case: a reference that, before the
/// change, resolved through a longer route to a file that an added file now
/// shadows without sharing a name with the reference.
pub fn overlay_import_map(
    mut map: ImportMap,
    changes: Vec<TreeChange>,
    config_blobs: &HashMap<String, Vec<u8>>,
    options: &BuildOptions,
    reader: &mut dyn BlobReader,
) -> Result<(ImportMap, OverlayStats), String> {
    let mut stats = OverlayStats::default();
    let clock = LangClock::default();
    let mut upserts: BTreeMap<String, ([u8; 20], u64)> = BTreeMap::new();
    let mut deletes: HashSet<String> = HashSet::new();
    for change in changes {
        match change {
            TreeChange::Upsert { path, oid, size } => {
                deletes.remove(&path);
                upserts.insert(path, (oid, size));
            }
            TreeChange::Delete { path } => {
                upserts.remove(&path);
                deletes.insert(path);
            }
        }
    }
    let dead: HashSet<u32> = deletes
        .iter()
        .filter_map(|path| map.file_index(path))
        .map(|index| index as u32)
        .collect();
    let added: Vec<&String> = upserts
        .keys()
        .filter(|path| map.file_index(path).is_none())
        .collect();
    stats.added = added.len();
    stats.deleted = dead.len();

    // Files that lost a target: (file position, reference position).
    let mut lost: HashSet<(usize, usize)> = HashSet::new();
    if !dead.is_empty() || !added.is_empty() {
        let old_len = map.files.len();
        let mut keyed: Vec<(MapFile, Option<u32>)> = std::mem::take(&mut map.files)
            .into_iter()
            .enumerate()
            .filter(|(position, _)| !dead.contains(&(*position as u32)))
            .map(|(position, file)| (file, Some(position as u32)))
            .collect();
        for path in &added {
            let lang = lang_of(path);
            keyed.push((
                MapFile {
                    path: (*path).clone(),
                    class: classify(path, lang),
                    lang,
                    oid: [0; 20],
                    refs: Vec::new(),
                },
                None,
            ));
        }
        keyed.sort_by(|a, b| a.0.path.cmp(&b.0.path));
        let mut renumber = vec![u32::MAX; old_len];
        for (position, (_, origin)) in keyed.iter().enumerate() {
            if let Some(origin) = origin {
                renumber[*origin as usize] = position as u32;
            }
        }
        map.files = keyed.into_iter().map(|(file, _)| file).collect();
        for (position, file) in map.files.iter_mut().enumerate() {
            for (slot, reference) in file.refs.iter_mut().enumerate() {
                let before = reference.targets.len();
                // In place: the references of a 15,000-file map are not
                // reallocated to move a few indexes.
                reference.targets.retain_mut(|target| {
                    let renumbered = renumber[*target as usize];
                    *target = renumbered;
                    renumbered != u32::MAX
                });
                if reference.targets.len() != before {
                    lost.insert((position, slot));
                }
            }
        }
    }

    // Read and extract the changed files.
    let mut touched: Vec<usize> = Vec::new();
    let mut to_read: Vec<(usize, [u8; 20], u64)> = Vec::new();
    for (path, (oid, size)) in &upserts {
        let Some(position) = map.file_index(path) else {
            continue;
        };
        let lang = lang_of(path);
        let file = &mut map.files[position];
        file.lang = lang;
        file.class = classify(path, lang);
        file.refs = Vec::new();
        file.oid = if lang == Lang::Unparsed {
            [0; 20]
        } else {
            *oid
        };
        touched.push(position);
        // A blob over the parse limit is never read, so it is never allocated.
        if lang != Lang::Unparsed && *size <= MAX_PARSE_BYTES {
            to_read.push((position, *oid, *size));
        }
    }
    // Always extract on a thread with the large stack: the calling thread (a
    // push worker) has the default one, which deeply nested input can overflow.
    // A push changes a handful of files: one thread with the large stack parses
    // them. The pool (a thread per core) is built only for a big overlay.
    let mut pool: Option<rayon::ThreadPool> = None;
    let mut cursor = 0;
    while cursor < to_read.len() {
        let mut end = cursor;
        let mut bytes = 0;
        while end < to_read.len() && end - cursor < 128 && bytes < CHUNK_BYTES {
            bytes += to_read[end].2;
            end += 1;
        }
        let chunk = &to_read[cursor..end];
        cursor = end;
        let oids: Vec<[u8; 20]> = chunk.iter().map(|(_, oid, _)| *oid).collect();
        let started = Instant::now();
        let blobs = reader.read_blobs(&oids)?;
        stats.read += started.elapsed();
        if blobs.len() != chunk.len() {
            return Err("the blob reader returned the wrong number of blobs".into());
        }
        let started = Instant::now();
        let work: Vec<(usize, &Vec<u8>)> = chunk
            .iter()
            .map(|(position, _, _)| *position)
            .zip(blobs.iter())
            .collect();
        let extract = |(position, blob): &(usize, &Vec<u8>)| -> Vec<RawRef> {
            if blob.len() as u64 > MAX_PARSE_BYTES {
                return Vec::new();
            }
            let file = &map.files[*position];
            clock.time(file.lang, || extract_refs(&file.path, file.lang, blob))
        };
        let extracted: Vec<Vec<RawRef>> = if work.len() <= INLINE_EXTRACT_FILES {
            std::thread::scope(|scope| {
                std::thread::Builder::new()
                    .stack_size(EXTRACT_STACK_BYTES)
                    .spawn_scoped(scope, || {
                        work.iter().map(extract).collect::<Vec<Vec<RawRef>>>()
                    })
                    .map_err(|error| format!("cannot start the extraction thread: {error}"))?
                    .join()
                    .map_err(|_| "the extraction thread panicked".to_string())
            })?
        } else {
            if pool.is_none() {
                pool = Some(
                    rayon::ThreadPoolBuilder::new()
                        .num_threads(options.threads.max(1))
                        .stack_size(EXTRACT_STACK_BYTES)
                        .build()
                        .map_err(|error| format!("cannot build the extraction pool: {error}"))?,
                );
            }
            match &pool {
                Some(pool) => pool.install(|| work.par_iter().map(extract).collect()),
                None => Vec::new(),
            }
        };
        stats.extract += started.elapsed();
        for ((position, _), refs) in work.iter().zip(extracted) {
            map.files[*position].refs = refs;
            stats.files_reparsed += 1;
        }
    }

    // Resolve what needs it.
    let started = Instant::now();
    let touched_set: HashSet<usize> = touched.iter().copied().collect();
    let tokens_owned: Vec<String> = added.iter().flat_map(|path| added_tokens(path)).collect();
    let tokens: HashSet<&str> = tokens_owned.iter().map(String::as_str).collect();
    let mut pending: Vec<(usize, usize)> = Vec::new();
    for (position, file) in map.files.iter().enumerate() {
        if touched_set.contains(&position) {
            pending.extend((0..file.refs.len()).map(|slot| (position, slot)));
            continue;
        }
        for (slot, reference) in file.refs.iter().enumerate() {
            if lost.contains(&(position, slot))
                || (!tokens.is_empty() && reference_mentions(reference, &tokens))
            {
                pending.push((position, slot));
            }
        }
    }
    stats.refs_resolved = pending.len();
    if !pending.is_empty() {
        let index: HashMap<Cow<'_, str>, u32> = map
            .files
            .iter()
            .enumerate()
            .map(|(position, file)| (Cow::Borrowed(file.path.as_str()), position as u32))
            .collect();
        let ts_directories: HashSet<&str> = map
            .files
            .iter()
            .filter(|file| matches!(file.lang, Lang::TypeScript | Lang::JavaScript))
            .map(|file| dirname(&file.path))
            .collect();
        let resolver = Resolver::new(
            index,
            config_blobs,
            options,
            &ts_directories,
            (&map.files, &clock),
        );
        let resolved: Vec<(Vec<u32>, bool)> = pending
            .iter()
            .map(|(position, slot)| {
                let file = &map.files[*position];
                resolver.resolve_flagged(&file.path, file.lang, &file.refs[*slot])
            })
            .collect();
        drop(resolver);
        for ((position, slot), (targets, flag)) in pending.into_iter().zip(resolved) {
            let reference = &mut map.files[position].refs[slot];
            reference.targets = targets;
            set_unresolved_local(reference, flag);
        }
    }
    stats.resolve = started.elapsed();
    (stats.rust, stats.php) = clock.totals();
    Ok((map, stats))
}

#[cfg(test)]
mod tests;
