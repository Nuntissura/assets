//! Lane SMB-ID-STABILITY-REVISIONS-1: a run keeps editing however many layers with fresh ids come and
//! go. The run owns the undo and redo histories, so it tells the session which node ids its steps still
//! name (`Session::retire_revisions`); the entries of every other absent layer leave the session's
//! revision vector, which chronicle refuses `budget_exceeded` past `Budget.revisions` (8192).
//!
//! The tests set a small budget (`Run::set_revision_budget`), so a few hundred cycles are many times what
//! it holds. Fixture: the harness crate's `tests/fixtures/demo.handshake` (group layer ...0001, raster
//! layer ...0002 "layer-2").

use hsk_studio_accord::CancellationToken;
use hsk_studio_harness_core::{Harness, Place, PlacementWrite, Run, Selection};
mod support;
use serde_json::json;
use support::test_context;

const FIXTURE: &[u8] = include_bytes!("../../hsk-studio-harness/tests/fixtures/demo.handshake");
const L2: &str = "SLYR-019abcde-0000-7000-8000-000000000002";
/// Entries a raster layer has: name, visible, opacity, blend_mode, tiles, placement.
const RASTER_ENTRIES: usize = 6;

fn harness() -> Harness {
    Harness::new(Selection { providers: vec!["chronicle.patch".to_string()], ..Selection::default() }).unwrap()
}

/// A layer id no other call of this test takes.
fn fresh(n: usize) -> String {
    format!("SLYR-019abcde-0000-7000-8000-{:012x}", 0x10_0000 + n)
}

/// A new raster layer `id` named `fresh` at the top of the root stack.
fn create(id: &str) -> PlacementWrite {
    let record = serde_json::from_value(json!({
        "schema_id": "hsk.studio.layer@1", "layer_id": id, "name": "fresh", "parent": null,
        "kind": "raster", "payload": {"payload_kind": "raster", "tiles": []}, "visible": true,
    }))
    .unwrap();
    let operation = serde_json::from_value(json!({"layer_id": id, "operation_key": "source", "operation_kind": "source", "inputs": [],
        "outputs": [{"port_key": "out", "value_type": "image", "cardinality": "one", "semantic": "source"}]}))
    .unwrap();
    PlacementWrite { layer_id: id.to_string(), to: Some(Place::AtBeginning(None)), create: Some((record, operation)) }
}

fn delete(id: &str) -> PlacementWrite {
    PlacementWrite { layer_id: id.to_string(), to: None, create: None }
}

fn name_of(run: &Run<'_>, id: &str) -> Option<String> {
    run.snapshot().unwrap().document().layers.iter().find(|l| l.layer_id == id).map(|l| l.name.clone())
}

/// Asserts that the newest operation succeeded, naming its error otherwise.
#[track_caller]
fn ok(run: &Run<'_>, done: bool, what: &str) {
    assert!(done, "{what}: {:?}", run.ops().last().map(|o| o["error"].clone()));
}

/// A revision budget small enough for a test: 96 entries, the fixture's own and fourteen raster layers.
const BUDGET: usize = 96;

