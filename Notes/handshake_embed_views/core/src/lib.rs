//! Toolkit-independent media view state and interaction contracts.
//!
//! Hosts own rendering, fetching, decoded media, document/workspace identity,
//! persistence and explicit user actions. No decoder, toolkit, transport or
//! process-launch dependency is present in this crate.

pub mod album_view;
pub mod image_view;
pub mod slideshow_view;
pub mod video_view;
