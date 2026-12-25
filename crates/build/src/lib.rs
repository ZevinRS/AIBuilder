//! Building operations: shapes, palettes, automatic connections, scripts and projects.
pub mod connect;
pub mod data;
pub mod palette;
pub mod project;
pub mod script;
pub mod shape;
pub mod survival;

pub use project::Project;
pub use script::{Outcome, run};
