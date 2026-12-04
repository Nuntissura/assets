//! Five-point similarity alignment to the canonical ArcFace 112 x 112 template.
//!
//! Ported from the Facial app (`product/src/identity.rs`, `align_112`): a least-squares
//! similarity transform maps the five points (left eye, right eye, nose, left mouth corner,
//! right mouth corner, in image pixels) onto the template, and the crop is sampled bilinearly.
//! Likeness embedders (ArcFace, AuraFace, SFace) and eDifFIQA all read this crop.

use image::{Rgb, RgbImage};

/// The crop side the template is defined for.
pub const ALIGNED_SIZE: u32 = 112;

/// Canonical ArcFace destination points for a 112 x 112 crop, in the order of [`crate::Face`]'s points.
pub const ARCFACE_TEMPLATE: [[f32; 2]; 5] = [
    [38.2946, 51.6963],
    [73.5318, 51.5014],
    [56.0252, 71.7366],
    [41.5493, 92.3655],
    [70.7299, 92.2041],
];

/// Names this alignment in results, so a cached number says how its crop was made.
pub const ALIGNMENT_VERSION: &str = "arcface-five-point-112-v1";

/// `(x, y) -> (a*x - b*y + tx, b*x + a*y + ty)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Similarity {
    pub a: f32,
    pub b: f32,
    pub tx: f32,
    pub ty: f32,
}

impl Similarity {
    /// Scale of the transform (template pixels per image pixel).
    pub fn scale(&self) -> f32 {
        (self.a * self.a + self.b * self.b).sqrt()
    }

    /// Rotation in degrees that the transform applies (positive = counter-clockwise on screen).
    pub fn rotation_degrees(&self) -> f32 {
        self.b.atan2(self.a).to_degrees()
    }
}

/// Least-squares similarity from `src` onto `dst`. `None` when the points are degenerate.
pub fn solve_similarity(src: &[[f32; 2]; 5], dst: &[[f32; 2]; 5]) -> Option<Similarity> {
    // Normal equations A^T A p = A^T b; each point gives the rows
    //   [x, -y, 1, 0] . p = X   and   [y, x, 0, 1] . p = Y.
    let mut ata = [[0f64; 4]; 4];
    let mut atb = [0f64; 4];
    for i in 0..5 {
        let (x, y) = (src[i][0] as f64, src[i][1] as f64);
        let (xx, yy) = (dst[i][0] as f64, dst[i][1] as f64);
        for (coeff, rhs) in [([x, -y, 1.0, 0.0], xx), ([y, x, 0.0, 1.0], yy)] {
            for r in 0..4 {
                for c in 0..4 {
                    ata[r][c] += coeff[r] * coeff[c];
                }
                atb[r] += coeff[r] * rhs;
            }
        }
    }
    let p = solve4(ata, atb)?;
    let similarity = Similarity { a: p[0] as f32, b: p[1] as f32, tx: p[2] as f32, ty: p[3] as f32 };
    (similarity.scale() > 1e-6 && [similarity.a, similarity.b, similarity.tx, similarity.ty].iter().all(|v| v.is_finite())).then_some(similarity)
}

/// Gaussian elimination with partial pivoting.
fn solve4(mut a: [[f64; 4]; 4], mut b: [f64; 4]) -> Option<[f64; 4]> {
    for col in 0..4 {
        let pivot = (col..4).max_by(|&x, &y| a[x][col].abs().total_cmp(&a[y][col].abs()))?;
        if a[pivot][col].abs() < 1e-12 {
            return None;
        }
        a.swap(col, pivot);
        b.swap(col, pivot);
        for r in 0..4 {
            if r == col {
                continue;
            }
            let factor = a[r][col] / a[col][col];
            for c in col..4 {
                a[r][c] -= factor * a[col][c];
            }
            b[r] -= factor * b[col];
        }
    }
    Some([b[0] / a[0][0], b[1] / a[1][1], b[2] / a[2][2], b[3] / a[3][3]])
}

