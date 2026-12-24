//! One node of every kind: its fields, and what the `Node` enum reports
//! for it.

use std::collections::BTreeMap;

use aethyme_graph_schema::*;

fn range() -> SourceRange {
    SourceRange::new(3, 7).unwrap()
}

fn anchor(kind: NodeKind) -> NodeId {
    NodeId::new(kind, "repo", "src/a.rs", "anchor").unwrap()
}

/// Check the three kind-independent views of `node`.
fn check(node: Node, id: &NodeId, name: Option<&str>, source: Option<SourceRange>) {
    assert_eq!(node.id(), id);
    assert_eq!(node.kind(), id.kind());
    assert_eq!(node.name(), name);
    assert_eq!(node.source_range(), source);
}

#[test]
fn containers() {
    let n = Repository::new("repo", "/root", "git").unwrap();
    assert_eq!((n.name(), n.root_path(), n.vcs()), ("repo", "/root", "git"));
    check(n.clone().into(), n.id(), Some("repo"), None);

    let n = Directory::new("repo", "src").unwrap();
    assert_eq!(n.path(), "src");
    check(n.clone().into(), n.id(), None, None);

    let n = Module::new("repo", "src/a.rs", "a", "rust").unwrap();
    assert_eq!(
        (n.path(), n.name(), n.language()),
        ("src/a.rs", "a", "rust")
    );
    check(n.clone().into(), n.id(), Some("a"), None);

    let n = File::new("repo", "src/a.rs", "rust", 42, "beef").unwrap();
    assert_eq!(
        (n.path(), n.language(), n.byte_size(), n.content_hash()),
        ("src/a.rs", "rust", 42, "beef")
    );
    check(n.clone().into(), n.id(), None, None);

    let n = NonCodeFile::new("repo", "a.toml", NonCodeFormat::Toml).unwrap();
    assert_eq!((n.path(), n.format()), ("a.toml", &NonCodeFormat::Toml));
    check(n.clone().into(), n.id(), None, None);

    let n = Package::new("repo", "pkg", "name", "pkg/Cargo.toml", "cargo").unwrap();
    assert_eq!(
        (n.path(), n.name(), n.manifest_path(), n.manifest_kind()),
        ("pkg", "name", "pkg/Cargo.toml", "cargo")
    );
    check(n.clone().into(), n.id(), Some("name"), None);
}

fn assert_callable(c: &dyn Callable, name: &str) {
    assert_eq!((c.name(), c.signature()), (name, "sig"));
    assert_eq!(&*c.parameters()[0].name, "p");
    assert_eq!(c.return_type(), Some("u8"));
    assert_eq!(c.source_range(), range());
    assert_eq!(c.visibility(), Visibility::Private);
}

fn parameters() -> Vec<ParameterSignature> {
    vec![ParameterSignature {
        name: "p".into(),
        type_str: None,
        default_value: None,
    }]
}

#[test]
fn callables() {
    let vis = Visibility::Private;
    let owner = anchor(NodeKind::Struct);

    let n = Function::new(
        "repo",
        "src/a.rs",
        "f",
        "sig",
        parameters(),
        Some("u8"),
        range(),
        vis,
        true,
    )
    .unwrap();
    assert!(n.is_top_level());
    assert_callable(&n, "f");
    check(n.clone().into(), n.id(), Some("f"), Some(range()));

    let n = Method::new(
        "repo",
        "src/a.rs",
        "m",
        "sig",
        parameters(),
        Some("u8"),
        range(),
        vis,
        owner.clone(),
        true,
        false,
    )
    .unwrap();
    assert_eq!(n.receiver_type(), &owner);
    assert!(n.is_static());
    assert!(!n.is_virtual());
    assert_callable(&n, "m");
    check(n.clone().into(), n.id(), Some("m"), Some(range()));

    let n = Lambda::new(
        "repo",
        "src/a.rs",
        "l",
        "sig",
        parameters(),
        Some("u8"),
        range(),
        vis,
        owner.clone(),
        Some("h"),
    )
    .unwrap();
    assert_eq!(n.enclosing_callable_id(), &owner);
    assert_eq!(n.assigned_name(), Some("h"));
    assert_callable(&n, "l");
    check(n.clone().into(), n.id(), Some("l"), Some(range()));
}

macro_rules! check_basic_type {
    ($ty:ident) => {{
        let n = $ty::new("repo", "src/a.rs", "T", range(), Visibility::Module).unwrap();
        assert_eq!((n.name(), n.source_range()), ("T", range()));
        assert_eq!(n.visibility(), Visibility::Module);
        check(n.clone().into(), n.id(), Some("T"), Some(range()));
    }};
}

#[test]
fn type_definitions() {
    check_basic_type!(Class);
    check_basic_type!(Struct);
    check_basic_type!(Interface);
    check_basic_type!(Trait);

    let variants = vec![EnumVariant {
        name: "A".into(),
        payload: None,
    }];
    let n = Enum::new(
        "repo",
        "src/a.rs",
        "E",
        variants.clone(),
        range(),
        Visibility::Public,
    )
    .unwrap();
    assert_eq!((n.name(), n.variants()), ("E", &variants[..]));
    assert_eq!(
        (n.source_range(), n.visibility()),
        (range(), Visibility::Public)
    );
    check(n.clone().into(), n.id(), Some("E"), Some(range()));

    let n = TypeAlias::new(
        "repo",
        "src/a.rs",
        "A",
        "u8",
        range(),
        Visibility::Protected,
    )
    .unwrap();
    assert_eq!((n.name(), n.target_type()), ("A", "u8"));
    assert_eq!(
        (n.source_range(), n.visibility()),
        (range(), Visibility::Protected)
    );
    check(n.clone().into(), n.id(), Some("A"), Some(range()));
}

