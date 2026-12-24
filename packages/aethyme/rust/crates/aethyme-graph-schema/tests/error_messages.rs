//! Every construction, parse and lookup error: which variant a bad input
//! produces and what it prints.

use std::collections::BTreeMap;
use std::fmt::Debug;

use aethyme_graph_schema::*;

const COLON: &str =
    "NodeId construction: repo \"a:b\" contains ':', which would make the parsed form ambiguous";

fn check<T: Debug, E: std::error::Error + PartialEq>(result: Result<T, E>, want: E, text: &str) {
    let err = result.unwrap_err();
    assert_eq!(err, want);
    assert_eq!(err.to_string(), text);
}

fn colon() -> NodeIdConstructionError {
    NodeIdConstructionError::RepoContainsColon {
        given: "a:b".into(),
    }
}

fn range() -> SourceRange {
    SourceRange::new(1, 2).unwrap()
}

fn anchor() -> NodeId {
    NodeId::new(NodeKind::Function, "r", "f", "g").unwrap()
}

#[test]
fn repository_and_directory_errors() {
    use RepositoryConstructionError as E;
    let new = Repository::new;
    check(
        new("", "p", "git"),
        E::EmptyName,
        "Repository: name must not be empty",
    );
    check(
        new("r", "", "git"),
        E::EmptyRootPath,
        "Repository: root_path must not be empty",
    );
    check(
        new("r", "p", ""),
        E::EmptyVcs,
        "Repository: vcs must not be empty",
    );
    check(
        new("a:b", "p", "git"),
        E::Id(colon()),
        &format!("Repository: ID construction failed: {COLON}"),
    );

    use DirectoryConstructionError as D;
    check(
        Directory::new("r", ""),
        D::EmptyPath,
        "Directory: path must not be empty",
    );
    check(
        Directory::new("a:b", "p"),
        D::Id(colon()),
        &format!("Directory: ID construction failed: {COLON}"),
    );
}

#[test]
fn module_and_file_errors() {
    use ModuleConstructionError as M;
    let new = Module::new;
    check(
        new("r", "", "n", "l"),
        M::EmptyPath,
        "Module: path must not be empty",
    );
    check(
        new("r", "p", "", "l"),
        M::EmptyName,
        "Module: name must not be empty",
    );
    check(
        new("r", "p", "n", ""),
        M::EmptyLanguage,
        "Module: language must not be empty",
    );
    check(
        new("a:b", "p", "n", "l"),
        M::Id(colon()),
        &format!("Module: ID construction failed: {COLON}"),
    );

    use FileConstructionError as F;
    let new = File::new;
    check(
        new("r", "", "l", 1, "h"),
        F::EmptyPath,
        "File: path must not be empty",
    );
    check(
        new("r", "p", "", 1, "h"),
        F::EmptyLanguage,
        "File: language must not be empty",
    );
    check(
        new("r", "p", "l", 1, ""),
        F::EmptyContentHash,
        "File: content_hash must not be empty",
    );
    check(
        new("a:b", "p", "l", 1, "h"),
        F::Id(colon()),
        &format!("File: ID construction failed: {COLON}"),
    );
}

#[test]
fn non_code_file_and_package_errors() {
    use NonCodeFileConstructionError as N;
    let new = NonCodeFile::new;
    check(
        new("r", "", NonCodeFormat::Json),
        N::EmptyPath,
        "NonCodeFile: path must not be empty",
    );
    check(
        new("a:b", "p", NonCodeFormat::Json),
        N::Id(colon()),
        &format!("NonCodeFile: ID construction failed: {COLON}"),
    );

    use PackageConstructionError as P;
    let new = Package::new;
    check(
        new("r", "", "n", "m", "k"),
        P::EmptyPath,
        "Package: path must not be empty",
    );
    check(
        new("r", "p", "", "m", "k"),
        P::EmptyName,
        "Package: name must not be empty",
    );
    check(
        new("r", "p", "n", "", "k"),
        P::EmptyManifestPath,
        "Package: manifest_path must not be empty",
    );
    check(
        new("r", "p", "n", "m", ""),
        P::EmptyManifestKind,
        "Package: manifest_kind must not be empty",
    );
    check(
        new("a:b", "p", "n", "m", "k"),
        P::Id(colon()),
        &format!("Package: ID construction failed: {COLON}"),
    );
}

