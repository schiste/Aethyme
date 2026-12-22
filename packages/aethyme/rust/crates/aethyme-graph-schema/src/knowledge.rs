//! Private-upgrade boundary. Use named JSON fields and variants only.
use serde::{Deserialize, Serialize};

pub mod profiles;
mod validation;
pub use validation::Audit;

#[cfg(test)]
mod tests;

pub const VERSION: u32 = 2;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Domain,
    Concept,
    Capability,
    Requirement,
    Decision,
    Component,
    Document,
    Section,
    Symbol,
    Test,
    Configuration,
    Event,
    Evidence,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Layer {
    Intent,
    Observed,
    Experience,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Visibility {
    Public,
    Internal,
    Restricted,
    Private,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceRange {
    pub path: String,
    pub revision: String,
    pub start_line: u32,
    pub end_line: u32,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileRef {
    pub id: String,
    pub revision: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Node {
    pub id: String,
    pub kind: Kind,
    pub layer: Layer,
    pub home: Option<String>,
    pub source: Option<SourceRange>,
    pub partial: bool,
    pub profile: Option<ProfileRef>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Relation {
    Contains,
    Supersedes,
    DerivedFrom,
    References,
    Related,
    Implements,
    Verifies,
    Supports,
    Broader,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Edge {
    pub from: String,
    pub to: String,
    pub relation: Relation,
    pub qualifier: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Graph {
    pub schema_version: u32,
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
}

impl Graph {
    /// Reverse traversal reuses the original edge, so qualifiers never diverge.
    pub fn incoming<'a>(
        &'a self,
        id: &'a str,
        relation: Relation,
    ) -> impl Iterator<Item = &'a Edge> {
        self.edges
            .iter()
            .filter(move |e| e.to == id && e.relation == relation)
    }

    /// Build a canonical derived view without mutating authored inputs.
    pub fn rebuild(mut nodes: Vec<Node>, mut edges: Vec<Edge>) -> Result<Self, Audit> {
        nodes.sort_by(|a, b| a.id.cmp(&b.id));
        edges.sort();
        Self {
            schema_version: VERSION,
            nodes,
            edges,
        }
        .checked()
    }

    pub fn checked(self) -> Result<Self, Audit> {
        let audit = self.audit();
        if audit.action.is_some() {
            Err(audit)
        } else {
            Ok(self)
        }
    }
}

pub mod domains;
