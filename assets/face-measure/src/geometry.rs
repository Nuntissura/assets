//! Face proportions and head pose from the 98 WFLW points ([`crate::landmarks`]) or from the
//! five alignment points. Pure geometry: the same points always give the same numbers.
//!
//! Every proportion is a ratio of two distances on the same face, so it does not change with
//! picture size; distances along the face's own up/down axis are measured after levelling the
//! eye line, so it does not change with head roll. Yaw and pitch are 2D indexes, not degrees:
//! they rank "more turned" from "less turned" and should be read only on near-frontal faces.

use serde::{Deserialize, Serialize};

use crate::landmarks::POINTS;

/// How the head is held in the picture.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pose {
    /// Tilt of the eye line in degrees, clockwise on screen positive (her left eye lower).
    /// Turning the picture by `-roll_degrees` levels the eyes.
    pub roll_degrees: f32,
    /// Nose tip left or right of the eye midpoint, in eye distances: 0 frontal, about ±0.5 at
    /// three-quarter. Positive: the nose is right of centre on screen.
    pub yaw_index: f32,
    /// Where the nose tip sits between the eye line (0) and the mouth line (1), along the face.
    /// About 0.45-0.6 for a level head; lower when the chin is raised, higher when lowered.
    pub pitch_index: f32,
}

/// Face proportions. Each is a ratio; the doc says what over what.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Proportions {
    /// Brow line to chin over the face width at the cheeks (jaw points 0-32). Long faces score higher.
    pub face_length_to_width: f32,
    /// Jaw width at the mouth (points 8-24) over the face width. Rounder, fuller lower faces score higher.
    pub jaw_to_face_width: f32,
    /// Nose base to chin over brow line to chin.
    pub lower_face_share: f32,
    /// Eye line to brow line, over the eye distance. Higher brows score higher.
    pub brow_height: f32,
    /// Eye opening over eye width (mean of both eyes; WFLW simplified EAR). Rounder, more open eyes score higher.
    pub eye_openness: f32,
    /// Eye width over the eye distance (mean of both eyes).
    pub eye_width: f32,
    /// Eye distance (pupil to pupil) over the face width.
    pub eye_spacing: f32,
    /// Nose width (points 55-59) over the eye distance.
    pub nose_width: f32,
    /// Mouth width (corners 76-82) over the eye distance.
    pub mouth_width: f32,
    /// Angle at the chin between the jaw points 10 and 22, in degrees. Pointier chins score lower.
    pub chin_angle_degrees: f32,
}

type P = [f32; 2];

fn dist(a: P, b: P) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt()
}

fn mid(a: P, b: P) -> P {
    [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0]
}

fn mean(points: &[P]) -> P {
    let n = points.len().max(1) as f32;
    [points.iter().map(|p| p[0]).sum::<f32>() / n, points.iter().map(|p| p[1]).sum::<f32>() / n]
}

/// Roll from two eye points given as image left, image right.
pub fn roll_degrees(left_eye: P, right_eye: P) -> f32 {
    (right_eye[1] - left_eye[1]).atan2(right_eye[0] - left_eye[0]).to_degrees()
}

/// Pose from the five alignment points (eyes, nose, mouth corners; image left first).
pub fn pose_from_five(points: &[P; 5]) -> Option<Pose> {
    pose(points[0], points[1], points[2], mid(points[3], points[4]))
}

/// Pose from the 98 WFLW points.
pub fn pose_from_98(points: &[P]) -> Option<Pose> {
    (points.len() == POINTS).then_some(())?;
    pose(points[96], points[97], points[54], mid(points[76], points[82]))
}

fn pose(left_eye: P, right_eye: P, nose: P, mouth: P) -> Option<Pose> {
    let eye_distance = dist(left_eye, right_eye);
    if !(eye_distance > 1e-3) {
        return None;
    }
    let roll = roll_degrees(left_eye, right_eye);
    let level = Level::new(left_eye, right_eye);
    let (eyes, nose, mouth) = (level.apply(mid(left_eye, right_eye)), level.apply(nose), level.apply(mouth));
    let along = mouth[1] - eyes[1];
    if !(along.abs() > 1e-3) {
        return None;
    }
    let found = Pose { roll_degrees: roll, yaw_index: (nose[0] - eyes[0]) / eye_distance, pitch_index: (nose[1] - eyes[1]) / along };
    [found.roll_degrees, found.yaw_index, found.pitch_index].iter().all(|v| v.is_finite()).then_some(found)
}

/// Turns points about the eye midpoint so the eye line is horizontal.
struct Level {
    centre: P,
    cos: f32,
    sin: f32,
}

impl Level {
    fn new(left_eye: P, right_eye: P) -> Level {
        let angle = -roll_degrees(left_eye, right_eye).to_radians();
        Level { centre: mid(left_eye, right_eye), cos: angle.cos(), sin: angle.sin() }
    }

    fn apply(&self, p: P) -> P {
        let (x, y) = (p[0] - self.centre[0], p[1] - self.centre[1]);
        [x * self.cos - y * self.sin, x * self.sin + y * self.cos]
    }
}