#[test]
fn callable_errors() {
    use FunctionConstructionError as F;
    let new = |repo, path, name| {
        Function::new(
            repo,
            path,
            name,
            "s",
            vec![],
            None,
            range(),
            Visibility::Public,
            true,
        )
    };
    check(
        new("r", "p", ""),
        F::EmptyName,
        "Function: name must not be empty",
    );
    check(
        new("r", "", "n"),
        F::EmptyFilePath,
        "Function: file_path must not be empty",
    );
    check(
        new("a:b", "p", "n"),
        F::Id(colon()),
        &format!("Function: ID construction failed: {COLON}"),
    );

    use MethodConstructionError as M;
    let new = |repo, path, name| {
        Method::new(
            repo,
            path,
            name,
            "s",
            vec![],
            None,
            range(),
            Visibility::Public,
            anchor(),
            false,
            false,
        )
    };
    check(
        new("r", "p", ""),
        M::EmptyName,
        "Method: name must not be empty",
    );
    check(
        new("r", "", "n"),
        M::EmptyFilePath,
        "Method: file_path must not be empty",
    );
    check(
        new("a:b", "p", "n"),
        M::Id(colon()),
        &format!("Method: ID construction failed: {COLON}"),
    );

    use LambdaConstructionError as L;
    let new = |repo, path, name| {
        Lambda::new(
            repo,
            path,
            name,
            "s",
            vec![],
            None,
            range(),
            Visibility::Public,
            anchor(),
            None,
        )
    };
    check(
        new("r", "p", ""),
        L::EmptyName,
        "Lambda: name must not be empty",
    );
    check(
        new("r", "", "n"),
        L::EmptyFilePath,
        "Lambda: file_path must not be empty",
    );
    check(
        new("a:b", "p", "n"),
        L::Id(colon()),
        &format!("Lambda: ID construction failed: {COLON}"),
    );
}

macro_rules! basic_type_errors {
    ($test:ident, $ty:ident, $err:ident) => {
        #[test]
        fn $test() {
            let new = |repo, path, name| $ty::new(repo, path, name, range(), Visibility::Public);
            let label = stringify!($ty);
            check(
                new("r", "p", ""),
                $err::EmptyName,
                &format!("{label}: name must not be empty"),
            );
            check(
                new("r", "", "n"),
                $err::EmptyFilePath,
                &format!("{label}: file_path must not be empty"),
            );
            check(
                new("a:b", "p", "n"),
                $err::Id(colon()),
                &format!("{label}: ID construction failed: {COLON}"),
            );
        }
    };
}

basic_type_errors!(class_errors, Class, ClassConstructionError);
basic_type_errors!(struct_errors, Struct, StructConstructionError);
basic_type_errors!(interface_errors, Interface, InterfaceConstructionError);
basic_type_errors!(trait_errors, Trait, TraitConstructionError);

