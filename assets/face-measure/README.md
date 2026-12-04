# face-measure

Deterministic face measurements on the CPU: pure Rust ONNX inference (tract 0.23.10), no GPU, no Python, no model files bundled. The same picture, face and model files always give the same numbers.

**What it is for.** Diagnostics that compare pictures of a person: is this render's face as alike to her reference photos as they are to each other, how is the head held, what are the face's proportions, is the face sharp enough to judge. Every number ranks and flags. None of them decides who someone is.

## What the host does, what the crate does

| Host | Crate |
|---|---|
| Decodes the picture upright (EXIF applied) into an `RgbImage` | |
| Finds faces with any detector that gives a box and five points (YuNet, SCRFD, RetinaFace) | |
| Chooses and loads the model files (and shows their licences) | Loads them, checks their layout on a blank input, refuses a wrong file with a reason |
| | Aligns the face to the ArcFace 112 x 112 template (`align`) |
| | Runs aligned-crop models: likeness embeddings, face quality (`aligned`) |
| | Finds PIPNet's 98 points (`landmarks`) |
| | Proportions and head pose from the points (`geometry`) |
| | Likeness to a reference set with the set's own leave-one-out baseline (`likeness`) |
| Caches results, shows them, keeps reference sets | |

## API

```rust
use face_measure::{AlignedModel, AlignedSpec, Face, LandmarkModel, Measurer, Reference, ReferenceSet};

let measurer = Measurer {
    embedder: Some(AlignedModel::load(&std::fs::read(embedder_path)?, AlignedSpec::insightface(), "likeness model")?),
    quality: Some(AlignedModel::load(&std::fs::read(quality_path)?, AlignedSpec::insightface(), "face quality model")?),
    landmarks: Some(LandmarkModel::load(&std::fs::read(pipnet_path)?)?),
};
// `face`: from the host's detector, in pixels: bbox [x, y, w, h], five points
// (left eye, right eye, nose tip, left mouth corner, right mouth corner; left = picture left).
let measured = measurer.measure(&rgb_image, &face)?;
// measured.pose, measured.proportions, measured.embedding, measured.quality, measured.landmarks

let set = ReferenceSet::new(vec![Reference { id: "photo-1".into(), embedding: e1 }, /* ... */])?;
let baseline = set.baseline();             // how alike her photos are to each other
let likeness = set.compare(&e, None)?;     // mean, best, against_baseline, reading
```

Every part is optional: a `Measurer` without an embedder measures no likeness, without landmarks it gives pose from the five detector points and no proportions.

### Numbers

- **Pose** (`Pose`): `roll_degrees` (eye-line tilt, clockwise positive; turn the picture by `-roll` to level the eyes), `yaw_index` (nose left or right of the eye midpoint in eye distances; 0 frontal, about ±0.5 at three-quarter), `pitch_index` (nose tip between eye line 0 and mouth line 1). Yaw and pitch are 2D indexes, not degrees: read them on near-frontal faces. `pose_from` says whether the 98 points or the five detector points were used.
- **Proportions** (`Proportions`), all ratios on the same face, unchanged by picture size and head roll: `face_length_to_width` (brow line to chin over cheek width), `jaw_to_face_width`, `lower_face_share` (nose base to chin over brow to chin), `brow_height` (eye line to brow over eye distance), `eye_openness` (WFLW simplified EAR, both eyes), `eye_width`, `eye_spacing`, `nose_width`, `mouth_width`, `chin_angle_degrees`.
- **Likeness** (`Likeness`): `mean` and `best` cosine to the set, `best_id`, `against_baseline` (`mean - baseline.mean`; 0 = as alike as her photos are to each other) and `reading`: `inside` (at or above the least typical reference photo), `below`, or `no-baseline` (fewer than two references). A picture that is in the set is compared only with the others (`compare(e, Some(id))`).
- **Quality**: the first number the quality model answers (eDifFIQA(T): higher is better; LFW photos mostly above 0.5).
- `alignment` names the crop (`arcface-five-point-112-v1`), so a cached number says how it was made.

### Model files (not bundled)

| Model | Use | Spec | Licence |
|---|---|---|---|
| `pipnet_r18_wflw_98.onnx` (yakhyo/pipnet-onnx, 49.3 MB, sha256 `9862838d…`) | 98 landmarks | `LandmarkModel` | MIT |
| AuraFace v1 `glintr100.onnx` (fal/AuraFace-v1, 260.7 MB) | likeness | `AlignedSpec::insightface()` | Apache-2.0 |
| eDifFIQA(T) `ediffiqa_tiny_jun2024.onnx` (opencv_zoo, 7.3 MB) | face quality | `AlignedSpec::insightface()` | CC-BY-4.0 |
| InsightFace `w600k_r50.onnx`, `glintr100.onnx` (antelopev2) | likeness | `AlignedSpec::insightface()` | non-commercial research only |

AuraFace's repository also carries `1k3d68.onnx`, byte-identical to InsightFace's (non-commercial); this crate does not use it.

## Failures

`MeasureError::Model` (a file is not the model it was named as: wrong outputs, not ONNX), `Inference` (a run failed or gave non-finite numbers), `Input` (degenerate face points, an empty picture, a face under 8 px). `ReferenceSet::new` refuses embeddings of different lengths ("made by different engines"); `compare` refuses an embedding that does not match the set.

## Proof

- `cargo test`: alignment (template onto itself, scale and turn recovered, degenerate points refused, the crop reads the right pixels), PIPNet decode and merge, proportions unchanged by size and roll, longer faces read longer, a moved nose reads as yaw, five and 98 points agree on roll, likeness leave-one-out and refusals.
- `tests/real_models.rs` with real files (skipped with a note when not given): `FACE_MEASURE_PIPNET`, `FACE_MEASURE_EMBEDDER`, `FACE_MEASURE_FACES` (detector output as JSON lines; Studio's `cui-faces` example `faces` writes it), optional `FACE_MEASURE_DEBUG_DIR` to save the points drawn on each photo. Checks: points in order and on the face, PIPNet's pupils within a fifth of the eye distance of the detector's eyes, an embedding moves less than 0.1 cosine when the photo is 70 % size, noise reads `below` the set.
- Measured 2026-12-04 on 17 photos of one woman with InsightFace `w600k_r50`: leave-one-out baseline mean 0.566 (min 0.506, max 0.607); every landmark set inspected by eye.

## Origin

Alignment and the PIPNet decode are ported from the Facial app (`product/src/identity.rs`, `product/src/landmarks.rs`); the WFLW meanface is vendored from PIPNet (MIT, `data/wflw_meanface-SOURCE.txt`). Hosts: CUI Studio (`cui-diagnostics`, WP-040). Facial keeps its own copy until it adopts this crate.
