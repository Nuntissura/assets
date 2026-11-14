//! Lane SMB-MOTION-IMPLIED-VALUES-1 ([STU-MOT-038], [STU-MOT-020b]): an absent motion stream takes its implied
//! value, never the caller's key. Enabling animation, adding a key at the current time and toggling one on for
//! an absent anchor or position key the value the host's composite evaluator gives
//! (`Run::motion_command_with`); keys never create a camera or light point of interest; an absent text animator
//! parameter starts at the value that leaves the character unchanged. The top-level tests run at default
//! features with a test port; the module `renderer` (feature `media`) drives `Viewer::motion_command` and checks
//! the keyed values against the composite evaluator's scene.
use hsk_studio_accord::CancellationToken;
use hsk_studio_folio::{Snapshot, StudioCompositionRecords};
use hsk_studio_harness::{Harness, Run, Selection, asset_local_test_context};
use hsk_studio_harness_core::harness::motion_commands::ImpliedValues;
use serde_json::{Value, json};
use std::cell::RefCell;

const FIXTURE: &[u8] = include_bytes!("fixtures/demo.handshake");
const L2: &str = "SLYR-019abcde-0000-7000-8000-000000000002";
const S: u64 = 254_016_000_000;

type Evaluated = Result<([f64; 2], [f64; 2]), &'static str>;
/// One port call: composition, layer, tick, snapshot revision, whether the records hold the composition.
type Call = (String, String, i64, u64, bool);

/// A test port: answers `value` and records every call (composition, layer, tick, snapshot revision, whether the
/// records hold the composition); `cancel` fires the run's token inside the call.
struct Port {
    value: Evaluated,
    cancel: bool,
    calls: RefCell<Vec<Call>>,
}

impl Port {
    fn new(value: Evaluated) -> Self {
        Self { value, cancel: false, calls: RefCell::new(Vec::new()) }
    }
    fn calls(&self) -> usize {
        self.calls.borrow().len()
    }
}

impl ImpliedValues for Port {
    fn evaluate(&self, snapshot: &Snapshot, records: &StudioCompositionRecords, composition_id: &str, layer_id: &str, tick: i64, cancel: &CancellationToken) -> Evaluated {
        self.calls.borrow_mut().push((composition_id.to_string(), layer_id.to_string(), tick, snapshot.document().revision, records.composition(composition_id).is_some()));
        if self.cancel {
            cancel.cancel();
            return Err("canceled");
        }
        self.value
    }
}

fn cmd(run: &mut Run<'_>, id: &str, params: Value) -> Value {
    assert!(run.motion_command(id, &params), "{id} {params}: {}", run.ops().last().unwrap());
    run.ops().last().unwrap()["detail"].clone()
}

fn with(run: &mut Run<'_>, port: &Port, id: &str, params: Value) -> Value {
    assert!(run.motion_command_with(id, &params, port), "{id} {params}: {}", run.ops().last().unwrap());
    run.ops().last().unwrap()["detail"].clone()
}

fn entries(run: &Run<'_>) -> (Option<Vec<u8>>, Option<Vec<u8>>) {
    (run.document_entry("composition").map(<[u8]>::to_vec), run.document_entry("motion").map(<[u8]>::to_vec))
}

fn undo_len(run: &Run<'_>) -> usize {
    run.history()["undo"].as_array().unwrap().len()
}

fn last_label(run: &Run<'_>) -> String {
    run.history()["undo"].as_array().unwrap().last().unwrap().as_str().unwrap().to_string()
}

/// A refused command (with the port when given): its typed code and target; the entries and the history did not
/// change.
fn refused_by(run: &mut Run<'_>, port: Option<&Port>, id: &str, params: Value) -> (String, Value) {
    let before = entries(run);
    let depth = undo_len(run);
    let ok = match port {
        Some(p) => run.motion_command_with(id, &params, p),
        None => run.motion_command(id, &params),
    };
    assert!(!ok, "{id} {params} was accepted");
    assert_eq!(entries(run), before, "{id}: a refusal changes nothing");
    assert_eq!(undo_len(run), depth, "{id}: a refusal adds no history step");
    let op = run.ops().last().unwrap().clone();
    (op["error"].as_str().unwrap().to_string(), op["target"].clone())
}

fn comps(run: &Run<'_>) -> Value {
    serde_json::from_slice(run.document_entry("composition").unwrap()).unwrap()
}

fn motion(run: &Run<'_>) -> Value {
    serde_json::from_slice(run.document_entry("motion").unwrap()).unwrap()
}