#[test]
fn enum_and_type_alias_errors() {
    use EnumConstructionError as E;
    let new = |repo, path, name| Enum::new(repo, path, name, vec![], range(), Visibility::Public);
    check(
        new("r", "p", ""),
        E::EmptyName,
        "Enum: name must not be empty",
    );
    check(
        new("r", "", "n"),
        E::EmptyFilePath,
        "Enum: file_path must not be empty",
    );
    check(
        new("a:b", "p", "n"),
        E::Id(colon()),
        &format!("Enum: ID construction failed: {COLON}"),
    );

    use TypeAliasConstructionError as T;
    let new = |repo, path, name, target| {
        TypeAlias::new(repo, path, name, target, range(), Visibility::Public)
    };
    check(
        new("r", "p", "", "t"),
        T::EmptyName,
        "TypeAlias: name must not be empty",
    );
    check(
        new("r", "", "n", "t"),
        T::EmptyFilePath,
        "TypeAlias: file_path must not be empty",
    );
    check(
        new("r", "p", "n", ""),
        T::EmptyTargetType,
        "TypeAlias: target_type must not be empty",
    );
    check(
        new("a:b", "p", "n", "t"),
        T::Id(colon()),
        &format!("TypeAlias: ID construction failed: {COLON}"),
    );
}

#[test]
fn binding_sub_symbol_errors() {
    use FieldConstructionError as F;
    let new = |repo, path, name, ty| Field::new(repo, path, name, ty, anchor(), Visibility::Public);
    check(
        new("r", "p", "", "t"),
        F::EmptyName,
        "Field: name must not be empty",
    );
    check(
        new("r", "", "n", "t"),
        F::EmptyFilePath,
        "Field: file_path must not be empty",
    );
    check(
        new("r", "p", "n", ""),
        F::EmptyType,
        "Field: type_str must not be empty",
    );
    check(
        new("a:b", "p", "n", "t"),
        F::Id(colon()),
        &format!("Field: ID construction failed: {COLON}"),
    );

    use GlobalVariableConstructionError as G;
    let new = |repo, path, name| GlobalVariable::new(repo, path, name, None, range());
    check(
        new("r", "p", ""),
        G::EmptyName,
        "GlobalVariable: name must not be empty",
    );
    check(
        new("r", "", "n"),
        G::EmptyFilePath,
        "GlobalVariable: file_path must not be empty",
    );
    check(
        new("a:b", "p", "n"),
        G::Id(colon()),
        &format!("GlobalVariable: ID construction failed: {COLON}"),
    );

    use ParameterConstructionError as P;
    let new = |repo, path, name| Parameter::new(repo, path, name, None, 0, anchor());
    check(
        new("r", "p", ""),
        P::EmptyName,
        "Parameter: name must not be empty",
    );
    check(
        new("r", "", "n"),
        P::EmptyFilePath,
        "Parameter: file_path must not be empty",
    );
    check(
        new("a:b", "p", "n"),
        P::Id(colon()),
        &format!("Parameter: ID construction failed: {COLON}"),
    );
}

#[test]
fn positional_sub_symbol_errors() {
    use StatementConstructionError as S;
    let new = |repo, path, tag| Statement::new(repo, path, tag, range(), anchor(), 0);
    check(
        new("r", "", "if"),
        S::EmptyFilePath,
        "Statement: file_path must not be empty",
    );
    check(
        new("r", "p", ""),
        S::EmptyKindTag,
        "Statement: kind_tag must not be empty",
    );
    check(
        new("a:b", "p", "if"),
        S::Id(colon()),
        &format!("Statement: ID construction failed: {COLON}"),
    );

    use ExpressionConstructionError as E;
    let new = |repo, path, tag| Expression::new(repo, path, tag, range(), anchor(), 0);
    check(
        new("r", "", "call"),
        E::EmptyFilePath,
        "Expression: file_path must not be empty",
    );
    check(
        new("r", "p", ""),
        E::EmptyKindTag,
        "Expression: kind_tag must not be empty",
    );
    check(
        new("a:b", "p", "call"),
        E::Id(colon()),
        &format!("Expression: ID construction failed: {COLON}"),
    );
}