#[test]
fn sub_symbols() {
    let owner = anchor(NodeKind::Function);

    let n = Field::new(
        "repo",
        "src/a.rs",
        "f",
        "u8",
        owner.clone(),
        Visibility::Public,
    )
    .unwrap();
    assert_eq!((n.name(), n.type_str()), ("f", "u8"));
    assert_eq!(
        (n.enclosing_type_id(), n.visibility()),
        (&owner, Visibility::Public)
    );
    check(n.clone().into(), n.id(), Some("f"), None);

    let n = GlobalVariable::new("repo", "src/a.rs", "G", Some("u8"), range()).unwrap();
    assert_eq!(
        (n.name(), n.type_str(), n.source_range()),
        ("G", Some("u8"), range())
    );
    check(n.clone().into(), n.id(), Some("G"), Some(range()));

    let n = Parameter::new("repo", "src/a.rs", "x", Some("u8"), 2, owner.clone()).unwrap();
    assert_eq!((n.name(), n.type_str(), n.position()), ("x", Some("u8"), 2));
    assert_eq!(n.enclosing_callable_id(), &owner);
    check(n.clone().into(), n.id(), Some("x"), None);

    let n = Statement::new("repo", "src/a.rs", "if", range(), owner.clone(), 4).unwrap();
    assert_eq!(
        (n.kind_tag(), n.source_range(), n.position_in_body()),
        ("if", range(), 4)
    );
    assert_eq!(n.enclosing_callable_id(), &owner);
    check(n.clone().into(), n.id(), None, Some(range()));

    let statement = n.id().clone();
    let n = Expression::new("repo", "src/a.rs", "call", range(), statement.clone(), 5).unwrap();
    assert_eq!(
        (n.kind_tag(), n.source_range(), n.position_in_statement()),
        ("call", range(), 5)
    );
    assert_eq!(n.enclosing_statement_id(), &statement);
    check(n.clone().into(), n.id(), None, Some(range()));
}

#[test]
fn non_code() {
    let file = anchor(NodeKind::NonCodeFile);

    let n = DocSection::new("repo", "a.md", "Intro", range(), file.clone()).unwrap();
    assert_eq!((n.heading(), n.source_range()), ("Intro", range()));
    assert_eq!(n.enclosing_non_code_file_id(), &file);
    check(n.clone().into(), n.id(), Some("Intro"), Some(range()));

    let n = Docstring::new("repo", "src/a.rs", file.clone(), range(), "beef").unwrap();
    assert_eq!((n.target_symbol_id(), n.text_hash()), (&file, "beef"));
    assert_eq!(n.source_range(), range());
    check(n.clone().into(), n.id(), None, Some(range()));

    let n = Comment::new(
        "repo",
        "src/a.rs",
        9,
        CommentTag::Fixme,
        "beef",
        Some(file.clone()),
    )
    .unwrap();
    assert_eq!(
        (n.start_line(), n.tag(), n.text_hash()),
        (9, CommentTag::Fixme, "beef")
    );
    assert_eq!(n.target_statement_id(), Some(&file));
    check(n.clone().into(), n.id(), None, None);

    let n = ConfigValue::new("repo", "a.toml", "db.url", "beef", range(), file.clone()).unwrap();
    assert_eq!((n.config_path(), n.value_hash()), ("db.url", "beef"));
    assert_eq!(
        (n.source_range(), n.enclosing_non_code_file_id()),
        (range(), &file)
    );
    check(n.clone().into(), n.id(), Some("db.url"), None);
}

#[test]
fn unresolved_symbol() {
    let from = anchor(NodeKind::Function);
    let n = UnresolvedSymbol::new(
        "repo",
        "src/a.rs",
        "u",
        Some(NodeKind::Method),
        from.clone(),
    )
    .unwrap();
    assert_eq!((n.name(), n.expected_kind()), ("u", Some(NodeKind::Method)));
    assert_eq!(n.referenced_from_id(), &from);
    check(n.clone().into(), n.id(), Some("u"), None);
}

type Wrap = fn(SurfaceFlowNode) -> Node;

#[test]
fn surface_flow_nodes() {
    let variants: [(NodeKind, Wrap); 10] = [
        (NodeKind::BehaviorTestSurface, Node::BehaviorTestSurface),
        (NodeKind::CliSurface, Node::CliSurface),
        (NodeKind::CredentialOperation, Node::CredentialOperation),
        (NodeKind::JobSurface, Node::JobSurface),
        (
            NodeKind::MiddlewareInstallation,
            Node::MiddlewareInstallation,
        ),
        (NodeKind::ProxySurface, Node::ProxySurface),
        (NodeKind::QueueSurface, Node::QueueSurface),
        (NodeKind::RouteSurface, Node::RouteSurface),
        (NodeKind::WebhookSurface, Node::WebhookSurface),
        (NodeKind::WorkerSurface, Node::WorkerSurface),
    ];
    let metadata = BTreeMap::from([("method".into(), "GET".into())]);
    for (kind, variant) in variants {
        assert!(is_surface_flow_kind(kind));
        let n = SurfaceFlowNode::new(
            kind,
            "repo",
            "src/a.rs",
            "s",
            "d",
            range(),
            metadata.clone(),
        )
        .unwrap();
        assert_eq!((n.path(), n.name(), n.detail()), ("src/a.rs", "s", "d"));
        assert_eq!((n.source_range(), n.metadata()), (range(), &metadata));
        let node = variant(n.clone());
        assert_eq!(node.kind(), kind);
        check(node, n.id(), Some("s"), Some(range()));
    }
}
