//! Lane SMB-MENU-EFFECT-BOARD-LEAVES-1 (feature `viewer`): two designed menu leaves run their catalog commands
//! through the one menu path (`Viewer::run_menu_leaf`, the call the drive surface and the native window make).
//! EFFECTS > Effect Stack > Disable All Effects runs `effect.toggle {layer: selected, enabled: false}` (no instance:
//! the whole stack; the label-to-command mapping is a reading of [STU-SHL-031] and [STU-FX-007], not spec-given).
//! DOCUMENT > Boards > New Board runs `board.add` with the command's own defaults, behind a `container:board` gate:
//! the profile ([STU-SHL-047]) holds the board container exactly when the document is in whiteboard mode
//! ([STU-WB-001]), so outside a whiteboard the leaf is greyed with the container reason and runs nothing. Both
//! commands are leaves, so neither is `palette_only` ([STU-SHL-013], MENU-INV-1). Headless (no window).
//! The canceled-outcome test of the lane (review F5 of 2adb7501) is a unit test of harness-view
//! `view/commands.rs`: the viewer's cancel token is private to that crate.
#![cfg(feature = "viewer")]

mod common;

use common::{L, Scratch, layered_psd};
use hsk_studio_harness::view::Viewer;
use hsk_studio_harness::view::menu_tree::descriptors::{AvailabilityState, ReasonCode};
use hsk_studio_harness::view::menu_tree::{self, ContainerKind, MenuContext};
use hsk_studio_harness::view::render::Prefer;
use hsk_studio_harness_core::document_new::{DocumentProfile, NewDocument};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::path::Path;

const DISABLE_ALL: &str = "studio.effects.effect_stack.disable_all_effects";
const NEW_BOARD: &str = "studio.document.boards.new_board";

/// 32x32: `bg` opaque; `art` a 16x16 square at (8, 8).
fn art_psd() -> Vec<u8> {
    let n = 32 * 32;
    layered_psd(
        32,
        32,
        &[
            L { name: "bg", rect: [0, 0, 32, 32], channels: vec![(0, vec![40; n]), (1, vec![80; n]), (2, vec![120; n])] },
            L { name: "art", rect: [8, 8, 24, 24], channels: vec![(0, vec![200; 256]), (1, vec![128; 256]), (2, vec![64; 256])] },
        ],
    )
}

fn open(path: &Path) -> Viewer {
    let mut v = Viewer::new(Prefer::Cpu);
    v.open(path).unwrap_or_else(|e| panic!("open {}: {e}", path.display()));
    v
}

fn new_doc(profile: DocumentProfile, size: Option<(f64, f64)>) -> Viewer {
    let mut v = Viewer::new(Prefer::Cpu);
    v.new_document(&NewDocument::new(profile, size), None).unwrap_or_else(|e| panic!("new document: {e}"));
    v
}

fn layer(v: &Viewer, name: &str) -> String {
    let snap = v.run().snapshot().unwrap();
    snap.document().layers.iter().find(|l| l.name == name).unwrap_or_else(|| panic!("layer {name}")).layer_id.clone()
}

fn undo(v: &Viewer) -> Vec<String> {
    v.run().history()["undo"].as_array().unwrap().iter().map(|s| s.as_str().unwrap().to_string()).collect()
}

fn row(v: &mut Viewer, id: &str, params: Value) -> Value {
    let map: Map<String, Value> = params.as_object().cloned().unwrap_or_default();
    v.run_command(id, &map).unwrap_or_else(|r| panic!("{id} refused: {} {}", r.code, r.detail))
}

fn leaf(v: &mut Viewer, id: &str) -> Result<menu_tree::MenuRun, Box<menu_tree::MenuRefusal>> {
    v.run_menu_leaf(&MenuContext::everything(), id)
}

/// The stack's master switch and each entry's own switch.
fn switches(v: &mut Viewer, layer: &str) -> (Value, Vec<Value>) {
    let read = row(v, "effect.read", json!({"layer": layer}));
    (read["enabled"].clone(), read["filters"].as_array().unwrap().iter().map(|f| f["enabled"].clone()).collect())
}