#[test]
fn doc_section_and_docstring_errors() {
    use DocSectionConstructionError as S;
    let new = |repo, path, heading| DocSection::new(repo, path, heading, range(), anchor());
    check(
        new("r", "", "h"),
        S::EmptyFilePath,
        "DocSection: file_path must not be empty",
    );
    check(
        new("r", "p", ""),
        S::EmptyHeading,
        "DocSection: heading must not be empty",
    );
    check(
        new("a:b", "p", "h"),
        S::Id(colon()),
        &format!("DocSection: ID construction failed: {COLON}"),
    );

    use DocstringConstructionError as D;
    let new = |repo, path, hash| Docstring::new(repo, path, anchor(), range(), hash);
    check(
        new("r", "", "h"),
        D::EmptyFilePath,
        "Docstring: file_path must not be empty",
    );
    check(
        new("r", "p", ""),
        D::EmptyTextHash,
        "Docstring: text_hash must not be empty",
    );
    check(
        new("a:b", "p", "h"),
        D::Id(colon()),
        &format!("Docstring: ID construction failed: {COLON}"),
    );
}

#[test]
fn comment_and_config_value_errors() {
    use CommentConstructionError as C;
    let new = |repo, path, line, hash| Comment::new(repo, path, line, CommentTag::Todo, hash, None);
    check(
        new("r", "", 1, "h"),
        C::EmptyFilePath,
        "Comment: file_path must not be empty",
    );
    check(
        new("r", "p", 0, "h"),
        C::StartLineZero,
        "Comment: start_line must be >= 1",
    );
    check(
        new("r", "p", 1, ""),
        C::EmptyTextHash,
        "Comment: text_hash must not be empty",
    );
    check(
        new("a:b", "p", 1, "h"),
        C::Id(colon()),
        &format!("Comment: ID construction failed: {COLON}"),
    );

    use ConfigValueConstructionError as V;
    let new = |repo, path, key, hash| ConfigValue::new(repo, path, key, hash, range(), anchor());
    check(
        new("r", "", "k", "h"),
        V::EmptyFilePath,
        "ConfigValue: file_path must not be empty",
    );
    check(
        new("r", "p", "", "h"),
        V::EmptyConfigPath,
        "ConfigValue: config_path must not be empty",
    );
    check(
        new("r", "p", "k", ""),
        V::EmptyValueHash,
        "ConfigValue: value_hash must not be empty",
    );
    check(
        new("a:b", "p", "k", "h"),
        V::Id(colon()),
        &format!("ConfigValue: ID construction failed: {COLON}"),
    );
}

#[test]
fn unresolved_symbol_and_surface_flow_errors() {
    use UnresolvedSymbolConstructionError as U;
    let new = |repo, path, name| UnresolvedSymbol::new(repo, path, name, None, anchor());
    check(
        new("r", "p", ""),
        U::EmptyName,
        "UnresolvedSymbol: name must not be empty",
    );
    check(
        new("r", "", "n"),
        U::EmptyFilePath,
        "UnresolvedSymbol: file_path must not be empty",
    );
    check(
        new("a:b", "p", "n"),
        U::Id(colon()),
        &format!("UnresolvedSymbol: ID construction failed: {COLON}"),
    );

    use SurfaceFlowNodeConstructionError as S;
    let new = |kind, repo, path, name| {
        SurfaceFlowNode::new(kind, repo, path, name, "", range(), BTreeMap::new())
    };
    let route = NodeKind::RouteSurface;
    check(
        new(NodeKind::File, "r", "p", "n"),
        S::WrongKind {
            kind: NodeKind::File,
        },
        "SurfaceFlowNode: File is not a Surface/Flow node kind",
    );
    check(
        new(route, "r", "", "n"),
        S::EmptyPath,
        "SurfaceFlowNode: path must not be empty",
    );
    check(
        new(route, "r", "p", "  "),
        S::EmptyName,
        "SurfaceFlowNode: name must not be empty",
    );
    check(
        new(route, "a:b", "p", "n"),
        S::Id(colon()),
        &format!("SurfaceFlowNode id: {COLON}"),
    );
    // `new` takes an already-validated range, so only callers build this one.
    assert_eq!(
        S::Range(InvalidSourceRange::StartLineZero).to_string(),
        "SurfaceFlowNode range: SourceRange: start_line must be >= 1 (1-based)"
    );
}

