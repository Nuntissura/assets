//! Lane SMB-LAYER-RECORD-PRUNE-2 (feature `viewer`; common lead ruling 5: a deleted object's records are removed in
//! the same step as the object). The batch (`batch JOB.json`, `Run::play_action` headless on a run opened from the
//! input's bytes) plays a recorded `layer.restructure` delete: the native output package holds no record of the deleted
//! layers in its `raster_records`, `vector` and `text` entries, and the records of the layers it kept are unchanged.
//! Oracles: the output package's layers and stored entries (raw JSON), read through a bare harness run (no viewer, so
//! no open-time drop hides an orphan). Headless (no window).
#![cfg(feature = "viewer")]

mod common;

use common::{Scratch, solid_psd};
use hsk_studio_accord::CancellationToken;
use hsk_studio_harness::view::Viewer;
use hsk_studio_harness::view::render::Prefer;
use hsk_studio_harness::view::vector::{ShapeKind, VectorTool};
use hsk_studio_harness::{Harness, Selection, asset_local_test_context, cli};
use hsk_studio_harness_core::action::{ActionStep, DialogOption};
use hsk_studio_harness_core::batch::{Automation, ErrorPolicy, OutputTarget, OverwritePolicy, SourceSet, TemplateToken};
use hsk_studio_harness_core::{BatchJob, RecordedValue};
use hsk_studio_interop_raster as raster;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;

/// The entries a structure step prunes.
const TOKENS: [&str; 3] = ["raster_records", "vector", "text"];

fn ok(v: &mut Viewer, id: &str, params: Value) -> Value {
    let Value::Object(map) = params else { panic!("parameters are an object") };
    v.run_command(id, &map).unwrap_or_else(|r| panic!("{id}: {} {}", r.code, r.detail))
}

/// A solid opaque RGB PNG.
fn png(width: u32, height: u32, rgb: [u8; 3]) -> Vec<u8> {
    let samples = raster::Samples::U8((0..width * height).flat_map(|_| rgb).collect());
    raster::encode_png(&raster::PngEncodeRequest { width, height, colour: raster::Colour::Rgb, samples: &samples, icc: None, compression: raster::PngCompression::Fast }).unwrap()
}

/// A vector layer with a live filter stack, a point text layer and a placed picture: their layer ids.
fn family(v: &mut Viewer, scratch: &Scratch, name: &str, y: f64) -> [String; 3] {
    let shape = v.draw_shape(ShapeKind::Rectangle, [10.0, y], [30.0, y + 12.0], false).unwrap();
    let params = json!([{"type": "Int", "key": "copies", "value": 1}, {"type": "Real", "key": "move_horizontal", "value": 4.0}]);
    ok(v, "vector.live_filter_apply", json!({"layer": shape, "filter_kind": "hsk.studio.vector_effect.step_repeat", "params": params}));
    v.select(None);
    let text = v.place_text(40.0, y + 10.0, name).unwrap();
    v.select(None);
    let file = scratch.0.join(format!("{name}.png"));
    std::fs::write(&file, png(8, 6, [220, 40, 40])).unwrap();
    let placed = ok(v, "asset.place", json!({"path": file.to_str().unwrap(), "placement_kind": "embedded", "x": 60, "y": y}));
    v.select(None);
    [shape, text, placed["layer_id"].as_str().unwrap_or_else(|| panic!("no layer_id in {placed}")).to_string()]
}

/// The layers (by id, as JSON) and the pruned entries (JSON; `Null` without one) of the package at `path`, through a
/// bare run.
fn package(path: &Path) -> (BTreeMap<String, Value>, BTreeMap<&'static str, Value>) {
    let h = Harness::new(Selection { providers: vec!["chronicle.patch".to_string()], ..Selection::default() }).unwrap();
    let cancel = CancellationToken::default();
    let mut run = h.run(asset_local_test_context(), &cancel);
    assert!(run.open_path(path), "open {}", path.display());
    let layers = run.snapshot().unwrap().document().layers.iter().map(|l| (l.layer_id.clone(), serde_json::to_value(l).unwrap())).collect();
    let entries = TOKENS.iter().map(|t| (*t, run.document_entry(t).map_or(Value::Null, |b| serde_json::from_slice(b).unwrap()))).collect();
    (layers, entries)
}