fn boards(v: &mut Viewer) -> Vec<Value> {
    row(v, "board.read", json!({}))["boards"].as_array().unwrap().clone()
}

/// (1) Disable All Effects: greyed with the selection reason when nothing is selected; on a selected raster layer
/// with a smart filter stack it turns the WHOLE stack off (the entries keep their own switches) as ONE undo step
/// named by the catalog id, and undo restores it; a second run and a layer without a stack answer the command's own
/// refusals and change nothing.
#[test]
fn disable_all_effects_runs_effect_toggle_on_the_selected_layers_whole_stack_as_one_undo_step() {
    let scratch = Scratch::new("menu-leaf-effect");
    let src = scratch.0.join("art.psd");
    std::fs::write(&src, art_psd()).unwrap();
    let mut v = open(&src);
    let (art, bg) = (layer(&v, "art"), layer(&v, "bg"));
    row(&mut v, "effect.apply", json!({"layer": art, "filter_kind": "gaussian_blur", "params": {"radius_px": 2}}));
    row(&mut v, "effect.apply", json!({"layer": art, "filter_kind": "sharpen"}));
    assert_eq!(switches(&mut v, &art), (json!(true), vec![json!(true), json!(true)]));

    // Nothing selected: the leaf is not available, with the selection reason; nothing runs.
    v.select(None);
    let (steps, ops) = (undo(&v), v.run().ops().len());
    let e = leaf(&mut v, DISABLE_ALL).unwrap_err();
    assert_eq!(e.code, "needs_selection", "{e:?}");
    let a = e.availability.as_ref().expect("the menu's own record");
    assert_eq!(a.reason_code, Some(ReasonCode::NeedsSelection), "{a:?}");
    assert_eq!((undo(&v), v.run().ops().len()), (steps.clone(), ops), "a greyed leaf runs nothing");
    assert_eq!(switches(&mut v, &art).0, json!(true));

    // The stack's layer selected: one step, the whole stack off, each entry's own switch untouched.
    v.select(Some(art.clone()));
    let (bar, _) = v.studio_menu(&MenuContext::everything());
    assert!(bar.find(DISABLE_ALL).unwrap().availability.is_available(), "{:?}", bar.find(DISABLE_ALL).unwrap().availability);
    let run = leaf(&mut v, DISABLE_ALL).unwrap_or_else(|e| panic!("{DISABLE_ALL}: {e:?}"));
    assert_eq!(run.command, "effect.toggle");
    let want: BTreeMap<String, String> = [("layer".to_string(), art.clone()), ("enabled".to_string(), "false".to_string())].into_iter().collect();
    assert_eq!(run.params, want, "no instance: the whole stack");
    let after = undo(&v);
    assert_eq!(after.len(), steps.len() + 1, "one undo step: {after:?}");
    let name = after.last().unwrap();
    assert_eq!(name.split(' ').next(), Some("effect.toggle"), "the step is named by the catalog id: {after:?}");
    assert_eq!(run.undo_name, Some(json!(name)));
    assert_eq!(switches(&mut v, &art), (json!(false), vec![json!(true), json!(true)]));
    assert_eq!(v.state_json()["selected"], json!(art), "the selection stays");

    // Already off: the command's own refusal, no step.
    let e = leaf(&mut v, DISABLE_ALL).unwrap_err();
    assert_eq!((e.code.as_str(), e.command.as_deref(), e.availability.is_none()), ("nothing_to_change", Some("effect.toggle"), true), "{e:?}");
    assert_eq!(undo(&v), after);

    // Undo restores the stack; redo turns it off again.
    v.undo().unwrap();
    assert_eq!(switches(&mut v, &art), (json!(true), vec![json!(true), json!(true)]));
    assert_eq!(undo(&v), steps);
    v.redo().unwrap();
    assert_eq!(switches(&mut v, &art).0, json!(false));

    // A layer without a smart filter stack: the command's own typed refusal comes back, and nothing changes.
    v.select(Some(bg.clone()));
    let (steps, entry) = (undo(&v), v.run().document_entry("raster_records").map(<[u8]>::to_vec));
    let e = leaf(&mut v, DISABLE_ALL).unwrap_err();
    assert_eq!((e.code.as_str(), e.command.as_deref(), e.availability.is_none()), ("effect_instance_unknown", Some("effect.toggle"), true), "{e:?}");
    assert_eq!(undo(&v), steps, "a refusal makes no step");
    assert_eq!(v.run().document_entry("raster_records").map(<[u8]>::to_vec), entry, "a refusal leaves the entry");
}

