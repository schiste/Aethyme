//! Container node kinds: Repository, Directory, Module, File, NonCodeFile.
//!
//! Required fields per schema doc §3.1.

mod directory;
mod file;
mod module;
mod non_code_file;
mod package;
mod repository;

pub use directory::{Directory, DirectoryConstructionError};
pub use file::{File, FileConstructionError};
pub use module::{Module, ModuleConstructionError};
pub use non_code_file::{NonCodeFile, NonCodeFileConstructionError, NonCodeFormat};
pub use package::{Package, PackageConstructionError};
pub use repository::{Repository, RepositoryConstructionError};