/// The 112 x 112 template crop for a face with these five points. `None` for degenerate points.
/// Pixels outside the picture are black, as in the reference implementations.
pub fn align_112(image: &RgbImage, points: &[[f32; 2]; 5]) -> Option<RgbImage> {
    let t = solve_similarity(points, &ARCFACE_TEMPLATE)?;
    let det = t.a * t.a + t.b * t.b;
    let (w, h) = image.dimensions();
    if w == 0 || h == 0 {
        return None;
    }
    let mut out = RgbImage::new(ALIGNED_SIZE, ALIGNED_SIZE);
    for oy in 0..ALIGNED_SIZE {
        for ox in 0..ALIGNED_SIZE {
            // Inverse of the similarity: src = L^-1 (dst - t).
            let dx = ox as f32 - t.tx;
            let dy = oy as f32 - t.ty;
            let sx = (t.a * dx + t.b * dy) / det;
            let sy = (-t.b * dx + t.a * dy) / det;
            out.put_pixel(ox, oy, Rgb(bilinear(image, sx, sy)));
        }
    }
    Some(out)
}

/// Bilinear sample; outside the picture is black.
fn bilinear(image: &RgbImage, sx: f32, sy: f32) -> [u8; 3] {
    let (w, h) = image.dimensions();
    if !(sx >= 0.0 && sy >= 0.0 && sx <= (w - 1) as f32 && sy <= (h - 1) as f32) {
        return [0, 0, 0];
    }
    let (x0, y0) = (sx.floor() as u32, sy.floor() as u32);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (fx, fy) = (sx - x0 as f32, sy - y0 as f32);
    let (p00, p10, p01, p11) = (image.get_pixel(x0, y0), image.get_pixel(x1, y0), image.get_pixel(x0, y1), image.get_pixel(x1, y1));
    let mut out = [0u8; 3];
    for c in 0..3 {
        let top = p00[c] as f32 * (1.0 - fx) + p10[c] as f32 * fx;
        let bottom = p01[c] as f32 * (1.0 - fx) + p11[c] as f32 * fx;
        out[c] = (top * (1.0 - fy) + bottom * fy).round().clamp(0.0, 255.0) as u8;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_template_maps_onto_itself() {
        let t = solve_similarity(&ARCFACE_TEMPLATE, &ARCFACE_TEMPLATE).unwrap();
        assert!((t.a - 1.0).abs() < 1e-4 && t.b.abs() < 1e-4 && t.tx.abs() < 1e-3 && t.ty.abs() < 1e-3, "{t:?}");
    }

    #[test]
    fn a_face_twice_as_big_and_turned_is_solved_exactly() {
        // Template scaled by 2, turned 30 degrees and moved: the inverse must come back.
        let (s, angle) = (2.0f32, 30f32.to_radians());
        let src = ARCFACE_TEMPLATE.map(|[x, y]| [s * (x * angle.cos() - y * angle.sin()) + 300.0, s * (x * angle.sin() + y * angle.cos()) + 50.0]);
        let t = solve_similarity(&src, &ARCFACE_TEMPLATE).unwrap();
        assert!((t.scale() - 0.5).abs() < 1e-4, "{}", t.scale());
        assert!((t.rotation_degrees() + 30.0).abs() < 1e-2, "{}", t.rotation_degrees());
    }

    #[test]
    fn coincident_points_are_refused() {
        assert!(solve_similarity(&[[10.0, 10.0]; 5], &ARCFACE_TEMPLATE).is_none());
        assert!(align_112(&RgbImage::new(50, 50), &[[10.0, 10.0]; 5]).is_none());
    }

    #[test]
    fn the_crop_reads_the_right_pixels() {
        // Left half red, right half blue; the template itself as the face: the left eye is red.
        let image = RgbImage::from_fn(112, 112, |x, _| if x < 56 { Rgb([230, 10, 10]) } else { Rgb([10, 10, 230]) });
        let crop = align_112(&image, &ARCFACE_TEMPLATE).unwrap();
        assert_eq!(crop.dimensions(), (112, 112));
        assert_eq!(crop.get_pixel(38, 51).0, [230, 10, 10]);
        assert_eq!(crop.get_pixel(74, 51).0, [10, 10, 230]);
    }
}