/// (2) New Board: in a whiteboard document the leaf is available and adds a board with the command's defaults as
/// ONE undo step; undo and redo move the board. The step's name is printed, not asserted: at the lane's base
/// `board.add` names its step through `Run::add_artboard` (reported to the lead).
#[test]
fn new_board_runs_board_add_as_one_undo_step_in_a_whiteboard_document() {
    let mut v = new_doc(DocumentProfile::Board, None);
    assert!(v.menu_profile().containers.contains(&ContainerKind::Board), "{:?}", v.menu_profile());
    let (bar, _) = v.studio_menu(&MenuContext::everything());
    assert!(bar.find(NEW_BOARD).unwrap().availability.is_available(), "{:?}", bar.find(NEW_BOARD).unwrap().availability);
    assert_eq!(boards(&mut v).len(), 1);
    let steps = undo(&v);
    let run = leaf(&mut v, NEW_BOARD).unwrap_or_else(|e| panic!("{NEW_BOARD}: {e:?}"));
    assert_eq!(run.command, "board.add");
    assert!(run.params.is_empty(), "every parameter is optional; the leaf gives none: {:?}", run.params);
    let after = undo(&v);
    assert_eq!(after.len(), steps.len() + 1, "one undo step: {after:?}");
    assert_eq!(run.undo_name, Some(json!(after.last().unwrap())));
    println!("board.add undo step name: {:?}", after.last().unwrap());
    let all = boards(&mut v);
    assert_eq!(all.len(), 2, "{all:?}");
    assert_eq!((all[1]["name"].as_str(), run.result["board_id"].as_str()), (Some("Board 2"), all[1]["board_id"].as_str()), "{all:?}");
    v.undo().unwrap();
    assert_eq!((boards(&mut v).len(), undo(&v)), (1, steps));
    v.redo().unwrap();
    assert_eq!(boards(&mut v).len(), 2);
    // A second board: the leaf stays available.
    leaf(&mut v, NEW_BOARD).unwrap_or_else(|e| panic!("{NEW_BOARD} again: {e:?}"));
    assert_eq!(boards(&mut v).len(), 3);
}

/// (2) The gate: outside a whiteboard document the leaf is NOT available, with the container reason; it never runs
/// into the command's `not_whiteboard_document`, and nothing is recorded.
#[test]
fn new_board_is_greyed_with_the_container_reason_outside_a_whiteboard_document() {
    let scratch = Scratch::new("menu-leaf-board-gate");
    let src = scratch.0.join("art.psd");
    std::fs::write(&src, art_psd()).unwrap();
    for (what, mut v) in [("vector", new_doc(DocumentProfile::Vector, Some((800.0, 600.0)))), ("raster", open(&src))] {
        assert!(!v.menu_profile().containers.contains(&ContainerKind::Board), "{what}: {:?}", v.menu_profile());
        let (steps, ops) = (undo(&v), v.run().ops().len());
        let e = leaf(&mut v, NEW_BOARD).unwrap_err();
        assert_eq!(e.code, "no_such_container", "{what}: {e:?}");
        assert_eq!(e.command, None, "{what}: nothing ran");
        let a = e.availability.as_ref().unwrap_or_else(|| panic!("{what}: the menu's own record"));
        assert_eq!((a.state, a.reason_code, a.remedy_command_id.as_deref()), (AvailabilityState::NotInThisDocument, Some(ReasonCode::NoSuchContainer), None), "{what}: {a:?}");
        assert_eq!(a.reason_text.as_deref(), Some("needs a board container"), "{what}");
        assert_eq!((undo(&v), v.run().ops().len()), (steps, ops), "{what}: a greyed leaf runs and records nothing");
    }
    // No document: an empty profile, no panic.
    let mut none = Viewer::new(Prefer::Cpu);
    assert!(none.menu_profile().containers.is_empty());
    assert!(leaf(&mut none, NEW_BOARD).is_err());
}

