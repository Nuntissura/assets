//! Lane SMB-ID-STABILITY-REVISIONS-1 (first slice of SMB-LAYER-ID-STABILITY-1): the session's revision
//! vector ([STU-CON-024]) is bounded by the live document plus the history its caller still holds, not by
//! the number of layer ids ever created. `Session::retire_revisions(reachable)` drops the entries of nodes
//! that are absent from the live document and that the caller's undo and redo steps no longer name.
//!
//! The tests are their own history owner: they hold chronicle inverses ([STU-CON-025]) and tell the session
//! which node ids those inverses name. Every layer of a cycle takes a FRESH id (never minted before), as a
//! never-reuse mint would.
//!
//! Known residual, pinned by test 4 and not closed here: a caller that retires an id while it still holds a
//! step for it, and then reuses that id, can see the new layer's revisions climb to the stale number, so the
//! stale step is accepted (the ABA case of [STU-CON-024]). Never-reuse ids, or a revision floor in chronicle,
//! remove it.
use hsk_studio_accord::{ActorContext, CancellationToken};
use hsk_studio_chronicle::{
    self as chronicle, Actor, Inverse, LayerCreate, Patch, PlaceCommand, PlaceMode, Placement, Property, PropertyAddress, PropertyRead, PropertyValue, PropertyWrite,
};
use hsk_studio_folio::{self as folio, NodeKind, NodeRef};
use hsk_studio_observe::{DeliveryClass, DeliveryError, SinkPort};
use hsk_studio_package::{AssetSource, Extras, Limits, MemoryAssetSource, WriteOptions, write_package_with};
use hsk_studio_session::*;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
};

fn identity(prefix: &str, n: u32) -> String {
    format!("{prefix}-019abcde-0000-7000-8000-{n:012x}")
}

/// The id of the layer of cycle `n`: no cycle takes an id twice.
fn fresh(n: u32) -> String {
    identity("SLYR", 0x1000 + n)
}

const GROUP: u32 = 1;
const LIVE: u32 = 2;

fn token() -> CancellationToken {
    CancellationToken::default()
}

struct Granted;
impl folio::Resolver for Granted {
    fn primitive(&self, _: &str, _: &str) -> folio::Resolution {
        folio::Resolution::Available
    }
    fn profile(&self, _: &str) -> folio::Resolution {
        folio::Resolution::Available
    }
    fn tile(&self, _: &folio::TileRef) -> folio::Resolution {
        folio::Resolution::Available
    }
    fn format_supported(&self, _: &str) -> bool {
        true
    }
    fn primitive_layer_binding(&self, _: &str, _: &str) -> bool {
        false
    }
}

struct Quiet;
impl SinkPort for Quiet {
    fn try_send(&mut self, _: DeliveryClass, _: &[u8]) -> Result<(), DeliveryError> {
        Ok(())
    }
}

fn layer_json(id: &str, name: &str, kind: &str, payload: Value) -> Value {
    json!({"schema_id":"hsk.studio.layer@1","layer_id":id,"name":name,"parent":null,"kind":kind,"payload":payload,"visible":true})
}

fn source_operation(id: &str) -> Value {
    json!({"layer_id":id,"operation_key":"source","operation_kind":"source","inputs":[],"outputs":[{"port_key":"out","value_type":"image","cardinality":"one","semantic":"source"}]})
}