/// Every record object (the object directly holding the string, or keyed by it) of `entries` that names `id`, with
/// its entry token, sorted.
fn records_of(entries: &BTreeMap<&'static str, Value>, id: &str) -> Vec<String> {
    fn walk(v: &Value, token: &str, id: &str, out: &mut Vec<String>) {
        match v {
            Value::Array(a) => a.iter().for_each(|x| walk(x, token, id, out)),
            Value::Object(m) => {
                if m.iter().any(|(k, x)| k == id || x.as_str() == Some(id) || x.as_array().is_some_and(|a| a.iter().any(|s| s.as_str() == Some(id)))) {
                    out.push(format!("{token}: {v}"));
                }
                m.values().for_each(|x| walk(x, token, id, out));
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for (token, entry) in entries {
        walk(entry, token, id, &mut out);
    }
    out.sort();
    out
}

fn ids_of(v: &Value, list: &str, key: &str) -> Vec<String> {
    v.pointer(list).and_then(Value::as_array).map(|a| a.iter().filter_map(|x| x[key].as_str().map(str::to_owned)).collect()).unwrap_or_default()
}

/// The entry tokens in whose raw JSON text `id` occurs (also glued to other bytes).
fn mentioned(entries: &BTreeMap<&'static str, Value>, id: &str) -> Vec<&'static str> {
    entries.iter().filter(|(_, e)| e.to_string().contains(id)).map(|(t, _)| *t).collect()
}

/// One `layer.restructure` step deleting `layers` (the recorded form of a delete: `place.delete` writes).
fn delete_step(layers: &[String]) -> ActionStep {
    let writes = layers.iter().map(|l| RecordedValue::List(vec![RecordedValue::Reference(l.clone()), RecordedValue::Enumerated("place.delete".into())])).collect();
    let parameters: BTreeMap<String, RecordedValue> = [("op".to_string(), RecordedValue::String("delete".into())), ("writes".to_string(), RecordedValue::List(writes))].into_iter().collect();
    ActionStep {
        index: 0,
        enabled: true,
        expanded: false,
        with_dialog: false,
        dialog_options: DialogOption::Silent,
        command_id: "layer.restructure".to_string(),
        display_name: "Restructure layers".to_string(),
        has_parameters: true,
        parameter_class: None,
        parameters: Some(parameters),
    }
}

/// The batch plays a recorded delete of a vector layer (live filter stack, paths), a text layer (record, story, own
/// styles) and a placed picture (raster row, placed instance): the native output holds none of their records, and
/// every record of the three layers it kept is the input's, byte for byte.
#[test]
fn a_batch_that_plays_a_recorded_delete_writes_no_record_of_the_deleted_layers() {
    let scratch = Scratch::new("prune2-batch");
    let source = scratch.0.join("paper.psd");
    std::fs::write(&source, solid_psd(96, 64, "paper", [255, 255, 255])).unwrap();
    let mut v = Viewer::new(Prefer::Cpu);
    v.open(&source).unwrap();
    v.set_vector_tool(VectorTool { fill_on: true, fill: [200, 0, 0], stroke_on: false, ..VectorTool::default() });
    let kept = family(&mut v, &scratch, "kept", 4.0);
    let gone = family(&mut v, &scratch, "gone", 34.0);
    std::fs::create_dir_all(scratch.0.join("in")).unwrap();
    let input = scratch.0.join("in").join("doc.handshake");
    v.save(&input, false).unwrap();
    drop(v);

    let (layers_in, entries_in) = package(&input);
    for (id, token) in gone.iter().zip(["vector", "text", "raster_records"]) {
        assert!(layers_in.contains_key(id), "set-up: the input holds the layer {id}");
        assert!(records_of(&entries_in, id).iter().any(|r| r.starts_with(token)), "set-up: the input's {token} entry holds a record of {id}: {:?}", records_of(&entries_in, id));
    }
    // What only the deleted layers name: the shape's path records, the text layer's story.
    let paths: Vec<String> = layers_in[&gone[0]]["payload"]["path_ids"].as_array().expect("the shape's path ids").iter().map(|p| p.as_str().unwrap().to_string()).collect();
    let story = layers_in[&gone[1]]["payload"]["story_id"].as_str().expect("the text layer's story id").to_string();
    assert!(!paths.is_empty() && paths.iter().all(|p| ids_of(&entries_in["vector"], "/paths", "path_id").contains(p)), "set-up: the input stores the shape's paths {paths:?}");
    assert!(ids_of(&entries_in["text"], "/stories", "story_id").contains(&story), "set-up: the input stores the story {story}");
    let kept_records: Vec<Vec<String>> = kept.iter().map(|id| records_of(&entries_in, id)).collect();
    assert!(kept_records.iter().all(|r| !r.is_empty()), "set-up: the kept layers have records: {kept_records:?}");

    let out = scratch.0.join("out");
    let job = BatchJob {
        job_id: "prune-2".into(),
        source_set: SourceSet::ExplicitFileList(vec![input.to_string_lossy().into_owned()]),
        applied_automation: Automation::CommandSequence(vec![delete_step(&gone)]),
        output_targets: vec![OutputTarget { format_id: "handshake".into(), export_recipe_id: None, destination: out.to_string_lossy().into_owned(), colour_profile_policy: None, resize_policy: None, overwrite_policy: OverwritePolicy::Rename }],
        filename_template: vec![TemplateToken::OriginalFilename, TemplateToken::Custom("_out".into())],
        error_policy: ErrorPolicy::StopOnFirstError,
        concurrency: 1,
        post_processing: vec![],
    };
    let job_file = scratch.0.join("job.json");
    std::fs::write(&job_file, job.export()).unwrap();
    let args: Vec<String> = ["batch", job_file.to_str().unwrap(), "--provider", "chronicle.patch"].iter().map(|s| (*s).to_string()).collect();
    let ran = cli::run(&args);
    assert_eq!(ran.exit, 0, "the batch ran: {}", ran.stdout);
    let written = out.join("doc_out.handshake");
    assert!(written.is_file(), "the batch wrote {}: {}", written.display(), ran.stdout);

    let (layers_out, entries_out) = package(&written);
    for id in &gone {
        assert!(!layers_out.contains_key(id), "the played delete removed the layer {id}");
    }
    for id in &kept {
        assert!(layers_out.contains_key(id), "the layer {id} stays");
    }
    let orphans: Vec<(String, Vec<String>)> = gone.iter().map(|id| (id.clone(), records_of(&entries_out, id))).filter(|(_, r)| !r.is_empty()).collect();
    assert!(orphans.is_empty(), "the output holds no record of a deleted layer: {orphans:#?}");
    for id in &gone {
        assert_eq!(mentioned(&entries_out, id), Vec::<&str>::new(), "no entry of the output names the deleted layer {id}");
    }
    let stored = ids_of(&entries_out["vector"], "/paths", "path_id");
    assert!(paths.iter().all(|p| !stored.contains(p)), "the deleted shape's path records, named nowhere else, leave: {paths:?} in {stored:?}");
    assert!(!ids_of(&entries_out["text"], "/stories", "story_id").contains(&story), "the deleted text layer's story leaves");
    let kept_after: Vec<Vec<String>> = kept.iter().map(|id| records_of(&entries_out, id)).collect();
    assert_eq!(kept_after, kept_records, "the records of the layers the batch kept are the input's, byte for byte");
}

#[test]
fn batch_action_prunes_readable_entries_and_reports_an_unreadable_part_once() {
    let scratch = Scratch::new("prune2-action");
    let source = scratch.0.join("paper.psd");
    std::fs::write(&source, solid_psd(96, 64, "paper", [255, 255, 255])).unwrap();
    let mut v = Viewer::new(Prefer::Cpu);
    v.open(&source).unwrap();
    let gone = family(&mut v, &scratch, "delete", 4.0);
    let original = scratch.0.join("original.handshake");
    v.save(&original, false).unwrap();
    drop(v);
    let h = Harness::new(Selection { providers: vec!["chronicle.patch".to_string()], ..Selection::default() }).unwrap();
    let cancel = CancellationToken::default();
    let mut run = h.run(asset_local_test_context(), &cancel);
    assert!(run.open_path(&original));
    let malformed = gone.join(",").into_bytes();
    run.set_document_entry("raster_records", Some(malformed.clone())).unwrap();
    let input = scratch.0.join("input.handshake");
    assert!(run.save_new(&input));
    let out = scratch.0.join("out");
    let mut second = delete_step(&gone[1..]);
    second.index = 1;
    let action = hsk_studio_harness_core::ActionRecord {
        action_id: "SACT-019abcde-0000-7000-8000-0000000000b1".into(),
        index: 0,
        name: "delete".into(),
        function_key_index: 0,
        shift_modifier: false,
        command_modifier: false,
        color_index: 0,
        expanded: false,
        declared_step_count: 2,
        steps: vec![delete_step(&gone[..1]), second],
    };
    let job = BatchJob {
        job_id: "prune-2-action".into(),
        source_set: SourceSet::ExplicitFileList(vec![input.to_string_lossy().into_owned()]),
        applied_automation: Automation::Action(action),
        output_targets: vec![OutputTarget { format_id: "handshake".into(), export_recipe_id: None, destination: out.to_string_lossy().into_owned(), colour_profile_policy: None, resize_policy: None, overwrite_policy: OverwritePolicy::Rename }],
        filename_template: vec![TemplateToken::OriginalFilename],
        error_policy: ErrorPolicy::StopOnFirstError,
        concurrency: 1,
        post_processing: vec![],
    };
    let job_file = scratch.0.join("action.json");
    std::fs::write(&job_file, job.export()).unwrap();
    let args = ["batch", job_file.to_str().unwrap(), "--provider", "chronicle.patch"].map(str::to_string);
    let ran = cli::run(&args);
    assert_eq!(ran.exit, 0, "{}", ran.stdout);
    let result: Value = serde_json::from_str(&ran.stdout).unwrap();
    let report = &result["report"];
    assert_eq!(report["receipts"][0]["automation"]["warnings"], json!(["prune_skipped:raster_records"]));
    assert_eq!(report["warnings"], json!([{"code": "prune_skipped:raster_records", "input_path": input}]));
    assert!(run.open_path(&out.join("input.handshake")));
    assert_eq!(run.document_entry("raster_records"), Some(malformed.as_slice()));
    assert!(!run.snapshot().unwrap().document().layers.iter().any(|l| gone.contains(&l.layer_id)));
    for (token, id) in ["vector", "text"].iter().zip(&gone) {
        let bytes = run.document_entry(token).unwrap();
        assert!(!bytes.windows(id.len()).any(|w| w == id.as_bytes()), "{token} still mentions {id}");
    }
}
