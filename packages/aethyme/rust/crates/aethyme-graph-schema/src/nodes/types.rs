//! Type-defining node kinds: Class, Struct, Interface, Trait, Enum, TypeAlias.
//!
//! Required fields per schema doc §3.3. Four kinds (Class, Struct,
//! Interface, Trait) share an identical field set; Enum adds
//! `variants[]`, TypeAlias adds `target_type`. The fields are
//! duplicated across structs rather than abstracted (forever-schema
//! bias toward explicit over clever).

mod basic;
mod enumeration;
mod type_alias;

pub use basic::{
    Class, ClassConstructionError, Interface, InterfaceConstructionError, Struct,
    StructConstructionError, Trait, TraitConstructionError,
};
pub use enumeration::{Enum, EnumConstructionError, EnumVariant};
pub use type_alias::{TypeAlias, TypeAliasConstructionError};