/// A package whose document holds a group layer (the root stack) with one raster layer inside it.
fn package() -> Vec<u8> {
    let (group, live) = (identity("SLYR", GROUP), identity("SLYR", LIVE));
    let doc = json!({
        "schema_id":"hsk.studio.document@1","document_id":identity("SDOC",1),"revision":7,"geometry_unit":"px","colour_mode":3,"bits_per_channel":8,
        "working_space_rgb":null,"working_space_cmyk":null,"working_space_gray":null,"working_space_spot":null,"blending_space":null,
        "artboards":[],"page_spreads":[],
        "layers":[layer_json(&group,"group","group",json!({"payload_kind":"group"})),layer_json(&live,"live","raster",json!({"payload_kind":"raster","tiles":[]}))],
        "graph":{"schema_id":"hsk.studio.layer_graph@1",
            "operations":[
                source_operation(&live),
                {"layer_id":group,"operation_key":"mix","operation_kind":"composite","inputs":[{"port_key":"inputs","value_type":"image","cardinality":"many","semantic":"ordered_composite"}],"outputs":[{"port_key":"out","value_type":"image","cardinality":"one","semantic":"composite_result"}]}],
            "edges":[{"source":{"layer_id":live,"operation_key":"source","port_key":"out"},"target":{"layer_id":group,"operation_key":"mix","port_key":"inputs"},"dependency_kind":"data","input_ordinal":0}],
            "outputs":[{"layer_id":group,"operation_key":"mix","port_key":"out"}]}
    });
    let snapshot = match folio::inspect_bytes(&serde_json::to_vec(&doc).unwrap(), folio::Budget::default(), &token(), &Granted).unwrap() {
        folio::Inspection::Editable(s) => s,
        folio::Inspection::ReadOnly(_) => panic!("fixture became read-only"),
    };
    let assets = MemoryAssetSource::new();
    let mut bytes = Vec::new();
    write_package_with(&snapshot, &assets as &dyn AssetSource, &Extras { quarantined: &[], previews: &[] }, &WriteOptions::default(), &Limits::default(), &token(), &mut bytes).unwrap();
    bytes
}

fn actor_context() -> ActorContext {
    ActorContext::new("account", "principal", "owner", "owner-principal", "space", "session").unwrap()
}

fn patch_actor() -> Actor {
    Actor {
        account_id: "account".into(),
        principal_id: "principal".into(),
        owner_account_id: "owner".into(),
        owner_principal_id: "owner-principal".into(),
        access_space_id: "space".into(),
        session_id: "session".into(),
    }
}

fn address(id: &str, property: Property) -> PropertyAddress {
    PropertyAddress { target: NodeRef { node_kind: NodeKind::Layer, node_id: id.to_owned() }, property }
}

/// A session and the caller's side of it: command numbering and, with a commit authority, keys.
struct Doc {
    s: Session,
    n: u64,
    keyed: bool,
}

impl Doc {
    /// `revisions`: the chronicle revision budget of the session (`None` = the default, 8192).
    fn open(revisions: Option<usize>) -> Self {
        Self::open_with(revisions, SessionPorts::new(Box::new(Quiet)).with_resolver(Box::new(Granted)), false)
    }

    fn open_with(revisions: Option<usize>, ports: SessionPorts, keyed: bool) -> Self {
        let mut config = SessionConfig::new(actor_context());
        if let Some(revisions) = revisions {
            config.budgets.chronicle.revisions = revisions;
        }
        Self { s: Session::open_bytes(&package(), config, ports, &token()).unwrap(), n: 0, keyed }
    }

    /// The vector's revision of an address; `None` when the vector does not name it.
    fn revision(&self, id: &str, property: Property) -> Option<u64> {
        let address = address(id, property);
        self.s.revisions().iter().find(|e| e.address == address).map(|e| e.revision)
    }

    /// Entries of the vector that name the node `id`.
    fn entries(&self, id: &str) -> usize {
        self.s.revisions().iter().filter(|e| e.address.target.node_id == id).count()
    }

    fn layer(&self, id: &str) -> Option<&folio::StudioLayer> {
        self.s.snapshot().document().layers.iter().find(|l| l.layer_id == id)
    }

    fn placement(&self, id: &str) -> PropertyValue {
        PropertyValue::Placement(self.s.layer_placement(id).map(|(parent, index)| Placement { parent, index }))
    }

    fn submit(&mut self, reads: Vec<PropertyRead>, writes: Vec<PropertyWrite>) -> Result<Applied, Failed> {
        self.n += 1;
        let patch = Patch {
            transport_version: 1,
            document_id: identity("SDOC", 1),
            base_revision: self.s.document_revision(),
            command_id: format!("command-{}", self.n),
            correlation_id: self.n,
            actor: patch_actor(),
            reads,
            writes,
        };
        self.send(&patch)
    }

