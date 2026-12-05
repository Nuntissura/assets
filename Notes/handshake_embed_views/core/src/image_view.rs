//! Toolkit-independent image interaction mode used by rendering adapters.

/// Authoritative interaction contract for an image instance. Thumbnail/cell images are controls;
/// full-size, slideshow, album-modal, and video-poster images are static content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageInteraction {
    Clickable,
    Static,
}

