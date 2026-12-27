//! `From` conversions from each per-kind struct into [`Node`].

use super::Node;
use crate::{
    Class, Comment, ConfigValue, Directory, DocSection, Docstring, Enum, Expression, Field, File,
    Function, GlobalVariable, Interface, Lambda, Method, Module, NonCodeFile, Package, Parameter,
    Repository, Statement, Struct, Trait, TypeAlias, UnresolvedSymbol,
};

// Conversions from each per-kind struct into Node. Saves callers
// from writing `Node::Function(f)` everywhere.
macro_rules! impl_node_from {
    ($ty:ty, $variant:ident) => {
        impl From<$ty> for Node {
            fn from(value: $ty) -> Self {
                Node::$variant(value)
            }
        }
    };
}

impl_node_from!(Directory, Directory);
impl_node_from!(File, File);
impl_node_from!(Module, Module);
impl_node_from!(NonCodeFile, NonCodeFile);
impl_node_from!(Repository, Repository);
impl_node_from!(Package, Package);
impl_node_from!(Function, Function);
impl_node_from!(Lambda, Lambda);
impl_node_from!(Method, Method);
impl_node_from!(Class, Class);
impl_node_from!(Enum, Enum);
impl_node_from!(Interface, Interface);
impl_node_from!(Struct, Struct);
impl_node_from!(Trait, Trait);
impl_node_from!(TypeAlias, TypeAlias);
impl_node_from!(Expression, Expression);
impl_node_from!(Field, Field);
impl_node_from!(GlobalVariable, GlobalVariable);
impl_node_from!(Parameter, Parameter);
impl_node_from!(Statement, Statement);
impl_node_from!(Comment, Comment);
impl_node_from!(ConfigValue, ConfigValue);
impl_node_from!(DocSection, DocSection);
impl_node_from!(Docstring, Docstring);
impl_node_from!(UnresolvedSymbol, UnresolvedSymbol);
