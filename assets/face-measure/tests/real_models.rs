//! Real model files on real photos. Model files are never bundled: point the variables at them.
//! Each test prints a note and returns when its inputs are not given.
//!
//! - `FACE_MEASURE_PIPNET`: `pipnet_r18_wflw_98.onnx` (MIT).
//! - `FACE_MEASURE_EMBEDDER`: an ArcFace-style 112 x 112 embedder (AuraFace `glintr100.onnx`,
//!   InsightFace `w600k_r50.onnx`, ...).
//! - `FACE_MEASURE_FACES`: JSON lines from a face detector, one per upright photo of one person:
//!   `{"file", "width", "height", "faces": [{"x", "y", "w", "h", "score", "points": [[x, y] x 5]}]}`
//!   with fractions of the picture, largest face first (Studio's `cui-faces` example `faces`
//!   writes exactly this). This crate has no detector of its own.
//! - `FACE_MEASURE_DEBUG_DIR` (optional): the 98 points drawn on each photo are saved there.

use std::path::{Path, PathBuf};

use face_measure::{align, geometry, AlignedModel, AlignedSpec, Face, LandmarkModel, Measurer, Reference, ReferenceSet};
use image::RgbImage;

fn given(name: &str) -> Option<PathBuf> {
    let found = std::env::var_os(name).map(PathBuf::from).filter(|p| p.exists());
    if found.is_none() {
        eprintln!("note: {name} not set or missing; this real-model test is skipped");
    }
    found
}

/// Each photo with its largest detected face, in pixels.
fn photos() -> Option<Vec<(String, RgbImage, Face)>> {
    let list = std::fs::read_to_string(given("FACE_MEASURE_FACES")?).ok()?;
    let mut out = Vec::new();
    for line in list.lines().filter(|l| !l.trim().is_empty()) {
        let record: serde_json::Value = serde_json::from_str(line).unwrap();
        let (Some(file), Some(face)) = (record["file"].as_str(), record["faces"].get(0)) else { continue };
        let Some(points) = face["points"].as_array() else { continue };
        let image = image::open(file).unwrap().to_rgb8();
        let (w, h) = (image.width() as f32, image.height() as f32);
        let n = |v: &serde_json::Value| v.as_f64().unwrap() as f32;
        let points: [[f32; 2]; 5] = std::array::from_fn(|k| [n(&points[k][0]) * w, n(&points[k][1]) * h]);
        let face = Face { bbox: [n(&face["x"]) * w, n(&face["y"]) * h, n(&face["w"]) * w, n(&face["h"]) * h], points, score: n(&face["score"]) };
        out.push((Path::new(file).file_name().unwrap().to_string_lossy().into_owned(), image, face));
    }
    Some(out)
}

fn draw(name: &str, image: &RgbImage, points: &[[f32; 2]]) {
    let Some(dir) = std::env::var_os("FACE_MEASURE_DEBUG_DIR") else { return };
    let mut marked = image.clone();
    let r = (image.width().max(image.height()) / 400).max(2) as i32;
    for p in points {
        for dx in -r..=r {
            for dy in -r..=r {
                let (x, y) = (p[0] as i32 + dx, p[1] as i32 + dy);
                if x >= 0 && y >= 0 && (x as u32) < marked.width() && (y as u32) < marked.height() {
                    marked.put_pixel(x as u32, y as u32, image::Rgb([0, 255, 0]));
                }
            }
        }
    }
    marked.save(Path::new(&dir).join(format!("{name}.png"))).unwrap();
}

