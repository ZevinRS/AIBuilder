//! Building operations: shapes, palettes, automatic connections, scripts and projects.
pub mod connect;
pub mod data;
pub mod entities;
pub mod export;
pub mod import;
pub mod legacy;
pub mod limits;
pub mod loose;
pub mod model;
pub mod palette;
pub mod plan;
pub mod project;
pub mod script;
pub mod shape;


pub use project::Project;
pub use script::{Outcome, run};