/// (2) The board container is the document's own: it is in the profile exactly when whiteboard mode is on, and it
/// survives save and reopen (a vector document saved and reopened still has none).
#[test]
fn the_board_container_follows_whiteboard_mode_through_save_and_reopen() {
    let scratch = Scratch::new("menu-leaf-board-reopen");
    let mut board = new_doc(DocumentProfile::Board, None);
    leaf(&mut board, NEW_BOARD).unwrap_or_else(|e| panic!("{NEW_BOARD}: {e:?}"));
    let saved = scratch.0.join("board.handshake");
    board.save(&saved, false).unwrap();
    let mut again = open(&saved);
    assert_eq!(row(&mut again, "board.read", json!({}))["whiteboard_mode"], true);
    let p = again.menu_profile();
    assert!(p.containers.contains(&ContainerKind::Board) && p.signature().contains(&"board"), "{p:?}");
    assert_eq!(boards(&mut again).len(), 2);
    leaf(&mut again, NEW_BOARD).unwrap_or_else(|e| panic!("{NEW_BOARD} after reopen: {e:?}"));
    assert_eq!(boards(&mut again).len(), 3);

    let mut vector = new_doc(DocumentProfile::Vector, Some((800.0, 600.0)));
    let saved = scratch.0.join("vector.handshake");
    vector.save(&saved, false).unwrap();
    let mut again = open(&saved);
    assert_eq!(row(&mut again, "board.read", json!({}))["whiteboard_mode"], false);
    assert!(!again.menu_profile().containers.contains(&ContainerKind::Board), "{:?}", again.menu_profile());
    assert_eq!(leaf(&mut again, NEW_BOARD).unwrap_err().code, "no_such_container");
}

/// (3) Both commands are leaves: neither is `palette_only`, the reached set and the shared executor hold both
/// (MENU-INV-1's two states, never both), and the executor checks their declared parameters before anything runs.
#[test]
fn both_commands_are_leaves_and_neither_is_palette_only() {
    let reached = menu_tree::reached_commands();
    for (id, command, requires) in [(DISABLE_ALL, "effect.toggle", "selection:>=1"), (NEW_BOARD, "board.add", "container:board")] {
        let l = menu_tree::leaf(id).unwrap_or_else(|| panic!("{id} is a catalog leaf"));
        assert_eq!((l.command, l.requires), (command, requires), "{id}");
        assert!(reached.contains(command), "{command} is reached by a leaf");
        assert!(!menu_tree::PALETTE_ONLY.iter().any(|(c, _)| *c == command), "{command}: a leaf and palette_only (no third state)");
        assert!(menu_tree::CATALOG_COMMANDS.contains(&command), "{command}: the shared executor runs it");
    }
    // Hostile parameters at the shared executor: typed refusals before anything runs.
    let mut v = new_doc(DocumentProfile::Board, None);
    let (steps, ops) = (undo(&v), v.run().ops().len());
    let params = |pairs: &[(&str, &str)]| pairs.iter().map(|(k, v)| ((*k).to_string(), (*v).to_string())).collect::<BTreeMap<String, String>>();
    let refusal = |v: &mut Viewer, id: &str, p: BTreeMap<String, String>| match menu_tree::run_catalog(v, id, &p) {
        Some(Err(e)) => (e.code, e.detail),
        other => panic!("{id} {p:?}: expected a parameter refusal, got {other:?}"),
    };
    assert_eq!(refusal(&mut v, "board.add", params(&[("colour", "red")])), ("parameter_unknown", json!({"key": "colour"})));
    assert_eq!(refusal(&mut v, "effect.toggle", params(&[("layer", "x")])), ("parameter_missing", json!({"key": "enabled"})));
    assert_eq!(refusal(&mut v, "effect.toggle", params(&[("layer", "x"), ("enabled", "false"), ("stack", "all")])), ("parameter_unknown", json!({"key": "stack"})));
    assert_eq!((undo(&v), v.run().ops().len()), (steps, ops), "a parameter refusal runs and records nothing");
}