#[test]
fn node_id_errors() {
    check(
        NodeId::new(NodeKind::File, "", "p", ""),
        NodeIdConstructionError::EmptyRepo,
        "NodeId construction: repo must not be empty",
    );
    check(NodeId::new(NodeKind::File, "a:b", "p", ""), colon(), COLON);

    use NodeIdParseError as P;
    let hash = "a".repeat(26);
    let given = |s: &str| -> Box<str> { s.into() };
    check(
        NodeId::parse("file:r"),
        P::WrongComponentCount {
            given: given("file:r"),
            found: 2,
        },
        "NodeId parse: expected 3 colon-separated components, found 2 in \"file:r\"",
    );
    let s = format!(":r:{hash}");
    check(
        NodeId::parse(&s),
        P::EmptyKindComponent { given: given(&s) },
        &format!("NodeId parse: kind component (before first ':') is empty in {s:?}"),
    );
    let s = format!("nope:r:{hash}");
    check(
        NodeId::parse(&s),
        P::UnknownKind {
            given: given(&s),
            kind_str: "nope".into(),
        },
        &format!("NodeId parse: kind component \"nope\" is not a known NodeKind in {s:?}"),
    );
    let s = format!("file::{hash}");
    check(
        NodeId::parse(&s),
        P::EmptyRepoComponent { given: given(&s) },
        &format!("NodeId parse: repo component (between the two ':') is empty in {s:?}"),
    );
    check(
        NodeId::parse("file:r:abc"),
        P::WrongHashLength {
            given: given("file:r:abc"),
            hash_len: 3,
        },
        "NodeId parse: hash component should be exactly 26 chars, got 3 in \"file:r:abc\"",
    );
    let s = format!("file:r:{}1", "a".repeat(25));
    check(
        NodeId::parse(&s),
        P::InvalidHashChar {
            given: given(&s),
            invalid_char: '1',
        },
        &format!(
            "NodeId parse: hash component contains invalid char '1' (lowercase base32 alphabet only) in {s:?}"
        ),
    );
}

#[test]
fn unknown_name_errors_keep_the_rejected_string() {
    fn text<T: Debug, E: std::error::Error>(result: Result<T, E>) -> String {
        result.unwrap_err().to_string()
    }
    assert_eq!(Visibility::from_name("x").unwrap_err().given(), "x");
    assert_eq!(
        text(Visibility::from_name("x")),
        "unknown visibility: \"x\""
    );
    assert_eq!(text(Source::from_name("x")), "unknown source: \"x\"");
    assert_eq!(
        text(BindingKind::from_name("x")),
        "unknown binding kind: \"x\""
    );
    assert_eq!(text(NodeKind::from_name("x")), "unknown node kind: \"x\"");
    assert_eq!(NodeKindCategory::from_name("x").unwrap_err().given(), "x");
    assert_eq!(
        text(NodeKindCategory::from_name("x")),
        "unknown node kind category: \"x\""
    );
    assert_eq!(text(EdgeKind::from_name("x")), "unknown edge kind: \"x\"");
    assert_eq!(EdgeKindCategory::from_name("x").unwrap_err().given(), "x");
    assert_eq!(
        text(EdgeKindCategory::from_name("x")),
        "unknown edge kind category: \"x\""
    );
}

#[test]
fn value_range_errors() {
    let err = Confidence::from_milli(1001).unwrap_err();
    assert_eq!(
        err.to_string(),
        "Confidence value 1001 out of range; valid range is 0..=1000"
    );
    check(
        SourceRange::new(3, 2),
        InvalidSourceRange::EndBeforeStart {
            start_line: 3,
            end_line: 2,
        },
        "SourceRange: end_line (2) < start_line (3)",
    );
}
