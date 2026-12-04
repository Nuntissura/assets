//! PIPNet 98-point facial landmarks (WFLW layout), ported from the Facial app
//! (`product/src/landmarks.rs`).
//!
//! Model: `pipnet_r18_wflw_98.onnx` (yakhyo/pipnet-onnx, MIT; upstream PIPNet MIT). Input: a
//! square 1.2x crop around the face box, 256 x 256, ImageNet-normalised RGB. Outputs (5):
//! `cls`, `x`, `y` (1, 98, 8, 8) and `nb_x`, `nb_y` (1, 980, 8, 8). Decode: per landmark the
//! argmax cell plus offsets, merged with the neighbour predictions of the vendored WFLW
//! meanface (the reference PIPNet merge).
//!
//! WFLW indices used in this crate: 0-32 jaw line (0 and 32 at the ears, 16 the chin), 33-41
//! and 42-50 the brows (image left, image right), 51-54 the nose bridge to the tip, 55-59 the
//! nostril line, 60-67 and 68-75 the eyes (60/64 and 68/72 the corners), 76-95 the mouth
//! (76 and 82 the corners), 96 and 97 the pupils.

use image::RgbImage;
use serde::{Deserialize, Serialize};

use crate::{onnx::Network, MeasureError};

const MEANFACE: &str = include_str!("../data/wflw_meanface.txt");
pub const POINTS: usize = 98;
const NEIGHBOURS: usize = 10;
const INPUT: usize = 256;
const GRID: usize = 8;
/// Face crop around the detector box (the reference PIPNet demo uses 1.2x).
const CROP_SCALE: f32 = 1.2;
const IMAGENET_MEAN: [f32; 3] = [0.485, 0.456, 0.406];
const IMAGENET_STD: [f32; 3] = [0.229, 0.224, 0.225];

/// 98 points in image pixels and how sure the network was of each (sigmoid of its peak, 0..1;
/// localisation sharpness, not occlusion).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Landmarks {
    pub points: Vec<[f32; 2]>,
    pub confidence: Vec<f32>,
}

impl Landmarks {
    pub fn confidence_min(&self) -> f32 {
        self.confidence.iter().copied().fold(f32::INFINITY, f32::min)
    }

    /// The five alignment points from the 98: pupils, nose tip, mouth corners (image left first).
    pub fn five(&self) -> Option<[[f32; 2]; 5]> {
        (self.points.len() == POINTS).then(|| [self.points[96], self.points[97], self.points[54], self.points[76], self.points[82]])
    }
}

pub struct LandmarkModel {
    network: Network,
    /// reverse[t] = every (source s, neighbour slot k) whose meanface neighbour k is t.
    reverse: Vec<Vec<(usize, usize)>>,
}

impl LandmarkModel {
    /// Loads the PIPNet file and checks its five outputs on a blank crop.
    pub fn load(bytes: &[u8]) -> Result<LandmarkModel, MeasureError> {
        let network = Network::load(bytes, &[1, 3, INPUT, INPUT], "landmark model")?;
        let meanface = meanface()?;
        let model = LandmarkModel { network, reverse: reverse_index(&neighbour_index(&meanface)) };
        let outputs = model.network.run(vec![0.0; 3 * INPUT * INPUT], "landmark model")?;
        let plain = vec![1, POINTS, GRID, GRID];
        let nb = vec![1, POINTS * NEIGHBOURS, GRID, GRID];
        let expected = [&plain, &plain, &plain, &nb, &nb];
        if outputs.len() < 5 || outputs.iter().zip(expected).any(|(output, shape)| &output.shape != shape) {
            return Err(MeasureError::model("landmark model", format!("outputs {:?} are not the PIPNet WFLW-98 layout", outputs.iter().map(|o| o.shape.clone()).collect::<Vec<_>>())));
        }
        Ok(model)
    }

    /// The 98 points of the face in `face_box` (`[x, y, width, height]` in image pixels).
    pub fn detect(&self, image: &RgbImage, face_box: [f32; 4]) -> Result<Landmarks, MeasureError> {
        let (iw, ih) = image.dimensions();
        let [bx, by, bw, bh] = face_box;
        if iw == 0 || ih == 0 || !face_box.iter().all(|v| v.is_finite()) || bw <= 0.0 || bh <= 0.0 {
            return Err(MeasureError::input("an empty picture or face box"));
        }
        let (cx, cy, side) = (bx + bw / 2.0, by + bh / 2.0, bw.max(bh) * CROP_SCALE);
        let x0 = (cx - side / 2.0).max(0.0).floor();
        let y0 = (cy - side / 2.0).max(0.0).floor();
        let x1 = (cx + side / 2.0).min(iw as f32).ceil();
        let y1 = (cy + side / 2.0).min(ih as f32).ceil();
        let (cw, ch) = (x1 - x0, y1 - y0);
        if cw < 8.0 || ch < 8.0 {
            return Err(MeasureError::input("the face is too small for landmarks"));
        }
        let crop = image::imageops::crop_imm(image, x0 as u32, y0 as u32, cw as u32, ch as u32).to_image();
        let resized = image::imageops::resize(&crop, INPUT as u32, INPUT as u32, image::imageops::FilterType::Triangle);
        let plane = INPUT * INPUT;
        let mut values = vec![0f32; 3 * plane];
        for (x, y, pixel) in resized.enumerate_pixels() {
            let at = y as usize * INPUT + x as usize;
            for c in 0..3 {
                values[c * plane + at] = (pixel[c] as f32 / 255.0 - IMAGENET_MEAN[c]) / IMAGENET_STD[c];
            }
        }
        let outputs = self.network.run(values, "landmark model")?;
        let (direct, neighbours, confidence) = decode_maps(&outputs[0].values, &outputs[1].values, &outputs[2].values, &outputs[3].values, &outputs[4].values);
        let merged = merge(&direct, &neighbours, &self.reverse);
        Ok(Landmarks { points: merged.iter().map(|(px, py)| [x0 + px * cw, y0 + py * ch]).collect(), confidence })
    }
}