    fn send(&mut self, patch: &Patch) -> Result<Applied, Failed> {
        let params = serde_json::to_vec(patch).unwrap();
        let revision = self.s.document_revision();
        if self.keyed {
            let key = IdempotencyKey::parse(&patch.command_id).unwrap();
            self.s.submit_keyed(&key, CHRONICLE_PROVIDER_ID, &params, revision, &token())
        } else {
            self.s.submit(CHRONICLE_PROVIDER_ID, &params, revision, &token())
        }
    }

    /// A new raster layer `id` named `fresh` at the top of the root stack; the read quotes the vector's
    /// placement revision, or 0 for a layer the vector does not name (chronicle: never seen).
    fn create(&mut self, id: &str) -> Result<Applied, Failed> {
        let layer = serde_json::from_value(layer_json(id, "fresh", "raster", json!({"payload_kind":"raster","tiles":[]}))).unwrap();
        let operation = serde_json::from_value(source_operation(id)).unwrap();
        let place = PlaceCommand { mode: PlaceMode::PlaceAtBeginning, anchor: None, create: Some(Box::new(LayerCreate { layer, operation })) };
        let at = address(id, Property::Placement);
        let read = PropertyRead { address: at.clone(), expected_revision: self.revision(id, Property::Placement).unwrap_or(0), expected_value: self.placement(id) };
        self.submit(vec![read], vec![PropertyWrite { address: at, value: PropertyValue::Place(Some(place)) }])
    }

    fn delete(&mut self, id: &str) -> Result<Applied, Failed> {
        let at = address(id, Property::Placement);
        let read = PropertyRead { address: at.clone(), expected_revision: self.revision(id, Property::Placement).unwrap_or(0), expected_value: self.placement(id) };
        self.submit(vec![read], vec![PropertyWrite { address: at, value: PropertyValue::Place(None) }])
    }

    /// A rename whose read quotes `revision` (the vector's own when `None`).
    fn rename_at(&mut self, id: &str, from: &str, to: &str, revision: Option<u64>) -> Result<Applied, Failed> {
        let at = address(id, Property::Name);
        let expected_revision = revision.or_else(|| self.revision(id, Property::Name)).unwrap_or(0);
        let read = PropertyRead { address: at.clone(), expected_revision, expected_value: PropertyValue::String(from.into()) };
        self.submit(vec![read], vec![PropertyWrite { address: at, value: PropertyValue::String(to.into()) }])
    }

    fn rename(&mut self, id: &str, from: &str, to: &str) -> Result<Applied, Failed> {
        self.rename_at(id, from, to, None)
    }

    /// Submits `inverse` exactly as chronicle wrote it (its reads quote the revisions the step left),
    /// under a fresh command identity ([STU-CON-025]).
    fn invert(&mut self, inverse: &Inverse) -> Result<Applied, Failed> {
        self.n += 1;
        let patch = inverse.invocation(format!("command-{}", self.n), self.n, patch_actor(), self.s.document_revision());
        self.send(&patch)
    }

    /// One cycle with the fresh id `id`: create, rename, delete. The three inverses, in that order.
    fn cycle(&mut self, id: &str) -> [Inverse; 3] {
        let code = |f: Failed| f.error.code();
        let created = self.create(id).unwrap_or_else(|f| panic!("create {id}: {}", code(f)));
        let renamed = self.rename(id, "fresh", "edited").unwrap_or_else(|f| panic!("rename {id}: {}", code(f)));
        let deleted = self.delete(id).unwrap_or_else(|f| panic!("delete {id}: {}", code(f)));
        [created.inverse.unwrap(), renamed.inverse.unwrap(), deleted.inverse.unwrap()]
    }
}

/// The node ids the steps of a history name: what its owner passes to `retire_revisions`.
fn named(history: &[&Inverse]) -> BTreeSet<String> {
    history.iter().flat_map(|i| i.reads.iter().map(|r| &r.address).chain(i.writes.iter().map(|w| &w.address))).map(|a| a.target.node_id.clone()).collect()
}