fn layer(run: &Run<'_>, id: &str) -> Value {
    let c = comps(run);
    c["compositions"].as_array().unwrap().iter().flat_map(|c| c["layers"].as_array().cloned().unwrap_or_default()).find(|l| l["layer_id"] == id).unwrap_or_else(|| panic!("layer {id}: {c}"))
}

fn stream(run: &Run<'_>, id: &str, property: &str) -> Option<Value> {
    layer(run, id)["streams"].as_array().into_iter().flatten().find(|s| s["property"] == property).cloned()
}

/// The stream of `param` of the layer's first text animator.
fn text_stream(run: &Run<'_>, param: &str) -> Option<Value> {
    motion(run)["text_animators"][0]["streams"].as_array().into_iter().flatten().find(|s| s["param"] == param).cloned()
}

fn with_layer(f: impl FnOnce(&mut Run<'_>)) {
    let h = Harness::new(Selection { providers: vec!["chronicle.patch".to_string()], ..Selection::default() }).unwrap();
    let cancel = CancellationToken::default();
    let mut run = h.run(asset_local_test_context(), &cancel);
    assert!(run.open_bytes(FIXTURE));
    cmd(&mut run, "composition.new", json!({"composition_id": "main", "name": "main", "width": 64, "height": 32, "frame_rate": {"numerator": 25, "denominator": 1}, "duration": 12 * S}));
    cmd(&mut run, "composition.add_layer", json!({"composition_id": "main", "kind": "existing", "layer_id": L2}));
    f(&mut run);
}

#[test]
fn a_host_port_keys_an_absent_anchor_and_position_once_as_one_implied_step() {
    with_layer(|run| {
        let port = Port::new(Ok(([7.0, 3.0], [40.0, 20.0])));
        // Without a port the command still refuses (the pins of lane SMB-FIX-ANIMATION-VALUES-1 stay).
        assert_eq!(refused_by(run, None, "property.enable_animation", json!({"layer_id": L2, "property": "anchor", "time": S})).0, "property_default_unknown");
        let depth = undo_len(run);
        with(run, &port, "property.enable_animation", json!({"layer_id": L2, "property": "anchor", "time": S}));
        let revision = run.snapshot().unwrap().document().revision;
        assert_eq!(port.calls.borrow().clone(), vec![("main".to_string(), L2.to_string(), S as i64, revision, true)], "one call, the layer's own composition");
        assert_eq!(undo_len(run), depth + 1);
        assert_eq!(last_label(run), "Enable Animation");
        let s = stream(run, L2, "anchor").unwrap();
        assert_eq!((s["static_implied"].clone(), s["static_value"].clone()), (json!(true), json!([7.0, 3.0])), "{s}");
        assert_eq!(s["keyframes"].as_array().unwrap().len(), 1);
        assert_eq!((s["keyframes"][0]["time"].clone(), s["keyframes"][0]["value"].clone()), (json!(S), json!([7.0, 3.0])));
        let read = cmd(run, "property.read", json!({"layer_id": L2, "property": "anchor", "time": 3 * S}));
        assert_eq!((read["static_implied"].clone(), read["static_value"].clone(), read["value_at"].clone()), (json!(true), Value::Null, json!([7.0, 3.0])));
        // A present stream never asks the port.
        with(run, &port, "keyframe.add_at_current", json!({"layer_id": L2, "property": "anchor", "time": 2 * S}));
        with(run, &port, "property.enable_animation", json!({"layer_id": L2, "property": "opacity", "time": S}));
        assert_eq!(port.calls(), 1);
        // Disabling returns the implied value: the stream goes ([STU-MOT-020b]).
        cmd(run, "property.disable_animation", json!({"layer_id": L2, "property": "anchor"}));
        assert_eq!(stream(run, L2, "anchor"), None);
        // keyframe.set never asks the port.
        with(run, &port, "keyframe.set", json!({"layer_id": L2, "property": "position", "time": 0, "value": [1.0, 2.0]}));
        cmd(run, "property.disable_animation", json!({"layer_id": L2, "property": "position"}));
        assert_eq!(port.calls(), 1);
        // Toggle on, off, on at one time: one key each, one step each, undo and redo restore the entries.
        let before = entries(run);
        let toggle = json!({"layer_id": L2, "property": "position", "time": S});
        assert_eq!(with(run, &port, "keyframe.toggle_at_current", toggle.clone())["toggled"], "added");
        assert_eq!(port.calls(), 2);
        let on = entries(run);
        let s = stream(run, L2, "position").unwrap();
        assert_eq!((s["static_implied"].clone(), s["keyframes"][0]["value"].clone()), (json!(true), json!([40.0, 20.0])));
        assert_eq!(with(run, &port, "keyframe.toggle_at_current", toggle.clone())["toggled"], "deleted");
        assert_eq!(stream(run, L2, "position"), None, "the last key off returns the implied position");
        let off = entries(run);
        assert_eq!(with(run, &port, "keyframe.toggle_at_current", toggle.clone())["toggled"], "added");
        assert_eq!(port.calls(), 3);
        assert_eq!(entries(run), on);
        assert_eq!(last_label(run), "Add/Delete Keyframe at Current Time");
        assert!(run.undo());
        assert_eq!(entries(run), off);
        assert!(run.undo());
        assert_eq!(entries(run), on);
        assert!(run.undo());
        assert_eq!(entries(run), before);
        assert!(run.redo());
        assert_eq!(entries(run), on);
        // keyframe.add_at_current on an absent anchor asks the port too.
        with(run, &port, "keyframe.add_at_current", json!({"layer_id": L2, "property": "anchor", "time": 0}));
        assert_eq!(port.calls(), 4);
        assert_eq!(stream(run, L2, "anchor").unwrap()["static_implied"], true);
    });
}

#[test]
fn an_absent_position_under_a_keyed_anchor_is_refused_before_the_port() {
    with_layer(|run| {
        let port = Port::new(Ok(([7.0, 3.0], [40.0, 20.0])));
        cmd(run, "keyframe.set", json!({"layer_id": L2, "property": "anchor", "time": 0, "value": [1.0, 1.0]}));
        cmd(run, "keyframe.set", json!({"layer_id": L2, "property": "anchor", "time": 2 * S, "value": [5.0, 5.0]}));
        // The absent position follows the keyed anchor (origin + anchor(t)): one key would freeze it.
        for id in ["property.enable_animation", "keyframe.add_at_current", "keyframe.toggle_at_current"] {
            let (code, target) = refused_by(run, Some(&port), id, json!({"layer_id": L2, "property": "position", "time": S}));
            assert_eq!((code.as_str(), target), ("property_default_unknown", json!("position")), "{id}");
        }
        assert_eq!(port.calls(), 0);
    });
}

/// Review f6b041c2 F1: the renderer draws a camera or light without a position stream at the composition centre
/// (composite `camera_at`, `lights_at`), not at the transform group's value, and never reads its anchor when it
/// draws it, so the port has no value to key: refused before the port, nothing changes.
#[test]
fn a_camera_or_light_anchor_or_position_is_refused_before_the_port() {
    with_layer(|run| {
        let port = Port::new(Ok(([0.0, 0.0], [0.0, 0.0])));
        let camera = cmd(run, "composition.add_layer", json!({"composition_id": "main", "kind": "camera"}))["layer_id"].as_str().unwrap().to_string();
        let light = cmd(run, "composition.add_layer", json!({"composition_id": "main", "kind": "light"}))["layer_id"].as_str().unwrap().to_string();
        for id in [&camera, &light] {
            for property in ["position", "anchor"] {
                for row in ["property.enable_animation", "keyframe.add_at_current", "keyframe.toggle_at_current"] {
                    let (code, target) = refused_by(run, Some(&port), row, json!({"layer_id": id, "property": property, "time": S}));
                    assert_eq!((code.as_str(), target), ("property_default_unknown", json!(property)), "{row} {id}");
                }
            }
        }
        assert_eq!(port.calls(), 0);
    });
}

#[test]
fn port_failures_refuse_typed_and_change_nothing() {
    with_layer(|run| {
        let failing = Port::new(Err("composition_layer_content"));
        let (code, target) = refused_by(run, Some(&failing), "property.enable_animation", json!({"layer_id": L2, "property": "anchor", "time": S}));
        assert_eq!((code.as_str(), target), ("property_default_unknown", json!("anchor")));
        assert_eq!(failing.calls(), 1);
        let nan = Port::new(Ok(([f64::NAN, 0.0], [0.0, f64::INFINITY])));
        for property in ["anchor", "position"] {
            assert_eq!(refused_by(run, Some(&nan), "keyframe.toggle_at_current", json!({"layer_id": L2, "property": property, "time": S})).0, "property_default_unknown", "{property}");
        }
        assert_eq!(nan.calls(), 2);
        // A tick the evaluator cannot take is refused before the port.
        let fine = Port::new(Ok(([0.0, 0.0], [0.0, 0.0])));
        assert_eq!(refused_by(run, Some(&fine), "property.enable_animation", json!({"layer_id": L2, "property": "anchor", "time": u64::MAX})), ("parameter_invalid".to_string(), json!("time")));
        assert_eq!(fine.calls(), 0);
        // Cancel inside the port: canceled, nothing commits (last: the run's token stays canceled).
        let mut canceling = Port::new(Ok(([0.0, 0.0], [0.0, 0.0])));
        canceling.cancel = true;
        assert_eq!(refused_by(run, Some(&canceling), "property.enable_animation", json!({"layer_id": L2, "property": "position", "time": S})).0, "canceled");
        assert_eq!(canceling.calls(), 1);
    });
}

#[test]
fn keys_never_create_a_camera_or_light_point_of_interest() {
    with_layer(|run| {
        let camera = cmd(run, "composition.add_layer", json!({"composition_id": "main", "kind": "camera"}))["layer_id"].as_str().unwrap().to_string();
        let light = cmd(run, "composition.add_layer", json!({"composition_id": "main", "kind": "light"}))["layer_id"].as_str().unwrap().to_string();
        // A three-component clipboard to paste.
        cmd(run, "keyframe.set", json!({"layer_id": camera, "property": "three_d.orientation", "time": 0, "value": [1.0, 2.0, 3.0]}));
        cmd(run, "keyframe.copy", json!({"layer_id": camera, "property": "three_d.orientation"}));
        for (id, node) in [(&camera, "camera"), (&light, "light")] {
            let property = format!("{node}.point_of_interest");
            // A one-node camera or light has no point of interest: keys never make it two-node.
            let (code, target) = refused_by(run, None, "keyframe.set", json!({"layer_id": id, "property": property, "time": S, "value": [10.0, 20.0, 30.0]}));
            assert_eq!((code.as_str(), target), ("property_default_unknown", json!(property)));
            assert_eq!(refused_by(run, None, "keyframe.paste", json!({"layer_id": id, "property": property, "time": S})).0, "property_default_unknown");
            assert!(layer(run, id)[node].get("point_of_interest").is_none(), "{}", layer(run, id));
            // property.set_value is the explicit one-node to two-node switch; disabling keys returns to it.
            cmd(run, "property.set_value", json!({"layer_id": id, "property": property, "value": [5.0, 6.0, 7.0]}));
            cmd(run, "keyframe.set", json!({"layer_id": id, "property": property, "time": S, "value": [10.0, 20.0, 30.0]}));
            cmd(run, "keyframe.paste", json!({"layer_id": id, "property": property, "time": 2 * S}));
            cmd(run, "property.disable_animation", json!({"layer_id": id, "property": property}));
            let poi = layer(run, id)[node]["point_of_interest"].clone();
            assert_eq!(poi, json!({"static_value": [5.0, 6.0, 7.0]}), "STU-MOT-020b: the prior static value");
        }
    });
}

#[test]
fn absent_text_animator_params_start_at_the_value_that_leaves_the_character_unchanged() {
    with_layer(|run| {
        let range = json!({"kind": "range", "start": 0.0, "end": 100.0, "index_units": false, "based_on": "characters", "shape": "square", "smoothness": 100.0, "amount": 100.0});
        cmd(run, "composition.add_text_animator", json!({"layer_id": L2, "name": "A", "properties": {"tracking": 5.0}, "selectors": [range]}));
        // keyframe.set: the stream starts at the neutral value, never at the key; disable returns it.
        for (param, neutral, key) in [("position", json!([0.0, 0.0]), json!([9.0, 9.0])), ("rotation", json!([0.0]), json!([45.0])), ("opacity", json!([100.0]), json!([20.0]))] {
            let property = format!("text.0.{param}");
            cmd(run, "keyframe.set", json!({"layer_id": L2, "property": property, "time": S, "value": key}));
            assert_eq!(text_stream(run, param).unwrap()["value"]["static_value"], neutral, "{param}");
            cmd(run, "property.disable_animation", json!({"layer_id": L2, "property": property}));
            assert_eq!(text_stream(run, param).unwrap()["value"], json!({"static_value": neutral}), "{param}: STU-MOT-020b");
        }
        // keyframe.paste onto an absent scale.
        cmd(run, "keyframe.set", json!({"layer_id": L2, "property": "scale", "time": 0, "value": [50.0, 70.0]}));
        cmd(run, "keyframe.copy", json!({"layer_id": L2, "property": "scale"}));
        cmd(run, "keyframe.paste", json!({"layer_id": L2, "property": "text.0.scale", "time": S}));
        assert_eq!(text_stream(run, "scale").unwrap()["value"]["static_value"], json!([100.0, 100.0]));
        assert_eq!(text_stream(run, "scale").unwrap()["value"]["keyframes"][0]["value"], json!([50.0, 70.0]));
        // A present param keeps its authored value.
        cmd(run, "keyframe.set", json!({"layer_id": L2, "property": "text.0.tracking", "time": S, "value": [40.0]}));
        assert_eq!(text_stream(run, "tracking").unwrap()["value"]["static_value"], json!([5.0]));
    });
}

#[test]
fn an_absent_fill_has_no_neutral_value_and_keys_never_create_it() {
    with_layer(|run| {
        let range = json!({"kind": "range", "start": 0.0, "end": 100.0, "index_units": false, "based_on": "characters", "shape": "square", "smoothness": 100.0, "amount": 100.0});
        cmd(run, "composition.add_text_animator", json!({"layer_id": L2, "name": "A", "properties": {"tracking": 5.0}, "selectors": [range]}));
        // Enable on an absent neutral param keys the neutral value.
        cmd(run, "property.enable_animation", json!({"layer_id": L2, "property": "text.0.rotation", "time": S}));
        let stream = motion(run)["text_animators"][0]["streams"][0].clone();
        assert_eq!((stream["param"].clone(), stream["value"]["static_value"].clone(), stream["value"]["keyframes"][0]["value"].clone()), (json!("rotation"), json!([0.0]), json!([0.0])));
        // Fill mixes toward its colour: no value is neutral, so keys refuse and set_value creates it.
        let (code, target) = refused_by(run, None, "keyframe.set", json!({"layer_id": L2, "property": "text.0.fill", "time": S, "value": [1.0, 0.0, 0.0, 1.0]}));
        assert_eq!((code.as_str(), target), ("property_default_unknown", json!("text.0.fill")));
        assert_eq!(refused_by(run, None, "property.enable_animation", json!({"layer_id": L2, "property": "text.0.fill", "time": S})).0, "property_default_unknown");
        cmd(run, "property.set_value", json!({"layer_id": L2, "property": "text.0.fill", "value": [0.0, 1.0, 0.0, 1.0]}));
        cmd(run, "keyframe.set", json!({"layer_id": L2, "property": "text.0.fill", "time": S, "value": [1.0, 0.0, 0.0, 1.0]}));
        cmd(run, "property.disable_animation", json!({"layer_id": L2, "property": "text.0.fill"}));
        let fill = motion(run)["text_animators"][0]["streams"].as_array().unwrap().iter().find(|s| s["param"] == "fill").unwrap().clone();
        assert_eq!(fill["value"], json!({"static_value": [0.0, 1.0, 0.0, 1.0]}));
    });
}

#[cfg(feature = "media")]
mod common;

#[cfg(feature = "media")]
mod renderer {
    //! `Viewer::motion_command` fills the port from the composite evaluator: the keyed value is the one the
    //! renderer draws with, so enabling animation changes no frame.
    use super::common::{L, Scratch, layered_psd, solid_psd};
    use super::*;
    use hsk_studio_composite::temporal::composition::{CompositionInput, CompositionTemporalSource};
    use hsk_studio_composite::{BlendSpace, RenderInputs, TileInfo};
    use hsk_studio_folio::{Budget, Payload, Resolution, Resolver, TileRef};
    use hsk_studio_harness::view::Viewer;
    use hsk_studio_harness::view::render::Prefer;
    use hsk_studio_pigment::render_plan::{AlphaConvention, ColourTag, SampleFormat};

    const SPACE: ColourTag = ColourTag { profile_sha256: [0; 32], blend_space: BlendSpace::Encoded };

    struct Available;
    impl Resolver for Available {
        fn primitive(&self, _: &str, _: &str) -> Resolution {
            Resolution::Available
        }
        fn profile(&self, _: &str) -> Resolution {
            Resolution::Available
        }
        fn tile(&self, _: &TileRef) -> Resolution {
            Resolution::Available
        }
        fn format_supported(&self, _: &str) -> bool {
            true
        }
        fn primitive_layer_binding(&self, _: &str, _: &str) -> bool {
            false
        }
    }

    /// Placement only: the scene matrices need no pixels.
    fn info(_: &TileRef) -> Option<TileInfo> {
        Some(TileInfo { format: SampleFormat::RgbF32Le, alpha: AlphaConvention::Straight, colour_sha256: [0; 32], alpha_sha256: [0; 32] })
    }

    fn viewer(s: &Scratch) -> (Viewer, String) {
        let path = s.0.join("paper.psd");
        std::fs::write(&path, solid_psd(32, 32, "paper", [200, 40, 40])).unwrap();
        let mut v = Viewer::new(Prefer::Cpu);
        v.open(&path).unwrap_or_else(|e| panic!("{e}"));
        let paper = v.layers().into_iter().find(|r| r.name == "paper").unwrap().layer_id;
        (v, paper)
    }

    fn vcmd(v: &mut Viewer, id: &str, params: Value) -> Value {
        v.motion_command(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"));
        v.run().ops().last().unwrap()["detail"].clone()
    }

    fn new_comp(v: &mut Viewer, id: &str, width: u32, height: u32) {
        vcmd(v, "composition.new", json!({"composition_id": id, "name": id, "width": width, "height": height, "frame_rate": {"numerator": 25, "denominator": 1}, "duration": 12 * S}));
    }

    fn add(v: &mut Viewer, params: Value) -> String {
        vcmd(v, "composition.add_layer", params)["layer_id"].as_str().unwrap().to_string()
    }

    /// The renderer's implied anchor of a one-tile raster layer: the centre of its tile rect (composite
    /// `tile_rects`: one tile at column 0, row 0 spans `(0, 0, width, height)`).
    fn raster_centre(v: &Viewer, id: &str) -> [f64; 2] {
        let doc = v.run().snapshot().unwrap().document();
        let l = doc.layers.iter().find(|l| l.layer_id == id).unwrap();
        let Payload::Raster { tiles } = &l.payload else { panic!("{id} is not raster") };
        assert_eq!(tiles.len(), 1, "one tile");
        assert_eq!((tiles[0].column, tiles[0].row), (0, 0));
        assert_eq!((serde_json::to_value(tiles[0].width.unit).unwrap(), serde_json::to_value(tiles[0].height.unit).unwrap()), (json!("px"), json!("px")));
        [tiles[0].width.value / 2.0, tiles[0].height.value / 2.0]
    }

    /// Every scene layer's matrix at ticks 0, S and 3 S, from the open document's records.
    fn matrices(v: &Viewer, comp: &str) -> Vec<Vec<(String, [f64; 6])>> {
        let cancel = CancellationToken::default();
        let records: StudioCompositionRecords = serde_json::from_slice(v.run().document_entry("composition").unwrap()).unwrap();
        let snapshot = v.run().snapshot().unwrap();
        let input = CompositionInput { snapshot, expected_revision: snapshot.document().revision, records: &records, composition_id: comp, budget: Budget::default(), resolver: &Available, blend_space: SPACE.blend_space, info: &info, space: SPACE, inputs: RenderInputs::default() };
        let source = CompositionTemporalSource::new(&input, &cancel).unwrap_or_else(|e| panic!("{e:?}"));
        [0, S, 3 * S].iter().map(|t| source.scene_at(*t as i64, &cancel).unwrap().layers.iter().map(|l| (l.layer_id.clone(), l.matrix.m)).collect()).collect()
    }

    fn keyed(v: &Viewer, id: &str, property: &str) -> Value {
        let c: Value = serde_json::from_slice(v.run().document_entry("composition").unwrap()).unwrap();
        let l = c["compositions"].as_array().unwrap().iter().flat_map(|c| c["layers"].as_array().cloned().unwrap_or_default()).find(|l| l["layer_id"] == id).unwrap();
        l["streams"].as_array().into_iter().flatten().find(|s| s["property"] == property).cloned().unwrap_or(Value::Null)
    }

    #[test]
    fn enable_keys_the_renderers_implied_value_and_never_changes_the_render() {
        let s = Scratch::new("motion-implied-render");
        let (mut v, paper) = viewer(&s);
        new_comp(&mut v, "main", 64, 32);
        new_comp(&mut v, "inner", 40, 20);
        add(&mut v, json!({"composition_id": "main", "kind": "existing", "layer_id": paper}));
        let null = add(&mut v, json!({"composition_id": "main", "kind": "null"}));
        let pre = add(&mut v, json!({"composition_id": "main", "kind": "precomp", "source_composition_id": "inner"}));
        // Scale and rotation pivot on the anchor, so a wrong anchor would move the layer.
        for id in [&paper, &null, &pre] {
            vcmd(&mut v, "property.set_value", json!({"layer_id": id, "property": "scale", "value": [50.0, 75.0]}));
            vcmd(&mut v, "property.set_value", json!({"layer_id": id, "property": "rotation", "value": [30.0]}));
        }
        let want = matrices(&v, "main");
        assert!(want.iter().all(|f| f.iter().any(|(id, _)| id == &paper)), "the raster draws: {want:?}");
        let centre = raster_centre(&v, &paper);
        for (id, implied) in [(&paper, centre), (&null, [0.0, 0.0]), (&pre, [20.0, 10.0])] {
            // Position first: an absent position under a keyed anchor is refused.
            vcmd(&mut v, "property.enable_animation", json!({"layer_id": id, "property": "position", "time": S}));
            vcmd(&mut v, "property.enable_animation", json!({"layer_id": id, "property": "anchor", "time": S}));
            for property in ["anchor", "position"] {
                let st = keyed(&v, id, property);
                assert_eq!((st["static_implied"].clone(), st["keyframes"][0]["value"].clone()), (json!(true), json!(implied)), "{id} {property}: {st}");
            }
        }
        let got = matrices(&v, "main");
        for (a, b) in want.iter().zip(&got) {
            assert_eq!(a.len(), b.len());
            for ((ia, ma), (ib, mb)) in a.iter().zip(b) {
                assert_eq!(ia, ib);
                for (x, y) in ma.iter().zip(mb) {
                    assert!((x - y).abs() < 1e-9, "{ia}: enabling animation moved the layer: {ma:?} vs {mb:?}");
                }
            }
        }
        // Disabling returns the implied values: the streams go and the render is the same.
        for id in [&paper, &null, &pre] {
            for property in ["anchor", "position"] {
                vcmd(&mut v, "property.disable_animation", json!({"layer_id": id, "property": property}));
                assert_eq!(keyed(&v, id, property), Value::Null);
            }
        }
        assert_eq!(matrices(&v, "main"), want);
        // Toggle on, off, on at one time, then undo: one key each and the entries come back.
        let toggle = json!({"layer_id": paper, "property": "position", "time": S});
        assert_eq!(vcmd(&mut v, "keyframe.toggle_at_current", toggle.clone())["toggled"], "added");
        assert_eq!(vcmd(&mut v, "keyframe.toggle_at_current", toggle.clone())["toggled"], "deleted");
        assert_eq!(vcmd(&mut v, "keyframe.toggle_at_current", toggle.clone())["toggled"], "added");
        assert_eq!(keyed(&v, &paper, "position")["keyframes"].as_array().unwrap().len(), 1);
        v.undo().unwrap();
        assert_eq!(keyed(&v, &paper, "position"), Value::Null);
    }

    #[test]
    fn a_text_and_an_adjustment_layer_never_refuse_a_raster_or_null_layers_implied_value() {
        let s = Scratch::new("motion-implied-mixed");
        let (mut v, paper) = viewer(&s);
        let text = v.place_text(4.0, 20.0, "Hi").unwrap_or_else(|e| panic!("{e}"));
        new_comp(&mut v, "main", 64, 32);
        add(&mut v, json!({"composition_id": "main", "kind": "existing", "layer_id": paper}));
        let null = add(&mut v, json!({"composition_id": "main", "kind": "null"}));
        add(&mut v, json!({"composition_id": "main", "kind": "existing", "layer_id": text}));
        add(&mut v, json!({"composition_id": "main", "kind": "adjustment"}));
        let centre = raster_centre(&v, &paper);
        for (id, implied) in [(&paper, centre), (&null, [0.0, 0.0])] {
            vcmd(&mut v, "property.enable_animation", json!({"layer_id": id, "property": "position", "time": S}));
            vcmd(&mut v, "keyframe.add_at_current", json!({"layer_id": id, "property": "anchor", "time": S}));
            for property in ["anchor", "position"] {
                let st = keyed(&v, id, property);
                assert_eq!((st["static_implied"].clone(), st["keyframes"][0]["value"].clone()), (json!(true), json!(implied)), "{id} {property}: {st}");
            }
        }
        // The text layer's own content needs prepared text, which the port does not build (a named limit):
        // refused typed, nothing changes.
        let before = (v.run().document_entry("composition").map(<[u8]>::to_vec), v.run().history());
        assert!(v.motion_command("property.enable_animation", &json!({"layer_id": text, "property": "anchor", "time": S})).is_err());
        assert_eq!(v.run().ops().last().unwrap()["error"], "property_default_unknown");
        assert_eq!((v.run().document_entry("composition").map(<[u8]>::to_vec), v.run().history()), before);
    }

    /// The evaluator's source over the open document's FULL records, rooted at `comp` (as [`matrices`] builds it).
    fn full_source(v: &Viewer, comp: &str) -> CompositionTemporalSource {
        let cancel = CancellationToken::default();
        let records: StudioCompositionRecords = serde_json::from_slice(v.run().document_entry("composition").unwrap()).unwrap();
        let snapshot = v.run().snapshot().unwrap();
        let input = CompositionInput { snapshot, expected_revision: snapshot.document().revision, records: &records, composition_id: comp, budget: Budget::default(), resolver: &Available, blend_space: SPACE.blend_space, info: &info, space: SPACE, inputs: RenderInputs::default() };
        CompositionTemporalSource::new(&input, &cancel).unwrap_or_else(|e| panic!("{e:?}"))
    }

    /// Review f6b041c2 F1, F3, F4: a layer with a parent and a track matte, the null it is parented to and a
    /// precomposition of a non-empty composition key the value the evaluator gives over the full records (the
    /// port evaluates the layer alone), and no scene matrix moves; a camera's position and anchor are refused.
    #[test]
    fn a_parent_a_matte_and_nested_layers_change_no_implied_value_and_a_camera_is_refused() {
        let s = Scratch::new("motion-implied-parented");
        let path = s.0.join("three.psd");
        let plane = |name: &'static str, v: u8| L { name, rect: [0, 0, 32, 32], channels: vec![(0, vec![v; 1024]), (1, vec![v; 1024]), (2, vec![v; 1024])] };
        std::fs::write(&path, layered_psd(32, 32, &[plane("paper", 200), plane("mask", 120), plane("nested", 40)])).unwrap();
        let mut v = Viewer::new(Prefer::Cpu);
        v.open(&path).unwrap_or_else(|e| panic!("{e}"));
        let named = |v: &Viewer, name: &str| v.layers().into_iter().find(|r| r.name == name).unwrap().layer_id;
        let (paper, mask, nested) = (named(&v, "paper"), named(&v, "mask"), named(&v, "nested"));
        new_comp(&mut v, "main", 64, 32);
        new_comp(&mut v, "inner", 40, 20);
        add(&mut v, json!({"composition_id": "main", "kind": "existing", "layer_id": paper}));
        add(&mut v, json!({"composition_id": "main", "kind": "existing", "layer_id": mask}));
        let null = add(&mut v, json!({"composition_id": "main", "kind": "null"}));
        add(&mut v, json!({"composition_id": "inner", "kind": "existing", "layer_id": nested}));
        let pre = add(&mut v, json!({"composition_id": "main", "kind": "precomp", "source_composition_id": "inner"}));
        let camera = add(&mut v, json!({"composition_id": "main", "kind": "camera"}));
        vcmd(&mut v, "composition.set_parent", json!({"layer_id": paper, "parent": null}));
        vcmd(&mut v, "composition.set_track_matte", json!({"layer_id": paper, "source_layer_id": mask, "mode": "alpha"}));
        // Scale and rotation pivot on the anchor; the null's move the parented raster.
        for id in [&paper, &null, &pre] {
            vcmd(&mut v, "property.set_value", json!({"layer_id": id, "property": "scale", "value": [50.0, 75.0]}));
            vcmd(&mut v, "property.set_value", json!({"layer_id": id, "property": "rotation", "value": [30.0]}));
        }
        let want = matrices(&v, "main");
        assert!(want.iter().all(|f| f.iter().any(|(id, _)| id == &paper)), "the parented raster draws: {want:?}");
        let cancel = CancellationToken::default();
        let full = full_source(&v, "main");
        let implied: Vec<([f64; 2], [f64; 2])> = [&paper, &null, &pre].iter().map(|id| full.layer_anchor_position(id, S as i64, &cancel).unwrap()).collect();
        for (id, (anchor, position)) in [&paper, &null, &pre].into_iter().zip(&implied) {
            vcmd(&mut v, "property.enable_animation", json!({"layer_id": id, "property": "position", "time": S}));
            vcmd(&mut v, "property.enable_animation", json!({"layer_id": id, "property": "anchor", "time": S}));
            for (property, value) in [("anchor", anchor), ("position", position)] {
                let st = keyed(&v, id, property);
                assert_eq!((st["static_implied"].clone(), st["keyframes"][0]["value"].clone()), (json!(true), json!(value)), "{id} {property}: {st}");
            }
        }
        let got = matrices(&v, "main");
        for (a, b) in want.iter().zip(&got) {
            assert_eq!(a.len(), b.len());
            for ((ia, ma), (ib, mb)) in a.iter().zip(b) {
                assert_eq!(ia, ib);
                for (x, y) in ma.iter().zip(mb) {
                    assert!((x - y).abs() < 1e-9, "{ia}: enabling animation moved the layer: {ma:?} vs {mb:?}");
                }
            }
        }
        // A camera without a position stream is drawn at the composition centre, not at the port's value: refused.
        let before = (v.run().document_entry("composition").map(<[u8]>::to_vec), v.run().history());
        for property in ["position", "anchor"] {
            assert!(v.motion_command("property.enable_animation", &json!({"layer_id": camera, "property": property, "time": S})).is_err(), "{property}");
            assert_eq!(v.run().ops().last().unwrap()["error"], "property_default_unknown", "{property}");
        }
        assert_eq!((v.run().document_entry("composition").map(<[u8]>::to_vec), v.run().history()), before);
    }
}
