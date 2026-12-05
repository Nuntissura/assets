//! Toolkit-independent gutter state shared by rendering adapters.
//!
//! Breakpoints use zero-based buffer lines. The host owns document identity,
//! persistence, debug-adapter publication and UI lifecycle. This crate has no
//! dependencies, rendering, channels or filesystem effects.

pub mod breakpoints;

pub use breakpoints::{BreakpointAction, BreakpointEvent, BreakpointSet};