pub(crate) fn meanface() -> Result<Vec<[f32; 2]>, MeasureError> {
    let values: Vec<f32> = MEANFACE.split_whitespace().map(str::parse).collect::<Result<_, _>>().map_err(|e| MeasureError::model("meanface", format!("{e}")))?;
    if values.len() != POINTS * 2 {
        return Err(MeasureError::model("meanface", format!("{} values instead of {}", values.len(), POINTS * 2)));
    }
    Ok(values.chunks(2).map(|pair| [pair[0], pair[1]]).collect())
}

/// For each point its ten nearest meanface points (itself excluded).
fn neighbour_index(meanface: &[[f32; 2]]) -> Vec<[usize; NEIGHBOURS]> {
    meanface
        .iter()
        .enumerate()
        .map(|(i, a)| {
            let mut near: Vec<(usize, f32)> = meanface.iter().enumerate().filter(|(j, _)| *j != i).map(|(j, b)| (j, (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2))).collect();
            near.sort_by(|x, y| x.1.total_cmp(&y.1));
            std::array::from_fn(|k| near[k].0)
        })
        .collect()
}

fn reverse_index(index: &[[usize; NEIGHBOURS]]) -> Vec<Vec<(usize, usize)>> {
    let mut reverse = vec![Vec::new(); index.len()];
    for (s, row) in index.iter().enumerate() {
        for (k, &t) in row.iter().enumerate() {
            reverse[t].push((s, k));
        }
    }
    reverse
}

#[allow(clippy::type_complexity)]
fn decode_maps(cls: &[f32], off_x: &[f32], off_y: &[f32], nb_x: &[f32], nb_y: &[f32]) -> (Vec<(f32, f32)>, Vec<Vec<(f32, f32)>>, Vec<f32>) {
    let cells = GRID * GRID;
    let (mut direct, mut neighbours, mut confidence) = (Vec::with_capacity(POINTS), Vec::with_capacity(POINTS), Vec::with_capacity(POINTS));
    for i in 0..POINTS {
        let map = &cls[i * cells..(i + 1) * cells];
        let (best_at, best) = map.iter().enumerate().fold((0usize, f32::NEG_INFINITY), |acc, (at, &v)| if v > acc.1 { (at, v) } else { acc });
        let (row, col) = ((best_at / GRID) as f32, (best_at % GRID) as f32);
        confidence.push(1.0 / (1.0 + (-best).exp()));
        direct.push(((col + off_x[i * cells + best_at]) / GRID as f32, (row + off_y[i * cells + best_at]) / GRID as f32));
        neighbours.push((0..NEIGHBOURS).map(|k| {
            let at = (i * NEIGHBOURS + k) * cells + best_at;
            ((col + nb_x[at]) / GRID as f32, (row + nb_y[at]) / GRID as f32)
        }).collect());
    }
    (direct, neighbours, confidence)
}

fn merge(direct: &[(f32, f32)], neighbours: &[Vec<(f32, f32)>], reverse: &[Vec<(usize, usize)>]) -> Vec<(f32, f32)> {
    direct
        .iter()
        .enumerate()
        .map(|(t, &(dx, dy))| {
            let (mut sx, mut sy, mut n) = (dx, dy, 1.0f32);
            for &(s, k) in &reverse[t] {
                let (nx, ny) = neighbours[s][k];
                sx += nx;
                sy += ny;
                n += 1.0;
            }
            (sx / n, sy / n)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_meanface_parses_and_every_point_has_ten_other_neighbours() {
        let meanface = meanface().unwrap();
        assert_eq!(meanface.len(), POINTS);
        for (i, row) in neighbour_index(&meanface).iter().enumerate() {
            assert!(!row.contains(&i));
            assert_eq!(row.iter().collect::<std::collections::BTreeSet<_>>().len(), NEIGHBOURS);
        }
    }

    #[test]
    fn a_peak_and_its_offsets_give_the_point_and_its_confidence() {
        let cells = GRID * GRID;
        let mut cls = vec![-10.0f32; POINTS * cells];
        let (mut off_x, mut off_y) = (vec![0f32; POINTS * cells], vec![0f32; POINTS * cells]);
        let nb = vec![0f32; POINTS * NEIGHBOURS * cells];
        let at = 2 * GRID + 3;
        cls[5 * cells + at] = 10.0;
        off_x[5 * cells + at] = 0.5;
        off_y[5 * cells + at] = 0.25;
        let (direct, neighbours, confidence) = decode_maps(&cls, &off_x, &off_y, &nb, &nb);
        assert!((direct[5].0 - 3.5 / 8.0).abs() < 1e-6 && (direct[5].1 - 2.25 / 8.0).abs() < 1e-6);
        assert!(confidence[5] > 0.99 && confidence[0] < 0.01);
        assert_eq!(neighbours[5].len(), NEIGHBOURS);
    }

    #[test]
    fn the_merge_averages_a_point_with_the_neighbours_that_predict_it() {
        let merged = merge(&[(0.2, 0.2), (0.8, 0.8)], &[vec![(0.0, 0.0)], vec![(0.4, 0.4)]], &[vec![(1, 0)], vec![]]);
        assert!((merged[0].0 - 0.3).abs() < 1e-6 && (merged[1].0 - 0.8).abs() < 1e-6);
    }
}
