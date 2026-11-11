//! omarchy-3dmouse: the helper behind the SpaceMouse Omarchy applet.
//!
//! The binary (`main.rs`) is a thin shell over these modules; they live in a
//! library so the integration tests in `tests/` can reach them.

pub mod bridge;
pub mod daemon;
pub mod engine;
pub mod mapping;
pub mod protocol;
pub mod stdin;