/// Proportions from the 98 WFLW points. `None` when the points are degenerate.
pub fn proportions(points: &[P]) -> Option<Proportions> {
    if points.len() != POINTS || points.iter().flatten().any(|v| !v.is_finite()) {
        return None;
    }
    let p = |i: usize| points[i];
    let eye_distance = dist(p(96), p(97));
    let face_width = dist(p(0), p(32));
    if !(eye_distance > 1e-3 && face_width > 1e-3) {
        return None;
    }
    let level = Level::new(p(96), p(97));
    let up = |i: usize| level.apply(p(i))[1];
    // The brow line: the mean height of both brows' upper arcs, in the levelled frame.
    let brow_line = (33..=37).chain(42..=46).map(up).sum::<f32>() / 10.0;
    let eye_line = (up(96) + up(97)) / 2.0;
    let chin = up(16);
    let nose_base = up(57);
    let face_length = chin - brow_line;
    let openness = |corner_a: usize, corner_b: usize, lid_a: usize, lid_b: usize| dist(p(lid_a), p(lid_b)) / dist(p(corner_a), p(corner_b)).max(1e-6);
    let width = |a: usize, b: usize| dist(p(a), p(b));
    let chin_angle = {
        let (a, c, b) = (p(10), p(16), p(22));
        let (u, v) = ([a[0] - c[0], a[1] - c[1]], [b[0] - c[0], b[1] - c[1]]);
        let cos = (u[0] * v[0] + u[1] * v[1]) / (dist(a, c) * dist(b, c)).max(1e-6);
        cos.clamp(-1.0, 1.0).acos().to_degrees()
    };
    let found = Proportions {
        face_length_to_width: face_length / face_width,
        jaw_to_face_width: width(8, 24) / face_width,
        lower_face_share: (chin - nose_base) / face_length.max(1e-6),
        brow_height: (eye_line - brow_line) / eye_distance,
        eye_openness: (openness(60, 64, 62, 66) + openness(68, 72, 70, 74)) / 2.0,
        eye_width: (width(60, 64) + width(68, 72)) / 2.0 / eye_distance,
        eye_spacing: eye_distance / face_width,
        nose_width: width(55, 59) / eye_distance,
        mouth_width: width(76, 82) / eye_distance,
        chin_angle_degrees: chin_angle,
    };
    let numbers = [found.face_length_to_width, found.jaw_to_face_width, found.lower_face_share, found.brow_height, found.eye_openness, found.eye_width, found.eye_spacing, found.nose_width, found.mouth_width, found.chin_angle_degrees];
    (face_length > 0.0 && numbers.iter().all(|v| v.is_finite())).then_some(found)
}

/// The mean of a set of points; exposed for hosts that draw the brow or eye centres.
pub fn centre(points: &[P]) -> P {
    mean(points)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meanface_on(box_: [f32; 4], degrees: f32) -> Vec<P> {
        let (s, c) = degrees.to_radians().sin_cos();
        let (cx, cy) = (box_[0] + box_[2] / 2.0, box_[1] + box_[3] / 2.0);
        crate::landmarks::meanface().unwrap().into_iter().map(|[x, y]| {
            let (px, py) = (box_[0] + x * box_[2] - cx, box_[1] + y * box_[3] - cy);
            [cx + px * c - py * s, cy + px * s + py * c]
        }).collect()
    }

    #[test]
    fn the_meanface_is_frontal_and_level() {
        let pose = pose_from_98(&meanface_on([100.0, 100.0, 200.0, 240.0], 0.0)).unwrap();
        assert!(pose.roll_degrees.abs() < 2.0 && pose.yaw_index.abs() < 0.05 && (0.3..0.8).contains(&pose.pitch_index), "{pose:?}");
    }

    #[test]
    fn roll_is_read_and_proportions_do_not_change_with_roll_or_size() {
        let flat = meanface_on([100.0, 100.0, 200.0, 240.0], 0.0);
        let turned = meanface_on([50.0, 80.0, 400.0, 480.0], 20.0);
        let (a, b) = (proportions(&flat).unwrap(), proportions(&turned).unwrap());
        let roll = pose_from_98(&turned).unwrap().roll_degrees - pose_from_98(&flat).unwrap().roll_degrees;
        assert!((roll - 20.0).abs() < 0.1, "{roll}");
        let pairs = [(a.face_length_to_width, b.face_length_to_width), (a.brow_height, b.brow_height), (a.eye_openness, b.eye_openness), (a.lower_face_share, b.lower_face_share), (a.chin_angle_degrees, b.chin_angle_degrees)];
        for (x, y) in pairs {
            assert!((x - y).abs() < 1e-3 * x.abs().max(1.0), "{x} vs {y}");
        }
    }

    #[test]
    fn a_longer_face_scores_longer_and_a_moved_nose_reads_as_yaw() {
        let base = meanface_on([100.0, 100.0, 200.0, 240.0], 0.0);
        let long = meanface_on([100.0, 100.0, 200.0, 300.0], 0.0);
        assert!(proportions(&long).unwrap().face_length_to_width > proportions(&base).unwrap().face_length_to_width);
        let mut turned = base.clone();
        turned[54][0] += 20.0;
        assert!(pose_from_98(&turned).unwrap().yaw_index > 0.2);
    }

    #[test]
    fn five_points_give_the_same_roll() {
        let face = meanface_on([0.0, 0.0, 200.0, 240.0], -8.0);
        let five = [face[96], face[97], face[54], face[76], face[82]];
        assert!((pose_from_five(&five).unwrap().roll_degrees - pose_from_98(&face).unwrap().roll_degrees).abs() < 1e-4);
    }

    #[test]
    fn degenerate_points_give_nothing() {
        assert!(proportions(&vec![[5.0, 5.0]; POINTS]).is_none());
        assert!(pose_from_98(&[[0.0, 0.0]; 3]).is_none());
    }
}
