//! Class, Struct, Interface and Trait, which share one field set.

use serde::{Deserialize, Serialize};

use crate::common::{SourceRange, Visibility};
use crate::{NodeId, NodeKind};

/// Shared shape for the basic type-defining kinds.
macro_rules! basic_type_defining_struct {
    ($name:ident, $kind:expr, $err:ident) => {
        #[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
        pub struct $name {
            id: NodeId,
            name: Box<str>,
            source_range: SourceRange,
            visibility: Visibility,
        }

        impl $name {
            pub fn new(
                repo: &str,
                file_path: &str,
                name: &str,
                source_range: SourceRange,
                visibility: Visibility,
            ) -> Result<Self, $err> {
                if name.is_empty() {
                    return Err($err::EmptyName);
                }
                if file_path.is_empty() {
                    return Err($err::EmptyFilePath);
                }
                let id = NodeId::new($kind, repo, file_path, name).map_err($err::Id)?;
                Ok(Self {
                    id,
                    name: name.into(),
                    source_range,
                    visibility,
                })
            }

            pub fn id(&self) -> &NodeId {
                &self.id
            }
            pub fn name(&self) -> &str {
                &self.name
            }
            pub fn source_range(&self) -> SourceRange {
                self.source_range
            }
            pub fn visibility(&self) -> Visibility {
                self.visibility
            }
        }

        #[derive(Debug, Clone, PartialEq, Eq)]
        pub enum $err {
            EmptyName,
            EmptyFilePath,
            Id(crate::NodeIdConstructionError),
        }

        impl std::fmt::Display for $err {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                match self {
                    Self::EmptyName => write!(f, "{}: name must not be empty", stringify!($name)),
                    Self::EmptyFilePath => {
                        write!(f, "{}: file_path must not be empty", stringify!($name))
                    }
                    Self::Id(e) => write!(f, "{}: ID construction failed: {e}", stringify!($name)),
                }
            }
        }

        impl std::error::Error for $err {}
    };
}

basic_type_defining_struct!(Class, NodeKind::Class, ClassConstructionError);
basic_type_defining_struct!(Struct, NodeKind::Struct, StructConstructionError);
basic_type_defining_struct!(Interface, NodeKind::Interface, InterfaceConstructionError);
basic_type_defining_struct!(Trait, NodeKind::Trait, TraitConstructionError);