fn nothing() -> BTreeSet<String> {
    BTreeSet::new()
}

/// Entries a raster layer has: name, visible, opacity, blend_mode, tiles, placement.
const RASTER_ENTRIES: usize = 6;

/// Test 1. With a revision budget of 48 entries, 40 cycles create 240 entries of fresh ids. The caller
/// holds no step and says so after each cycle; every cycle and then an ordinary edit of a live layer
/// commit. Without retirement the eighth create is refused `budget_exceeded` (12 + 7 x 6 = 54 > 48).
#[test]
fn fresh_id_cycles_past_the_revision_budget_leave_room_for_an_ordinary_edit() {
    let mut doc = Doc::open(Some(48));
    let seed = doc.s.revisions().to_vec();
    assert_eq!(seed, chronicle::seed_revisions(doc.s.snapshot().document()));
    let mut retired = 0;
    for n in 0..40 {
        doc.cycle(&fresh(n));
        retired += doc.s.retire_revisions(&nothing());
    }
    assert_eq!(retired, 40 * RASTER_ENTRIES, "every deleted layer's entries left");
    assert_eq!(doc.s.revisions(), seed.as_slice(), "the vector is the live document's again");
    assert!(doc.s.revisions().len() <= doc.s.revision_budget());
    let live = identity("SLYR", LIVE);
    let applied = doc.rename(&live, "live", "edited").unwrap_or_else(|f| panic!("an ordinary edit: {}", f.error.code()));
    assert!(applied.changed);
    assert_eq!(doc.revision(&live, Property::Name), Some(1));
}

/// Twelve cycles; the caller holds the three steps of the newest cycle only and retires after each
/// cycle. The session, the newest id and its three inverses (create, rename, delete).
fn newest_cycle_held() -> (Doc, String, [Inverse; 3]) {
    let mut doc = Doc::open(None);
    let seed = doc.s.revisions().len();
    let mut held = None;
    for n in 0..12 {
        let id = fresh(n);
        let steps = doc.cycle(&id);
        // The caller dropped the steps of the cycle before this one.
        let dropped = doc.s.retire_revisions(&named(&steps.iter().collect::<Vec<_>>()));
        assert_eq!(dropped, if n == 0 { 0 } else { RASTER_ENTRIES }, "cycle {n}");
        held = Some((id, steps));
    }
    let (id, steps) = held.unwrap();
    assert_eq!(doc.s.revisions().len(), seed + RASTER_ENTRIES, "the live document and the one held layer");
    assert_eq!(doc.revision(&id, Property::Placement), Some(2), "created, then deleted");
    assert_eq!(doc.revision(&id, Property::Name), Some(1), "renamed once");
    (doc, id, steps)
}

/// Test 2. Undo across the retirement: the held inverse of the newest delete, submitted with the
/// revisions chronicle wrote into it, re-creates the layer; the held rename inverse then finds the
/// name revision it expects, and a later edit quotes the vector's revision.
#[test]
fn undo_across_a_retirement_recreates_the_newest_deleted_layer_at_its_true_revisions() {
    let (mut doc, id, [_, renamed, deleted]) = newest_cycle_held();
    doc.invert(&deleted).unwrap_or_else(|f| panic!("undo of the delete: {}", f.error.code()));
    assert_eq!(doc.layer(&id).map(|l| l.name.as_str()), Some("edited"));
    assert_eq!(doc.revision(&id, Property::Placement), Some(3));
    assert_eq!(doc.revision(&id, Property::Name), Some(1), "kept across the delete");
    doc.invert(&renamed).unwrap_or_else(|f| panic!("undo of the rename: {}", f.error.code()));
    assert_eq!(doc.layer(&id).map(|l| l.name.as_str()), Some("fresh"));
    assert_eq!(doc.revision(&id, Property::Name), Some(2));
    doc.rename(&id, "fresh", "later").unwrap_or_else(|f| panic!("a later edit: {}", f.error.code()));
    assert_eq!(doc.revision(&id, Property::Name), Some(3));
}

