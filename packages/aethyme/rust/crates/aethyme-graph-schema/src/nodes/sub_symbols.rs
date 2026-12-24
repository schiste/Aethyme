//! Sub-symbol node kinds: Field, GlobalVariable, Parameter,
//! Statement, Expression.
//!
//! Required fields per schema doc §3.4. Statement and Expression are
//! tier-2/tier-3 materialization respectively — they exist in the
//! schema but are only emitted to fragments when an intent asks for
//! statement- or expression-level evidence.

mod expression;
mod field;
mod global_variable;
mod parameter;
mod statement;

pub use expression::{Expression, ExpressionConstructionError};
pub use field::{Field, FieldConstructionError};
pub use global_variable::{GlobalVariable, GlobalVariableConstructionError};
pub use parameter::{Parameter, ParameterConstructionError};
pub use statement::{Statement, StatementConstructionError};
