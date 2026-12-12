use crate::model::intern::InternedStr;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub enum EdgeKind {
    Contains,
    BelongsTo,
    Defines,
    Imports,
    Calls,
    References,
    Documents,
    Configures,
    EntrypointFor,
    Authorizes,
    Exposes,
    ForwardsTo,
    InstallsMiddleware,
    IssuesCredential,
    StoresCredential,
    UsesCredential,
    ValidatesCredential,
    RewritesHeader,
    TestedBy,
    /// A test function exercises the function or symbol at the target.
    /// Kept after existing variants because serialized stores use bincode's
    /// enum discriminants; old variants must retain their ordinals.
    Tests,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub struct Edge {
    pub from: InternedStr,
    pub to: InternedStr,
    pub kind: EdgeKind,
    pub confidence: u16,
    pub source: InternedStr,
}

impl Edge {
    pub fn new(
        from: impl Into<InternedStr>,
        to: impl Into<InternedStr>,
        kind: EdgeKind,
        confidence: u16,
        source: impl Into<InternedStr>,
    ) -> Self {
        Self {
            from: from.into(),
            to: to.into(),
            kind,
            confidence,
            source: source.into(),
        }
    }
}

pub(crate) fn edge_kind_label(kind: &EdgeKind) -> &'static str {
    match kind {
        EdgeKind::Contains => "contains",
        EdgeKind::BelongsTo => "belongs_to",
        EdgeKind::Defines => "defines",
        EdgeKind::Imports => "imports",
        EdgeKind::Calls => "calls",
        EdgeKind::References => "references",
        EdgeKind::Documents => "documents",
        EdgeKind::Configures => "configures",
        EdgeKind::EntrypointFor => "entrypoint_for",
        EdgeKind::Authorizes => "authorizes",
        EdgeKind::Exposes => "exposes",
        EdgeKind::ForwardsTo => "forwards_to",
        EdgeKind::InstallsMiddleware => "installs_middleware",
        EdgeKind::IssuesCredential => "issues_credential",
        EdgeKind::StoresCredential => "stores_credential",
        EdgeKind::UsesCredential => "uses_credential",
        EdgeKind::ValidatesCredential => "validates_credential",
        EdgeKind::RewritesHeader => "rewrites_header",
        EdgeKind::TestedBy => "tested_by",
        EdgeKind::Tests => "tests",
    }
}