/// Test 3. Redo after that undo: the redo steps the caller now holds keep the layer's entries through a
/// retirement, and apply with the revisions chronicle wrote. Once the caller drops them, the entries go.
#[test]
fn redo_after_the_undo_applies_and_a_dropped_history_releases_the_entries() {
    let (mut doc, id, [created, renamed, deleted]) = newest_cycle_held();
    let seed = doc.s.revisions().len() - RASTER_ENTRIES;
    let redo_delete = doc.invert(&deleted).unwrap().inverse.unwrap();
    let redo_rename = doc.invert(&renamed).unwrap().inverse.unwrap();
    assert_eq!(doc.s.retire_revisions(&named(&[&created, &redo_delete, &redo_rename])), 0, "the layer is live and its steps are held");
    doc.invert(&redo_rename).unwrap_or_else(|f| panic!("redo of the rename: {}", f.error.code()));
    assert_eq!(doc.layer(&id).map(|l| l.name.as_str()), Some("edited"));
    let undo_delete = doc.invert(&redo_delete).unwrap_or_else(|f| panic!("redo of the delete: {}", f.error.code())).inverse.unwrap();
    assert!(doc.layer(&id).is_none());
    assert_eq!((doc.revision(&id, Property::Placement), doc.revision(&id, Property::Name)), (Some(4), Some(3)));
    // Held on the undo history again: nothing leaves.
    assert_eq!(doc.s.retire_revisions(&named(&[&undo_delete])), 0);
    assert_eq!(doc.entries(&id), RASTER_ENTRIES);
    // The caller drops its history.
    assert_eq!(doc.s.retire_revisions(&nothing()), RASTER_ENTRIES);
    assert_eq!(doc.s.revisions().len(), seed);
}

/// Test 4. A new layer that takes a retired id starts again as a never-seen layer, and a patch that
/// quotes the retired revisions is refused `revision_conflict` and changes nothing. (The residual in the
/// module docs: the refusal rests on the revisions differing.)
#[test]
fn a_new_layer_with_a_retired_id_starts_again_and_a_stale_revision_is_refused() {
    let mut doc = Doc::open(None);
    let id = fresh(0);
    let [_, _, deleted] = doc.cycle(&id);
    assert_eq!((doc.revision(&id, Property::Placement), doc.revision(&id, Property::Name)), (Some(2), Some(1)));
    assert_eq!(doc.s.retire_revisions(&nothing()), RASTER_ENTRIES);
    assert_eq!(doc.entries(&id), 0);
    doc.create(&id).unwrap_or_else(|f| panic!("a new layer with the retired id: {}", f.error.code()));
    assert_eq!((doc.revision(&id, Property::Placement), doc.revision(&id, Property::Name)), (Some(1), Some(0)));
    let (revision, bytes, vector) = (doc.s.document_revision(), doc.s.snapshot().encoded_bytes().to_vec(), doc.s.revisions().to_vec());
    // The name is `fresh` again, so only the revision tells the old layer's rename from a current one.
    let stale = doc.rename_at(&id, "fresh", "edited", Some(1)).unwrap_err();
    assert_eq!(stale.error, SessionError::Provider("revision_conflict"));
    // The old delete's undo quotes placement revision 2.
    let stale = doc.invert(&deleted).unwrap_err();
    assert_eq!(stale.error, SessionError::Provider("revision_conflict"));
    assert_eq!(doc.s.document_revision(), revision);
    assert_eq!(doc.s.snapshot().encoded_bytes(), bytes.as_slice());
    assert_eq!(doc.s.revisions(), vector.as_slice());
}

