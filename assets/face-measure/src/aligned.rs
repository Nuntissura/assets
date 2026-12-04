//! Models that read the 112 x 112 template crop of [`crate::align`]: likeness embedders
//! (ArcFace / InsightFace, AuraFace, SFace) and face-quality regressors (eDifFIQA). Which file
//! and which normalisation is the host's choice ([`AlignedSpec`]); the crate never guesses.

use image::RgbImage;
use serde::{Deserialize, Serialize};

use crate::{onnx::Network, MeasureError};

/// How a model wants the aligned crop: side, channel order and `(value - mean) / std` per channel.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AlignedSpec {
    /// Crop side in pixels (112 for every model named here).
    pub size: u32,
    /// `true`: channels R, G, B; `false`: B, G, R.
    pub rgb: bool,
    pub mean: [f32; 3],
    pub std: [f32; 3],
}

impl AlignedSpec {
    /// InsightFace / AuraFace / eDifFIQA: RGB, `(x - 127.5) / 127.5`.
    pub fn insightface() -> AlignedSpec {
        AlignedSpec { size: 112, rgb: true, mean: [127.5; 3], std: [127.5; 3] }
    }

    fn check(&self) -> Result<(), MeasureError> {
        if self.size != crate::align::ALIGNED_SIZE {
            return Err(MeasureError::input(format!("aligned models read a {0} x {0} crop; the spec asks for {1}", crate::align::ALIGNED_SIZE, self.size)));
        }
        if self.std.iter().any(|s| !s.is_finite() || *s == 0.0) || self.mean.iter().any(|m| !m.is_finite()) {
            return Err(MeasureError::input("mean must be finite and std finite and not zero"));
        }
        Ok(())
    }
}

/// A network that reads the aligned crop and answers with one vector.
pub struct AlignedModel {
    spec: AlignedSpec,
    network: Network,
    what: String,
    output_len: usize,
}

impl AlignedModel {
    /// Loads `bytes` and runs it once on a grey crop, so a wrong file fails here, not later.
    pub fn load(bytes: &[u8], spec: AlignedSpec, what: &str) -> Result<AlignedModel, MeasureError> {
        spec.check()?;
        let size = spec.size as usize;
        let network = Network::load(bytes, &[1, 3, size, size], what)?;
        let mut model = AlignedModel { spec, network, what: what.to_string(), output_len: 0 };
        let first = model.run(&RgbImage::from_pixel(112, 112, image::Rgb([128, 128, 128])))?;
        if first.is_empty() {
            return Err(MeasureError::model(what, "the model answered with no numbers"));
        }
        model.output_len = first.len();
        Ok(model)
    }

    pub fn spec(&self) -> &AlignedSpec {
        &self.spec
    }

    /// How many numbers the model answers with (512 for ArcFace-style embedders, 1 for quality).
    pub fn output_len(&self) -> usize {
        self.output_len
    }

    /// The first output of the model for this crop, as given.
    pub fn run(&self, crop: &RgbImage) -> Result<Vec<f32>, MeasureError> {
        let size = self.spec.size;
        if crop.dimensions() != (size, size) {
            return Err(MeasureError::input(format!("the crop is {:?}, not {size} x {size}", crop.dimensions())));
        }
        let plane = (size * size) as usize;
        let mut values = vec![0f32; 3 * plane];
        for (x, y, pixel) in crop.enumerate_pixels() {
            let at = (y * size + x) as usize;
            for c in 0..3 {
                let source = if self.spec.rgb { pixel[c] } else { pixel[2 - c] };
                values[c * plane + at] = (source as f32 - self.spec.mean[c]) / self.spec.std[c];
            }
        }
        let outputs = self.network.run(values, &self.what)?;
        Ok(outputs.into_iter().next().map(|output| output.values).unwrap_or_default())
    }

    /// The answer as a likeness embedding: L2-normalised. Refused when the vector has no length.
    pub fn embed(&self, crop: &RgbImage) -> Result<Vec<f32>, MeasureError> {
        normalise(self.run(crop)?).ok_or_else(|| MeasureError::inference(&self.what, "the embedding has no length"))
    }

    /// The answer as one score (face quality): the first number.
    pub fn score(&self, crop: &RgbImage) -> Result<f32, MeasureError> {
        self.run(crop)?.first().copied().ok_or_else(|| MeasureError::inference(&self.what, "no score"))
    }
}

/// `v / |v|`, or `None` for a zero vector.
pub fn normalise(mut v: Vec<f32>) -> Option<Vec<f32>> {
    let length = v.iter().map(|x| (*x as f64) * (*x as f64)).sum::<f64>().sqrt();
    if !(length > 1e-12) {
        return None;
    }
    v.iter_mut().for_each(|x| *x = (*x as f64 / length) as f32);
    Some(v)
}