#[test]
fn landmarks_sit_on_her_face_in_order() {
    let (Some(pipnet), Some(photos)) = (given("FACE_MEASURE_PIPNET"), photos()) else { return };
    let model = LandmarkModel::load(&std::fs::read(pipnet).unwrap()).unwrap();
    assert!(!photos.is_empty());
    let mut lines = Vec::new();
    for (name, image, face) in &photos {
        let found = model.detect(image, face.bbox).unwrap();
        draw(name, image, &found.points);
        let p = &found.points;
        let eyes = (p[96][1] + p[97][1]) / 2.0;
        let ordered = p[96][0] < p[97][0] && p[76][0] < p[82][0] && eyes < p[54][1] && p[54][1] < (p[76][1] + p[82][1]) / 2.0 && p[54][1] < p[16][1];
        let [bx, by, bw, bh] = face.bbox;
        let inside = p.iter().all(|q| q[0] > bx - bw * 0.3 && q[0] < bx + bw * 1.3 && q[1] > by - bh * 0.3 && q[1] < by + bh * 1.3);
        let pose = geometry::pose_from_98(p).unwrap();
        let shape = geometry::proportions(p).unwrap();
        // The pupils PIPNet finds agree with the detector's eyes to within a fifth of the eye distance.
        let eye_gap = ((p[96][0] - face.points[0][0]).hypot(p[96][1] - face.points[0][1])).max((p[97][0] - face.points[1][0]).hypot(p[97][1] - face.points[1][1]));
        let eye_distance = (p[97][0] - p[96][0]).hypot(p[97][1] - p[96][1]);
        lines.push(format!("{name}: face {:.0}px roll {:.1} yaw {:.2} pitch {:.2} length/width {:.2} eyes {:.2} conf {:.2} eye gap {:.2}", bh, pose.roll_degrees, pose.yaw_index, pose.pitch_index, shape.face_length_to_width, shape.eye_openness, found.confidence_min(), eye_gap / eye_distance));
        assert!(ordered && inside, "{name}: points out of order or off the face");
        assert!(eye_gap < 0.2 * eye_distance, "{name}: PIPNet eyes {:?} {:?} vs detector {:?}", p[96], p[97], &face.points[..2]);
        assert!((0.8..2.0).contains(&shape.face_length_to_width), "{name}: {shape:?}");
    }
    eprintln!("{}", lines.join("\n"));
}

#[test]
fn an_embedding_is_stable_and_her_photos_are_closer_to_each_other_than_to_noise() {
    let (Some(embedder), Some(photos)) = (given("FACE_MEASURE_EMBEDDER"), photos()) else { return };
    let measurer = Measurer { embedder: Some(AlignedModel::load(&std::fs::read(embedder).unwrap(), AlignedSpec::insightface(), "embedder").unwrap()), quality: None, landmarks: None };
    let mut references = Vec::new();
    for (name, image, face) in &photos {
        let first = measurer.measure(image, face).unwrap().embedding.unwrap();
        assert_eq!(first.len(), 512);
        // The same photo at 70 % size, its face scaled with it: the embedding barely moves.
        let small = image::imageops::resize(image, image.width() * 7 / 10, image.height() * 7 / 10, image::imageops::FilterType::Triangle);
        let scale = |v: f32| v * 0.7;
        let smaller = Face { bbox: face.bbox.map(scale), points: face.points.map(|p| p.map(scale)), score: face.score };
        let again = measurer.measure(&small, &smaller).unwrap().embedding.unwrap();
        let same = face_measure::likeness::cosine(&first, &again).unwrap();
        assert!(same > 0.9, "{name}: same photo smaller gives cosine {same}");
        references.push(Reference { id: name.clone(), embedding: first });
    }
    let set = ReferenceSet::new(references).unwrap();
    let baseline = set.baseline().unwrap().clone();
    eprintln!("baseline over {} photos: mean {:.3} min {:.3} max {:.3}", baseline.count, baseline.mean, baseline.min, baseline.max);
    for (id, value) in &baseline.per_reference {
        eprintln!("  {id}: {value:.3}");
    }
    let noise = RgbImage::from_fn(112, 112, |x, y| image::Rgb([((x * 37 + y * 11) % 255) as u8, ((x * 13 + y * 29) % 255) as u8, ((x * 7 + y * 41) % 255) as u8]));
    let stranger = measurer.measure(&noise, &Face { bbox: [0.0, 0.0, 112.0, 112.0], points: align::ARCFACE_TEMPLATE, score: 1.0 }).unwrap().embedding.unwrap();
    let read = set.compare(&stranger, None).unwrap();
    assert!(read.mean < baseline.min, "noise {read:?} vs baseline {baseline:?}");
    assert_eq!(read.reading, "below");
}
