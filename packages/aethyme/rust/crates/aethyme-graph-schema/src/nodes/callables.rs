//! Callable node kinds: Function, Method, Lambda.
//!
//! All three implement the [`Callable`] trait. Required fields per
//! schema doc §3.2.

use serde::{Deserialize, Serialize};

use crate::NodeId;
use crate::common::{SourceRange, Visibility};

mod function;
mod lambda;
mod method;

pub use function::{Function, FunctionConstructionError};
pub use lambda::{Lambda, LambdaConstructionError};
pub use method::{Method, MethodConstructionError};

/// Parameter representation in a callable's inline signature.
///
/// Distinct from the `Parameter` node kind (commit 1.10): this is
/// the signature-level view (name + type + default value), whereas
/// the `Parameter` node is a first-class graph node addressable by
/// other graph nodes (e.g., future dataflow edges). The two carry
/// different information at different layers.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ParameterSignature {
    pub name: Box<str>,
    /// Type annotation, if the language has them and the parameter
    /// is annotated. Languages without static types omit this.
    pub type_str: Option<Box<str>>,
    /// Default value text, if any. Kept as a string rather than a
    /// typed value because default values can be arbitrary
    /// expressions in most languages.
    pub default_value: Option<Box<str>>,
}

/// Common protocol satisfied by every callable node kind.
///
/// Function, Method, and Lambda all expose this. Consumers that
/// don't care which specific kind they're working with (e.g.,
/// "find all callables in this file") use the trait; consumers
/// that need kind-specific fields (Method's receiver_type, Lambda's
/// assigned_name) match on the concrete struct.
pub trait Callable {
    fn id(&self) -> &NodeId;
    fn name(&self) -> &str;
    fn signature(&self) -> &str;
    fn parameters(&self) -> &[ParameterSignature];
    fn return_type(&self) -> Option<&str>;
    fn source_range(&self) -> SourceRange;
    fn visibility(&self) -> Visibility;
}
