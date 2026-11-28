//! boat-build: turn a Dockerfile subset into boat.dev saved snapshots. See docs/plan.md.

pub mod context;
pub mod dockerfile;
pub mod error;
pub mod key;
pub mod plan;
pub mod render;

pub use error::{Error, Result};