/// Test 5. Save and reopen after many cycles: the reopened session's vector is chronicle's seed of the
/// document, and the session that saved holds no entry of a deleted layer.
#[test]
fn save_and_reopen_after_many_cycles_seeds_the_vector_from_the_document() {
    let mut doc = Doc::open(None);
    let seed = doc.s.revisions().len();
    for n in 0..12 {
        doc.cycle(&fresh(n));
    }
    assert_eq!(doc.s.retire_revisions(&nothing()), 12 * RASTER_ENTRIES);
    doc.rename(&identity("SLYR", LIVE), "live", "edited").unwrap();
    assert_eq!(doc.s.revisions().len(), seed);
    let dir = std::env::temp_dir().join(format!("hsk-studio-session-revision-retirement-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("cycles.handshake");
    doc.s.save_to(&path, &token()).unwrap_or_else(|f| panic!("save: {}", f.error.code()));
    let reopened = Session::open_path(&path, SessionConfig::new(actor_context()), SessionPorts::new(Box::new(Quiet)).with_resolver(Box::new(Granted)), &token());
    let reopened = reopened.unwrap_or_else(|f| panic!("reopen: {}", f.error.code()));
    assert_eq!(reopened.snapshot().document(), doc.s.snapshot().document());
    assert_eq!(reopened.revisions(), chronicle::seed_revisions(reopened.snapshot().document()).as_slice());
    assert_eq!(reopened.revisions().len(), seed);
    drop(reopened);
    drop(doc);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A commit authority that can lose one acknowledgement and be unreachable for lookups.
#[derive(Default)]
struct AuthorityState {
    lose_next: bool,
    unreachable: bool,
    sequence: u64,
    receipts: BTreeMap<String, CommitReceipt>,
}
#[derive(Clone, Default)]
struct Authority(Arc<Mutex<AuthorityState>>);
impl CommitPort for Authority {
    fn commit(&self, r: &CommitRequest<'_>) -> CommitOutcome {
        let mut s = self.0.lock().unwrap();
        s.sequence += 1;
        let receipt = CommitReceipt { revision: r.successor_revision, sequence: s.sequence, binding: r.binding.to_owned() };
        s.receipts.insert(r.key.as_str().to_owned(), receipt.clone());
        if std::mem::take(&mut s.lose_next) { CommitOutcome::Unknown } else { CommitOutcome::Committed(receipt) }
    }
    fn lookup(&self, key: &IdempotencyKey) -> Lookup {
        let s = self.0.lock().unwrap();
        if s.unreachable {
            return Lookup::Unknown;
        }
        s.receipts.get(key.as_str()).map_or(Lookup::Absent, |r| Lookup::Found(r.clone()))
    }
}

/// While a commit is pending (its outcome unknown) nothing is retired: the pending transaction holds
/// positions of the vector. After the reconcile adopts it, the retirement runs.
#[test]
fn nothing_is_retired_while_a_commit_is_pending() {
    let authority = Authority::default();
    let ports = SessionPorts::new(Box::new(Quiet)).with_resolver(Box::new(Granted)).with_commits(Box::new(authority.clone()));
    let mut doc = Doc::open_with(None, ports, true);
    let (id, live) = (fresh(0), identity("SLYR", LIVE));
    doc.cycle(&id);
    {
        let mut s = authority.0.lock().unwrap();
        (s.lose_next, s.unreachable) = (true, true);
    }
    let lost = doc.rename(&live, "live", "edited").unwrap_err();
    assert_eq!(lost.error, SessionError::OutcomeUnknown);
    assert_eq!(doc.s.pending().len(), 1);
    let vector = doc.s.revisions().to_vec();
    assert_eq!(doc.s.retire_revisions(&nothing()), 0, "a commit is pending");
    assert_eq!(doc.s.revisions(), vector.as_slice());
    authority.0.lock().unwrap().unreachable = false;
    let report = doc.s.reconcile(&token()).unwrap_or_else(|f| panic!("reconcile: {}", f.error.code()));
    assert_eq!((report.adopted, report.still_unknown), (1, 0));
    assert_eq!(doc.layer(&live).map(|l| l.name.as_str()), Some("edited"));
    assert_eq!(doc.revision(&live, Property::Name), Some(1), "the adopted commit advanced its own entry");
    assert_eq!(doc.s.retire_revisions(&nothing()), RASTER_ENTRIES);
    assert_eq!(doc.entries(&id), 0);
}