/// The user-visible claim. Three steps stay on the undo history (a layer created, renamed, deleted); then
/// 400 cycles each create, rename and delete a layer with a fresh id and undo all three, so the next
/// cycle's first command clears them from the redo history: 2400 entries of fresh ids, 25 times the budget.
/// Every command commits, an ordinary edit commits afterwards, and the held steps undo and redo. Without
/// the retirement a command is refused `budget_exceeded` once the vector passes 96 entries.
#[test]
fn fresh_id_cycles_far_past_the_revision_budget_keep_the_run_editable_and_its_held_steps_undoable() {
    let h = harness();
    let cancel = CancellationToken::default();
    let mut run = h.run(test_context(), &cancel);
    assert!(run.open_bytes(FIXTURE));
    assert!(run.set_revision_budget(BUDGET));
    let (budget, seed) = (BUDGET, run.revision_entries(None));

    let held = fresh(0);
    let done = run.restructure("new_layer", &[create(&held)]);
    ok(&run, done, "create the held layer");
    let done = run.rename(&held, "held", None);
    ok(&run, done, "rename the held layer");
    let done = run.restructure("delete_layer", &[delete(&held)]);
    ok(&run, done, "delete the held layer");

    let cycles = 400;
    for n in 1..=cycles {
        let id = fresh(n);
        let done = run.restructure("new_layer", &[create(&id)]);
        ok(&run, done, &format!("cycle {n} create"));
        let done = run.rename(&id, "edited", None);
        ok(&run, done, &format!("cycle {n} rename"));
        let done = run.restructure("delete_layer", &[delete(&id)]);
        ok(&run, done, &format!("cycle {n} delete"));
        for step in ["delete", "rename", "create"] {
            let done = run.undo();
            ok(&run, done, &format!("cycle {n} undo of the {step}"));
        }
    }
    assert!(cycles * RASTER_ENTRIES >= 25 * budget, "the cycles made far more entries than the budget holds");
    assert!(run.revision_entries(None) <= budget, "{} entries", run.revision_entries(None));
    assert_eq!(run.revision_entries(Some(&held)), RASTER_ENTRIES, "the held steps kept their layer's entries");
    assert_eq!(run.revision_entries(Some(&fresh(1))), 0, "a layer no step names has none");

    // An ordinary edit commits.
    let done = run.rename(L2, "edited", None);
    ok(&run, done, "an ordinary edit after the cycles");
    assert_eq!(name_of(&run, L2).as_deref(), Some("edited"));

    // The held steps undo: the edit, then the delete, the rename and the create of the held layer.
    let done = run.undo();
    ok(&run, done, "undo of the ordinary edit");
    let done = run.undo();
    ok(&run, done, "undo of the held delete");
    assert_eq!(name_of(&run, &held).as_deref(), Some("held"));
    let done = run.undo();
    ok(&run, done, "undo of the held rename");
    assert_eq!(name_of(&run, &held).as_deref(), Some("fresh"));
    let done = run.undo();
    ok(&run, done, "undo of the held create");
    assert_eq!(name_of(&run, &held), None);
    assert!(run.history()["undo"].as_array().unwrap().is_empty(), "{}", run.history());

    // And redo.
    for (step, name) in [("create", Some("fresh")), ("rename", Some("held")), ("delete", None)] {
        let done = run.redo();
        ok(&run, done, &format!("redo of the held {step}"));
        assert_eq!(name_of(&run, &held).as_deref(), name, "after the redo of the {step}");
    }
    let done = run.redo();
    ok(&run, done, "redo of the ordinary edit");
    assert_eq!(name_of(&run, L2).as_deref(), Some("edited"));
    assert!(run.revision_entries(None) <= seed + RASTER_ENTRIES + budget / 2, "{} entries", run.revision_entries(None));
}

/// The call site's guard. With the vector past the mark at which the run retires (ten live layers), a
/// step on the REDO history keeps its layer's entries, and its redo and undo apply; a new command clears
/// the redo history, and with it the entries of the layer only that step named.
#[test]
fn a_step_on_the_redo_history_keeps_its_entries_and_a_new_command_releases_them() {
    let h = harness();
    let cancel = CancellationToken::default();
    let mut run = h.run(test_context(), &cancel);
    assert!(run.open_bytes(FIXTURE));
    assert!(run.set_revision_budget(BUDGET));
    let budget = BUDGET;
    for n in 1..=10 {
        let done = run.restructure("new_layer", &[create(&fresh(n))]);
        ok(&run, done, &format!("ballast layer {n}"));
    }
    let ballast = run.revision_entries(None);
    assert!(ballast > budget / 2, "{ballast} entries: past the retirement mark");

    let gone = fresh(0);
    let done = run.restructure("new_layer", &[create(&gone)]);
    ok(&run, done, "create");
    let done = run.undo();
    ok(&run, done, "undo of the create");
    assert_eq!(name_of(&run, &gone), None);
    assert_eq!(run.revision_entries(Some(&gone)), RASTER_ENTRIES, "the redo step still names the layer");

    let done = run.redo();
    ok(&run, done, "redo of the create");
    assert_eq!(name_of(&run, &gone).as_deref(), Some("fresh"));
    let done = run.undo();
    ok(&run, done, "undo of the create, again");
    assert_eq!(run.revision_entries(Some(&gone)), RASTER_ENTRIES);

    // A new command clears the redo history: no step names the layer any more.
    let done = run.rename(L2, "edited", None);
    ok(&run, done, "a new command");
    assert!(run.history()["redo"].as_array().unwrap().is_empty(), "{}", run.history());
    assert_eq!(run.revision_entries(Some(&gone)), 0, "the cleared redo step released its layer's entries");
    assert_eq!(run.revision_entries(None), ballast, "nothing else left: every other layer is live");

    // The live layers and the undo history are untouched: the rename undoes, and the id is free again.
    let done = run.undo();
    ok(&run, done, "undo of the new command");
    assert_eq!(name_of(&run, L2).as_deref(), Some("layer-2"));
    let done = run.restructure("new_layer", &[create(&gone)]);
    ok(&run, done, "a new layer with the released id");
    assert_eq!(run.revision_entries(Some(&gone)), RASTER_ENTRIES);
}
