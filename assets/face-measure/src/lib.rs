//! Deterministic face measurements on the CPU (tract ONNX, no GPU, no Python).
//!
//! The host finds the faces (any detector that gives a box and five points: YuNet, SCRFD,
//! RetinaFace) and owns which model files are used; this crate measures:
//!
//! - [`align`]: the five-point ArcFace 112 x 112 crop;
//! - [`aligned`]: models that read that crop: likeness embeddings, face quality;
//! - [`landmarks`]: PIPNet 98 points;
//! - [`geometry`]: proportions and head pose from the points;
//! - [`likeness`]: one face against a reference set, with the set's own baseline.
//!
//! [`Measurer`] ties them together for one face. Every number ranks and flags; none of them
//! decides identity. See `README.md`.

pub mod align;
pub mod aligned;
pub mod geometry;
pub mod landmarks;
pub mod likeness;
mod onnx;

use image::RgbImage;
use serde::{Deserialize, Serialize};

pub use aligned::{AlignedModel, AlignedSpec};
pub use geometry::{Pose, Proportions};
pub use landmarks::{LandmarkModel, Landmarks};
pub use likeness::{Baseline, Likeness, Reference, ReferenceSet};
pub use onnx::Output;

/// One face as a detector gives it, in image pixels: `[x, y, width, height]` and five points
/// (left eye, right eye, nose tip, left mouth corner, right mouth corner; "left" = image left).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Face {
    pub bbox: [f32; 4],
    pub points: [[f32; 2]; 5],
    pub score: f32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MeasureError {
    /// A model file could not be read as the model it was named as.
    Model { what: String, reason: String },
    /// A model ran and failed, or answered with something unusable.
    Inference { what: String, reason: String },
    /// The caller passed something that cannot be measured.
    Input { reason: String },
}

impl MeasureError {
    pub(crate) fn model(what: &str, reason: impl Into<String>) -> Self {
        MeasureError::Model { what: what.to_string(), reason: reason.into() }
    }
    pub(crate) fn inference(what: &str, reason: impl Into<String>) -> Self {
        MeasureError::Inference { what: what.to_string(), reason: reason.into() }
    }
    pub(crate) fn input(reason: impl Into<String>) -> Self {
        MeasureError::Input { reason: reason.into() }
    }
}

impl std::fmt::Display for MeasureError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MeasureError::Model { what, reason } => write!(f, "The {what} could not be loaded: {reason}"),
            MeasureError::Inference { what, reason } => write!(f, "The {what} failed: {reason}"),
            MeasureError::Input { reason } => write!(f, "Cannot measure this: {reason}"),
        }
    }
}

impl std::error::Error for MeasureError {}

/// Everything measured about one face. A part is `None` when its model was not loaded.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FaceMeasurement {
    pub face: Face,
    /// Face height in pixels (the box), to judge whether the numbers can be trusted at all.
    pub face_px: f32,
    /// Pose from the 98 points when landmarks ran, else from the five detector points.
    pub pose: Option<Pose>,
    pub pose_from: String,
    pub landmarks: Option<Landmarks>,
    pub proportions: Option<Proportions>,
    /// L2-normalised likeness embedding (to compare with a [`ReferenceSet`] of the same engine).
    pub embedding: Option<Vec<f32>>,
    pub quality: Option<f32>,
    pub alignment: String,
}

/// The models a host loaded. Any of them may be missing; that part is then not measured.
#[derive(Default)]
pub struct Measurer {
    pub embedder: Option<AlignedModel>,
    pub quality: Option<AlignedModel>,
    pub landmarks: Option<LandmarkModel>,
}

impl Measurer {
    /// Measures one face of `image` (upright pixels, as the person sees the picture).
    pub fn measure(&self, image: &RgbImage, face: &Face) -> Result<FaceMeasurement, MeasureError> {
        let needs_crop = self.embedder.is_some() || self.quality.is_some();
        let crop = if needs_crop { Some(align::align_112(image, &face.points).ok_or_else(|| MeasureError::input("the five face points are degenerate"))?) } else { None };
        let embedding = match (&self.embedder, &crop) {
            (Some(model), Some(crop)) => Some(model.embed(crop)?),
            _ => None,
        };
        let quality = match (&self.quality, &crop) {
            (Some(model), Some(crop)) => Some(model.score(crop)?),
            _ => None,
        };
        let landmarks = match &self.landmarks {
            Some(model) => Some(model.detect(image, face.bbox)?),
            None => None,
        };
        let from_98 = landmarks.as_ref().and_then(|found| geometry::pose_from_98(&found.points));
        let (pose, pose_from) = match from_98 {
            Some(pose) => (Some(pose), "98 landmarks"),
            None => (geometry::pose_from_five(&face.points), "5 detector points"),
        };
        let proportions = landmarks.as_ref().and_then(|found| geometry::proportions(&found.points));
        Ok(FaceMeasurement {
            face: face.clone(),
            face_px: face.bbox[3],
            pose,
            pose_from: pose_from.to_string(),
            landmarks,
            proportions,
            embedding,
            quality,
            alignment: align::ALIGNMENT_VERSION.to_string(),
        })
    }
}
