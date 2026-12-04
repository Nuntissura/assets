//! Structured prompt definitions, per-instance values and two-channel compilation.
#![forbid(unsafe_code)]
mod compile;
mod schema;
pub use compile::{compile, Compiled, RenderedField};
pub use schema::{
    Channel, Document, Field, FieldKind, FieldOption, FieldValue, Identity, IdentityMode,
    Template, NOT_VISIBLE,
};
