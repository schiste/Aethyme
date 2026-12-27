//! [`Callable`] for [`Method`].

use super::Method;
use crate::NodeId;
use crate::common::{SourceRange, Visibility};
use crate::nodes::callables::{Callable, ParameterSignature};

impl Callable for Method {
    fn id(&self) -> &NodeId {
        &self.id
    }
    fn name(&self) -> &str {
        &self.name
    }
    fn signature(&self) -> &str {
        &self.signature
    }
    fn parameters(&self) -> &[ParameterSignature] {
        &self.parameters
    }
    fn return_type(&self) -> Option<&str> {
        self.return_type.as_deref()
    }
    fn source_range(&self) -> SourceRange {
        self.source_range
    }
    fn visibility(&self) -> Visibility {
        self.visibility
    }
}
