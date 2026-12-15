//! Headless single-document session: open (package -> folio snapshot), submit a provider-proposed
//! chronicle transaction under revision checks (optionally keyed, granted, admitted and committed
//! through injected ports), save and export (package). One session owns one document, so edits
//! are serialized by `&mut self`; with a commit authority injected, the authority is canonical
//! and the session adopts a transaction locally only after the authority's receipt.
use crate::{
    admission::{Admission, JobGuard},
    composition_token::{self, COMPOSITION_TOKEN_ENTRY, COMPOSITION_TOKEN_STEP_PROVIDER, CompositionTokenStep},
    container_step::{self, CONTAINER_STEP_PROVIDER, ContainerStep},
    error::{AuthorityFault, Failed, ReportStatus, SessionError},
    ports::{
        Action, Clock, CommitOutcome, CommitPort, CommitReceipt, CommitRequest, Cost, GrantError,
        GrantPort, GrantToken, IdempotencyKey, JobPort, JobScope, Lookup, MonotonicClock,
    },
    registry::{ProposalRequest, ProviderRegistry},
    save_guard::{DiskFingerprint, Expect, GuardedFs, fingerprint_bytes, fingerprint_file, same_destination},
    source::{
        DOCUMENT_ENTRY_PREFIX, DOCUMENT_ENTRY_TOKENS, Handle, LazyAssets, SourceBox,
        document_entry, load_parts, require_tile_assets,
    },
    timeline::{self, TIMELINE_STEP_PROVIDER, TimelineStep},
    multicam::MULTICAM_ENTRY,
    multicam_step::{self, MULTICAM_STEP_PROVIDER, MulticamStep},
    sequence_records::{self, MEDIA_MARKERS_ENTRY, RemovedSequences, RoutingTakeover, SEQUENCE_PRESETS_ENTRY, SEQUENCE_SETTINGS_ENTRY, TRACK_DISPLAY_ENTRY},
    layout_records::{self, LAYOUT_RECORDS_ENTRY, LAYOUT_STEP_PROVIDER, LayoutStep},
    sequence_records_step::{self, LiveEntries, SEQUENCE_RECORDS_STEP_PROVIDER, SequenceRecordsStep, SequenceRecordsUndo},
};
use hsk_studio_accord::{ActorContext, CancellationToken, CommandContext, DomainId};
use hsk_studio_chronicle::{
    self as chronicle, Inverse, Property, RevisionEntry, RevisionUpdate, SourceResult,
};
use hsk_studio_folio::{
    self as folio, Resolver, Snapshot, StudioDocument, StudioMediaMarkerCommand, StudioMediaMarkerReport, StudioSequenceSettingsCommand,
    StudioSequenceSettingsReport, StudioTrackDisplayCommand, StudioTrackDisplayReport, Unresolved,
};
use hsk_studio_observe::{Budget as ObserveBudget, Observation, Observe, Outcome, SinkPort};
use hsk_studio_package::{
    Codec, Extras, ImportRef, Limits, LossNote, Manifest, PackageError, PackageReader,
    PreviewImage, PreviewRef, Quarantined, StreamSave, WriteOptions, WriteReceipt, read_package,
    save_atomic_streaming_with, sha256_hex_of, write_package_with,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::Cursor,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

/// Most preview images a host may supply at once.
pub const MAX_SUPPLIED_PREVIEWS: usize = 16;

/// What the idempotency table does when it holds `Budgets::max_receipts` receipts and a new key
/// arrives. A receipt is acknowledged once the caller holds it: a committed `submit_keyed`
/// result, a replay of the key, or `Session::acknowledge_receipt`. A pending receipt (outcome
/// unknown) and a committed receipt adopted by `reconcile` or `drain` that no result has handed
/// to the caller yet are unacknowledged. Test:
/// `receipt_table_is_bounded_and_evicts_only_acknowledged_receipts` and
/// `unacknowledged_and_pending_receipts_are_kept_and_a_full_table_refuses_typed`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReceiptPolicy {
    /// Refuse the new key with `receipts_full`; every held receipt stays.
    RefuseWhenFull,
    /// Evict the oldest acknowledged committed receipt to admit the new key, and report it
    /// (`Applied::receipts_evicted`, `ReceiptStats::evicted`). When none qualifies the new key
    /// is refused with `receipts_full`. Replaying an evicted key is not a replay: the session
    /// is at a later revision, so the retry is refused `stale_revision` and applies nothing.
    EvictAcknowledged,
}

/// Bounds for every operation: package container limits, chronicle (which carries folio) budgets
/// and the idempotency table. Cancellation is the accord `CancellationToken` passed to each call.
#[derive(Clone, Copy, Debug)]
pub struct Budgets {
    pub limits: Limits,
    pub chronicle: chronicle::Budget,
    /// Idempotency receipts (committed and pending) a session keeps at once; `receipt_policy`
    /// decides what happens to a new key when the table is full.
    pub max_receipts: usize,
    pub receipt_policy: ReceiptPolicy,
}

impl Default for Budgets {
    fn default() -> Self {
        Self {
            limits: Limits::default(),
            chronicle: chronicle::Budget::default(),
            max_receipts: 1024,
            receipt_policy: ReceiptPolicy::EvictAcknowledged,
        }
    }
}

impl Budgets {
    /// The folio budget used to open and validate documents.
    pub fn folio(&self) -> folio::Budget {
        self.chronicle.folio
    }

    fn valid(&self) -> bool {
        let l = &self.limits;
        let c = &self.chronicle;
        l.max_entries > 0
            && l.max_entry_bytes > 0
            && l.max_total_bytes > 0
            && l.max_manifest_bytes > 0
            && c.input_bytes > 0
            && c.reads > 0
            && c.writes > 0
            && c.value_bytes > 0
            && c.folio.input_bytes > 0
            && self.max_receipts > 0
    }
}

#[derive(Clone, Debug)]
pub struct SessionConfig {
    /// The principal operating this session (grants, binding and attribution of reports).
    pub actor: ActorContext,
    pub budgets: Budgets,
    /// Codec for asset blobs on save. `None` keeps what the opened package used.
    pub asset_codec: Option<Codec>,
    /// Lease epoch sent with every commit; the authority fences a session whose epoch is old.
    pub epoch: u64,
    /// How long a save waits for another save of the same destination before it refuses `save_busy`. The lock covers
    /// the compare, the rename and the reopen, so it grows with the size of the package: the default covers a package
    /// at the container limit on a slow disk.
    pub save_lock_wait: Duration,
}

impl SessionConfig {
    pub fn new(actor: ActorContext) -> Self {
        Self {
            actor,
            budgets: Budgets::default(),
            asset_codec: None,
            epoch: 0,
            save_lock_wait: Duration::from_secs(120),
        }
    }
}

/// Caller-owned collaborators. No global state: everything a session touches is in here.
pub struct SessionPorts {
    /// Receives exactly one terminal observation per operation.
    pub sink: Box<dyn SinkPort>,
    /// Decides which document references are available (defaults to nothing available).
    pub resolver: Box<dyn Resolver + Send + Sync>,
    /// Providers this session can submit to.
    pub providers: ProviderRegistry,
    /// Fresh grant check per operation. `None`: standalone use, everything is allowed.
    pub grants: Option<Box<dyn GrantPort>>,
    /// Canonical commit/receipt authority. `None`: the session is its own authority (standalone).
    pub commits: Option<Box<dyn CommitPort>>,
    /// Existing Job Runtime, reached through a port. `None`: only local admission applies.
    pub jobs: Option<Arc<dyn JobPort>>,
    /// Local bounded admission (slots and bytes); clone one handle to share a budget.
    pub admission: Admission,
    pub clock: Box<dyn Clock>,
}

impl SessionPorts {
    pub fn new(sink: Box<dyn SinkPort>) -> Self {
        Self {
            sink,
            resolver: Box::new(Unresolved),
            providers: ProviderRegistry::with_builtin(),
            grants: None,
            commits: None,
            jobs: None,
            admission: Admission::default(),
            clock: Box::new(MonotonicClock::new()),
        }
    }

    pub fn with_resolver(mut self, resolver: Box<dyn Resolver + Send + Sync>) -> Self {
        self.resolver = resolver;
        self
    }

    pub fn with_providers(mut self, providers: ProviderRegistry) -> Self {
        self.providers = providers;
        self
    }

    pub fn with_grants(mut self, grants: Box<dyn GrantPort>) -> Self {
        self.grants = Some(grants);
        self
    }

    pub fn with_commits(mut self, commits: Box<dyn CommitPort>) -> Self {
        self.commits = Some(commits);
        self
    }

    pub fn with_jobs(mut self, jobs: Arc<dyn JobPort>) -> Self {
        self.jobs = Some(jobs);
        self
    }

    pub fn with_admission(mut self, admission: Admission) -> Self {
        self.admission = admission;
        self
    }

    pub fn with_clock(mut self, clock: Box<dyn Clock>) -> Self {
        self.clock = clock;
        self
    }
}

/// Result of a committed (or no-change) submit.
#[derive(Clone, Debug)]
pub struct Applied {
    pub provider: String,
    pub command_id: String,
    /// The provider-side correlation id carried by the transaction.
    pub correlation_id: u64,
    pub actor: chronicle::Actor,
    pub previous_revision: u64,
    pub revision: u64,
    /// False when the transaction wrote values the document already held (revision unchanged).
    pub changed: bool,
    pub revision_updates: Vec<RevisionUpdate>,
    /// Transaction that restores the previous values; submit it like any other.
    pub inverse: Option<Inverse>,
    /// For a [`Session::submit_timeline`] step: the step that restores the previous sequence
    /// value (undo); the caller sets a fresh `command_id`/`correlation_id` and submits it with
    /// [`Session::submit_timeline`]. `None` for provider submits and no-change steps.
    pub timeline_inverse: Option<TimelineStep>,
    /// For a [`Session::submit_multicam`] step: the step that restores the previous sequences and
    /// multicam records (undo; its own inverse is the redo). `None` otherwise and for no-change.
    pub multicam_inverse: Option<MulticamStep>,
    /// For a [`Session::submit_sequence_records`] step or a [`Session::submit_sequence_command_as`]
    /// command: the step that restores the previous sequences and records (undo; its own inverse is
    /// the redo). `None` otherwise and for no-change, and when [`Applied::sequence_records_undo`] says
    /// no undo exists.
    pub sequence_records_inverse: Option<SequenceRecordsStep>,
    /// For a changed sequence-records step or command: what that inverse restores, so a host can tell
    /// an undo that exists from one that cannot. `None` otherwise and for no-change.
    pub sequence_records_undo: Option<SequenceRecordsUndo>,
    /// For a sequence command: Folio's report (codes and counters only), for the host; `presets`
    /// counts the stored presets. `None` otherwise.
    pub sequence_settings_report: Option<StudioSequenceSettingsReport>,
    /// For a track display command: Folio's report (codes and counters only), for the host. `None`
    /// otherwise.
    pub track_display_report: Option<StudioTrackDisplayReport>,
    /// For a [`Session::submit_composition_token`] step: the step that restores the previous record
    /// (undo; its own inverse is the redo). `None` otherwise and for no-change.
    pub composition_token_inverse: Option<CompositionTokenStep>,
    /// For a [`Session::submit_composition_token`] step: the diff of the operation (from-token, to-token,
    /// the stories it affects). `None` otherwise and for no-change.
    pub composition_upgrade: Option<folio::StudioCompositionUpgrade>,
    /// For a media marker command: Folio's report (codes and counters only), for the host. `None`
    /// otherwise.
    pub media_marker_report: Option<StudioMediaMarkerReport>,
    /// For a [`Session::submit_layout_as`] step: the step that restores the previous document and
    /// layout records (undo; its own inverse is the redo). `None` otherwise and for no-change.
    pub layout_inverse: Option<LayoutStep>,
    /// Sequences this step gives an id a stored audio routing names (module `sequence_records`). Empty
    /// for everything else.
    pub routing_takeovers: Vec<RoutingTakeover>,
    /// The authority's canonical receipt (`None` for no-change or a standalone session).
    pub commit: Option<CommitReceipt>,
    /// True when this is the stored receipt of an earlier identical request: nothing was
    /// recomputed or re-applied.
    pub replayed: bool,
    /// The token was canceled while the commit was already happening: the edit stands.
    pub cancel_too_late: bool,
    /// Acknowledged receipts evicted from the idempotency table to admit this submit's key
    /// (`ReceiptPolicy::EvictAcknowledged`); zero for a replay.
    pub receipts_evicted: u32,
    pub report: ReportStatus,
}

/// A snapshot of the idempotency table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReceiptStats {
    /// Receipts held now (committed and pending); at most `capacity` (test
    /// `receipt_table_is_bounded_and_evicts_only_acknowledged_receipts`).
    pub held: usize,
    pub capacity: usize,
    /// Pending receipts (commit outcome unknown or diverged).
    pub pending: usize,
    /// Committed receipts the caller has not been handed yet (adopted by `reconcile`/`drain`).
    pub unacknowledged: usize,
    /// Acknowledged receipts evicted since open.
    pub evicted: u64,
}

/// How a pending commit disagrees with the authority's receipt for its key.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Disagreement {
    /// The receipt's binding is not the binding of the request this session sent.
    pub binding: bool,
    /// The receipt names another revision than the pending transaction's successor.
    pub revision: bool,
    /// The session's document is no longer at the pending transaction's base revision.
    pub base: bool,
}

impl Disagreement {
    pub const fn any(self) -> bool {
        self.binding || self.revision || self.base
    }
}

/// The operator's decision for a diverged pending commit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Divergence {
    /// The pending transaction was dropped; the session's document is unchanged and may now be
    /// behind the authority (the next commit then answers `stale_revision`).
    Discarded,
    /// The session's document was replaced by the authority's document at the receipt revision.
    Resynced,
}

/// Outcome of [`Session::discard_diverged`] / [`Session::resync_diverged`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DivergenceReport {
    pub key: String,
    pub resolution: Divergence,
    pub revision_before: u64,
    pub revision_after: u64,
    /// The revision the dropped pending transaction would have produced.
    pub draft_revision: u64,
    /// The authority's receipt that disagreed.
    pub authority: CommitReceipt,
    pub disagreement: Disagreement,
    /// Sequences the authority's document gives an id a stored audio routing names (module
    /// `sequence_records`). Empty for a discard.
    pub routing_takeovers: Vec<RoutingTakeover>,
    pub report: ReportStatus,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveReceipt {
    pub revision: u64,
    pub entries: u32,
    pub bytes_written: u64,
    /// Unknown package entries re-emitted verbatim.
    pub quarantined_preserved: usize,
    /// Typed import entries re-emitted verbatim (counted apart from `quarantined_preserved`).
    pub imports_preserved: usize,
    /// Preview entries written (only previews that describe the revision being written).
    pub previews_preserved: usize,
    /// Preview images held or declared but not written: they described another revision, were
    /// replaced by host-supplied ones, or could not be read within bounds.
    pub previews_dropped: usize,
    pub report: ReportStatus,
}

/// Outcome of [`Session::set_previews`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewReceipt {
    pub revision: u64,
    pub accepted: usize,
    pub bytes: u64,
    pub report: ReportStatus,
}

/// In-memory package of the current revision, re-read and verified before it is returned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checkpoint {
    pub revision: u64,
    pub bytes: Vec<u8>,
    pub sha256_hex: String,
    pub entries: u32,
    pub quarantined_preserved: usize,
    /// Typed import entries re-emitted verbatim (counted apart from `quarantined_preserved`).
    pub imports_preserved: usize,
    pub previews_preserved: usize,
    pub previews_dropped: usize,
    pub report: ReportStatus,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReconcileReport {
    /// Pending commits the authority had durably committed; adopted locally exactly once.
    pub adopted: u32,
    /// Pending commits the authority never saw; the caller may retry them safely.
    pub cleared: u32,
    /// Authority unreachable: still pending.
    pub still_unknown: u32,
    /// Authority receipt disagrees with the pending transaction: still pending, needs a human
    /// (`discard_diverged` or `resync_diverged`); not resolved automatically (test
    /// `diverged_pending_commit_is_resolved_only_by_the_operator_discard_or_resync`).
    pub diverged: u32,
    /// Keys counted in `diverged`.
    pub diverged_keys: Vec<String>,
    pub report: ReportStatus,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DrainReport {
    pub adopted: u32,
    pub cleared: u32,
    /// Keys of unresolved pending commits, reported rather than dropped.
    pub abandoned: Vec<String>,
    pub elapsed_ms: u64,
    pub deadline_met: bool,
    pub report: ReportStatus,
}

enum EntryState {
    Committed(Box<Applied>),
    Pending(Box<PendingCommit>),
}

struct Entry {
    binding: String,
    state: EntryState,
    /// Insertion order: eviction takes the oldest acknowledged receipt first.
    seq: u64,
    /// The caller holds this receipt (see `ReceiptPolicy`); only acknowledged receipts evict.
    acknowledged: bool,
}

struct PendingCommit {
    base_revision: u64,
    successor: Snapshot,
    slots: Vec<Slot>,
    draft: Applied,
    /// Set when the authority's receipt for this key disagreed (only an operator command clears it; same test).
    diverged: Option<(CommitReceipt, Disagreement)>,
    /// The document entries the commit stores with the successor (multicam and sequence-records steps).
    entry: EntryWrite,
}

/// Document-entry writes that travel with a successor, by token (`None` body = remove the entry; an
/// empty list = no entry change): published together with the document, never alone.
type EntryWrite = Vec<(&'static str, Option<Vec<u8>>)>;

/// The step a submit carries besides a provider proposal.
#[derive(Clone, Copy)]
enum Step<'a> {
    Timeline(&'a TimelineStep),
    Multicam(&'a MulticamStep),
    SequenceRecords(&'a SequenceRecordsStep),
    SequenceCommand(&'a CommandContext, &'a StudioSequenceSettingsCommand),
    TrackDisplayCommand(&'a CommandContext, &'a StudioTrackDisplayCommand),
    CompositionToken(&'a CompositionTokenStep),
    MediaMarkerCommand(&'a CommandContext, &'a StudioMediaMarkerCommand),
    Containers(&'a ContainerStep),
    Layout(&'a LayoutStep),
}

enum Resolution {
    Adopted,
    Cleared,
    StillUnknown,
    Diverged,
}

/// Counts of `resolve_all`.
#[derive(Default)]
struct Tally {
    adopted: u32,
    cleared: u32,
    unknown: u32,
    diverged: u32,
}

impl Tally {
    fn bump(counter: &mut u32) {
        *counter = counter.saturating_add(1);
    }
}

struct Proposed {
    applied: Applied,
    successor: Option<Snapshot>,
    slots: Vec<Slot>,
    entry: EntryWrite,
}

/// A revision update of a proposal: an existing vector entry advanced, or a new entry (the
/// placement of a layer created by the transaction).
#[derive(Clone)]
enum Slot {
    Existing(usize, u64),
    New(RevisionEntry),
}

struct Built {
    bytes: Vec<u8>,
    receipt: WriteReceipt,
    previews_written: usize,
    previews_dropped: usize,
}

pub struct Session {
    config: SessionConfig,
    ports: SessionPorts,
    resource: DomainId,
    snapshot: Snapshot,
    revisions: Vec<RevisionEntry>,
    /// The package the session was opened from (or last saved to), read on demand: asset and
    /// preview bodies are not held between operations (test
    /// `lazy_source_holds_no_assets_and_save_streams_them_on_demand`).
    source: Mutex<PackageReader<Handle>>,
    /// A second cursor over the same stream as `source`, forked to stream raw asset ranges.
    raw: Handle,
    source_bytes: Arc<AtomicU64>,
    quarantined: Vec<Quarantined>,
    loss: Vec<LossNote>,
    /// Typed import entries carried verbatim inside `quarantined` (no loss note).
    imports: Vec<ImportRef>,
    /// Previews declared by `source` (bodies stay in the source until written).
    preview_refs: Vec<PreviewRef>,
    /// The document revision the previews in `source` describe.
    preview_revision: u64,
    /// Host-supplied previews and the revision they were rendered for.
    supplied_previews: Option<(u64, Vec<PreviewImage>)>,
    asset_codec: Codec,
    origin: Option<PathBuf>,
    /// What `origin` held when this session read or last wrote it (module `save_guard`).
    origin_disk: Option<DiskFingerprint>,
    saved_revision: Option<u64>,
    /// A document entry (`set_document_entry`) changed since the last save.
    entries_changed: bool,
    receipts: BTreeMap<String, Entry>,
    receipt_seq: u64,
    receipts_evicted: u64,
    closed: bool,
    operations: u64,
    last_report: ReportStatus,
    /// Tile bodies staged by [`Session::stage_tile`] (pixel edits), by sha256 hex. Written by save
    /// and checkpoint when the document references them; kept across saves so an undo or redo
    /// that brings a tile back still finds its bytes. Bounded by [`MAX_STAGED_BYTES`].
    staged: BTreeMap<String, Vec<u8>>,
    staged_bytes: u64,
    /// What this session removed (module `sequence_records`, takeovers).
    removed: RemovedSequences,
}

/// Largest total of staged tile bytes one session holds (`stage_tile` refuses beyond it with
/// `total_too_large`).
pub const MAX_STAGED_BYTES: u64 = 1 << 30;

/// Every asset digest a document and its typed import records reference: raster tiles, layer mask
/// coverage, smart-filter entry and stack masks, records image assets (the package's
/// [`hsk_studio_package::referenced_assets`], the same set its writers write).
fn referenced_digests(
    document: &StudioDocument,
    held: &[Quarantined],
) -> Result<Vec<String>, PackageError> {
    Ok(hsk_studio_package::referenced_assets(document, held)?
        .into_keys()
        .collect())
}

const _: fn() = || {
    fn assert_send<T: Send>() {}
    assert_send::<Session>();
};

fn emit_report(
    sink: &mut dyn SinkPort,
    correlation_id: u64,
    revision: u64,
    resource: Option<&DomainId>,
    actor: &ActorContext,
    outcome: Outcome,
) -> ReportStatus {
    let Some(resource) = resource else {
        return ReportStatus::Unaddressed;
    };
    let budget = match ObserveBudget::new(0, 0) {
        Ok(budget) => budget,
        Err(error) => return ReportStatus::Undelivered(error),
    };
    let mut observe = Observe::new(
        correlation_id,
        revision,
        resource.clone(),
        actor.clone(),
        budget,
    );
    // A fresh token on purpose: the operation decided its own terminal outcome, and a cancel
    // raised afterwards must not recast an already committed edit as canceled.
    let fresh = CancellationToken::default();
    match observe.emit(
        Observation {
            correlation_id,
            revision,
            outcome,
            progress: None,
            private_project_text: None,
        },
        &fresh,
        sink,
    ) {
        Ok(receipt) => ReportStatus::Delivered(receipt),
        Err(error) => ReportStatus::Undelivered(error),
    }
}

/// True when `successor` is `base` plus new values at exactly the declared `updates` addresses
/// (and the successor's revision). A provider may have prepared its transaction from some other
/// copy of the document; nothing else it changed may ride along unrevisioned. Which properties
/// exist and how to neutralise them is chronicle's (`mask_property`, `seed_revisions`); this
/// crate keeps no copy of that table. Test: `session_consumes_the_chronicle_addressability_table`.
fn derives_from(
    base: &StudioDocument,
    successor: &StudioDocument,
    updates: &[RevisionUpdate],
) -> bool {
    let mut expected = base.clone();
    let mut actual = successor.clone();
    expected.revision = actual.revision;
    updates.iter().all(|u| {
        chronicle::mask_property(&mut expected, &u.address)
            && chronicle::mask_property(&mut actual, &u.address)
    }) && expected == actual
}

fn inherited_codec(manifest: &Manifest) -> Codec {
    let mut codec = Codec::Raw;
    for entry in &manifest.entries {
        match entry.codec {
            Codec::ShuffleZstd => return Codec::ShuffleZstd,
            Codec::Zstd => codec = Codec::Zstd,
            Codec::Raw => {}
        }
    }
    codec
}

impl Session {
    /// Opens a package file. The file stays open as the lazy source: its structure and every
    /// entry checksum are verified in bounded chunks, but asset and preview bodies are not kept.
    /// A second read pass of the verified file, through the same handle, remembers its length and
    /// content digest for the compare at the next save (module `save_guard`).
    pub fn open_path(
        path: &Path,
        config: SessionConfig,
        ports: SessionPorts,
        cancel: &CancellationToken,
    ) -> Result<Session, Failed> {
        let io_failed = |error: std::io::Error| Failed {
            error: SessionError::Io(error.kind()),
            report: ReportStatus::Unaddressed,
        };
        let file = File::open(path).map_err(io_failed)?;
        let print_from = file.try_clone().map_err(io_failed)?;
        Self::open_stream(
            Box::new(file),
            Some((path.to_path_buf(), print_from)),
            config,
            ports,
            cancel,
        )
    }

    /// Opens a package held in memory (no origin path, so `save_to` is the only way to save).
    /// The session keeps its own copy of `bytes` until a save replaces the source.
    pub fn open_bytes(
        bytes: &[u8],
        config: SessionConfig,
        ports: SessionPorts,
        cancel: &CancellationToken,
    ) -> Result<Session, Failed> {
        Self::open_stream(
            Box::new(Cursor::new(bytes.to_vec())),
            None,
            config,
            ports,
            cancel,
        )
    }

    /// A new document (lane SMB-DOC-NEW-1, STU-SHL-023 `studio.document.new`): validates `document`,
    /// writes it as a package holding the current composition token ([`crate::new_document_composition_entry`],
    /// STU-TYP-130) and opens that through [`Session::open_bytes`], so a new document and a reopened one
    /// are the same thing. The caller mints every id. It has no origin and is dirty until first saved.
    /// Refusals open nothing: Folio's validation as `folio_rejected` / `budget_exceeded`, `canceled`.
    pub fn create_new(
        document: StudioDocument,
        config: SessionConfig,
        ports: SessionPorts,
        cancel: &CancellationToken,
    ) -> Result<Session, Failed> {
        let unaddressed = |error: SessionError| Failed { error, report: ReportStatus::Unaddressed };
        let snapshot = folio::validate_document(document, config.budgets.folio(), cancel, &*ports.resolver).map_err(|d| {
            unaddressed(match d.code {
                folio::Code::Canceled => SessionError::Canceled,
                folio::Code::BudgetExceeded => SessionError::Provider("budget_exceeded"),
                _ => SessionError::Provider("folio_rejected"),
            })
        })?;
        let token = crate::new_document_composition_entry(&snapshot.document().document_id).map_err(unaddressed)?;
        let mut package = Vec::new();
        write_package_with(
            &snapshot,
            &hsk_studio_package::MemoryAssetSource::new(),
            &Extras { quarantined: std::slice::from_ref(&token), previews: &[] },
            &WriteOptions::default(),
            &config.budgets.limits,
            cancel,
            &mut package,
        )
        .map_err(|e| unaddressed(SessionError::from_package(e)))?;
        let mut session = Self::open_bytes(&package, config, ports, cancel)?;
        session.saved_revision = None;
        Ok(session)
    }

    fn open_stream(
        source: SourceBox,
        origin: Option<(PathBuf, File)>,
        config: SessionConfig,
        mut ports: SessionPorts,
        cancel: &CancellationToken,
    ) -> Result<Session, Failed> {
        let unaddressed = |error: SessionError| Failed {
            error,
            report: ReportStatus::Unaddressed,
        };
        if !config.budgets.valid() {
            return Err(unaddressed(SessionError::InvalidBudget));
        }
        let source_bytes = Arc::new(AtomicU64::new(0));
        let (for_reader, mut raw) = Handle::pair(source, Arc::clone(&source_bytes));
        let reader = PackageReader::open(for_reader, &config.budgets.limits, cancel)
            .map_err(|e| unaddressed(SessionError::from_package(e)))?;
        let manifest_revision = reader.manifest().revision;
        let resource = DomainId::parse(&reader.manifest().document_id).ok();
        let inherited = inherited_codec(reader.manifest());
        let correlation = 1;
        // Linked placed sources are health-checked next to the opened file (exists, hash
        // matches; lane SMB-PACKAGE-COMPLETENESS-2); bytes opened without a path have no
        // directory to check against and keep the caller's resolver answer.
        let (origin, print_from) = origin.unzip();
        let linked = origin
            .as_deref()
            .and_then(|p| p.parent())
            .map(|dir| hsk_studio_package::LinkedFileResolver::new(&*ports.resolver, dir));
        let resolver: &dyn Resolver = match &linked {
            Some(l) => l,
            None => &*ports.resolver,
        };
        let result = load_parts(
            reader.manifest(),
            reader.entries(),
            &mut raw,
            &config.budgets.limits,
            config.budgets.folio(),
            resolver,
            cancel,
        )
        .and_then(|mut parts| {
            let resource = DomainId::parse(&parts.snapshot.document().document_id)
                .map_err(|_| SessionError::ReadOnlyDocument)?;
            // An invalid sequence entry does not refuse the open: it is noted, kept and refused on
            // read (module `sequence_records`).
            for note in sequence_records::invalid_entry_notes(
                &parts.quarantined,
                parts.snapshot.document(),
                config.budgets.folio(),
                cancel,
            )? {
                if !parts.loss.iter().any(|held| held.name == note.name) {
                    parts.loss.push(note);
                }
            }
            // After the verification pass, so a file the reader refuses is never read to its end here.
            let origin_disk = print_from.map(|mut file| fingerprint_file(&mut file, cancel)).transpose()?;
            Ok((resource, parts, origin_disk))
        });
        drop(linked);
        match result {
            Ok((resource, parts, origin_disk)) => {
                let revision = parts.snapshot.document().revision;
                let report = emit_report(
                    &mut *ports.sink,
                    correlation,
                    revision,
                    Some(&resource),
                    &config.actor,
                    Outcome::Success,
                );
                Ok(Session {
                    asset_codec: config.asset_codec.unwrap_or(inherited),
                    config,
                    ports,
                    resource,
                    revisions: chronicle::seed_revisions(parts.snapshot.document()),
                    snapshot: parts.snapshot,
                    preview_refs: reader.previews(),
                    source: Mutex::new(reader),
                    raw,
                    source_bytes,
                    quarantined: parts.quarantined,
                    loss: parts.loss,
                    imports: parts.imports,
                    preview_revision: revision,
                    supplied_previews: None,
                    origin,
                    origin_disk,
                    saved_revision: Some(revision),
                    entries_changed: false,
                    receipts: BTreeMap::new(),
                    receipt_seq: 0,
                    receipts_evicted: 0,
                    closed: false,
                    operations: 1,
                    last_report: report,
                    staged: BTreeMap::new(),
                    staged_bytes: 0,
                    removed: RemovedSequences::default(),
                })
            }
            Err(error) => {
                let report = emit_report(
                    &mut *ports.sink,
                    correlation,
                    manifest_revision,
                    resource.as_ref(),
                    &config.actor,
                    error.outcome(),
                );
                Err(Failed { error, report })
            }
        }
    }

    // ----- submit ------------------------------------------------------------------------

    /// Submits `params` to the registered provider `provider` against the document revision the
    /// caller last observed. Nothing is published unless the provider's transaction is computed
    /// on the session's current revision, advances it by exactly one and follows the session's
    /// property revision vector; any refusal leaves the session untouched. Without a commit
    /// authority the session commits locally; with one, use [`Session::submit_keyed`].
    pub fn submit(
        &mut self,
        provider: &str,
        params: &[u8],
        expected_revision: u64,
        cancel: &CancellationToken,
    ) -> Result<Applied, Failed> {
        let result = self.submit_inner(None, provider, params, expected_revision, cancel, None);
        self.settle(result, |applied, report| applied.report = report)
    }

    /// As [`Session::submit`] for the command `context` (R48 F-R48-6, additive): the operation's one
    /// Observe report frame carries the command's correlation (`context.correlation()`) instead of the
    /// session's operation counter, so the frame and the caller's op record name the same command.
    /// Everything else (checks, commit, refusals, the counter itself) is [`Session::submit`]'s.
    pub fn submit_as(
        &mut self,
        context: &CommandContext,
        provider: &str,
        params: &[u8],
        expected_revision: u64,
        cancel: &CancellationToken,
    ) -> Result<Applied, Failed> {
        let result = self.submit_inner(None, provider, params, expected_revision, cancel, None);
        self.settle_correlated(result, context, |applied, report| applied.report = report)
    }

    /// As [`Session::submit`], idempotent under `key`: an identical retry (same principal,
    /// resource, action, provider, payload hash and expected revision) returns the stored
    /// receipt after a fresh grant check and applies nothing; the same key with anything else
    /// changed is `idempotency_conflict`. With a commit authority, an unknown outcome is kept
    /// pending and resolved by lookup, not by blind re-application (test
    /// `lost_acknowledgement_is_reconciled_and_applied_exactly_once`).
    pub fn submit_keyed(
        &mut self,
        key: &IdempotencyKey,
        provider: &str,
        params: &[u8],
        expected_revision: u64,
        cancel: &CancellationToken,
    ) -> Result<Applied, Failed> {
        let result =
            self.submit_inner(Some(key), provider, params, expected_revision, cancel, None);
        self.settle(result, |applied, report| applied.report = report)
    }

    /// Submits one timeline step (module `timeline`): the sequence value `step.expect` becomes
    /// `step.write` at `expected_revision + 1`, through the same grant, admission, commit and
    /// publish path as [`Session::submit`]. The returned [`Applied::timeline_inverse`] is the undo
    /// (and the undo's inverse the redo). Refusals change nothing: `value_conflict` (the sequence
    /// is not `expect`), `invalid_target` (no such sequence), `invalid_input` (sequence ids
    /// disagree), `invalid_command`, `folio_rejected` / `budget_exceeded` (the result is not a
    /// valid document, or a valid held `sequence_settings` entry would no longer validate against it,
    /// as a frame rate the entry does not declare), `stale_revision`. Test
    /// `timeline_step_round_trips_and_undoes_as_one_step`; the settings entry, tests/sequence_records_commit.rs.
    pub fn submit_timeline(
        &mut self,
        step: &TimelineStep,
        expected_revision: u64,
        cancel: &CancellationToken,
    ) -> Result<Applied, Failed> {
        let result = step.binding_bytes().and_then(|params| {
            self.submit_inner(
                None,
                TIMELINE_STEP_PROVIDER,
                &params,
                expected_revision,
                cancel,
                Some(Step::Timeline(step)),
            )
        });
        self.settle(result, |applied, report| applied.report = report)
    }

    /// As [`Session::submit_timeline`] for the command `context`: its report frame carries the
    /// command's correlation (see [`Session::submit_as`]).
    pub fn submit_timeline_as(
        &mut self,
        context: &CommandContext,
        step: &TimelineStep,
        expected_revision: u64,
        cancel: &CancellationToken,
    ) -> Result<Applied, Failed> {
        let result = step.binding_bytes().and_then(|params| {
            self.submit_inner(
                None,
                TIMELINE_STEP_PROVIDER,
                &params,
                expected_revision,
                cancel,
                Some(Step::Timeline(step)),
            )
        });
        self.settle_correlated(result, context, |applied, report| applied.report = report)
    }

    /// As [`Session::submit_timeline`], idempotent under `key` (see [`Session::submit_keyed`]).
    pub fn submit_timeline_keyed(
        &mut self,
        key: &IdempotencyKey,
        step: &TimelineStep,
        expected_revision: u64,
        cancel: &CancellationToken,
    ) -> Result<Applied, Failed> {
        let result = step.binding_bytes().and_then(|params| {
            self.submit_inner(
                Some(key),
                TIMELINE_STEP_PROVIDER,
                &params,
                expected_revision,
                cancel,
                Some(Step::Timeline(step)),
            )
        });
        self.settle(result, |applied, report| applied.report = report)
    }

    /// Submits one multicam step (module `multicam_step`): every sequence edit and the `multicam`
    /// record entry change together at `expected_revision + 1`, through the same grant, admission,
    /// commit and publish path as [`Session::submit`]. The returned [`Applied::multicam_inverse`]
    /// is the undo (and the undo's inverse the redo). Refusals change neither the document nor the
    /// entry: `value_conflict` (a quoted sequence or the quoted records are not the live ones, or a
    /// created id exists), `invalid_target`, `invalid_input`, `invalid_command`, `folio_rejected` /
    /// `budget_exceeded` (the document or the records would not validate), `total_too_large`,
    /// `stale_revision`. Removing a sequence that a valid held `sequence_settings` entry names is
    /// refused `folio_rejected` too (tests/sequence_records_commit.rs). Tests in tests/multicam_commit.rs.
    pub fn submit_multicam(
        &mut self,
        step: &MulticamStep,
        expected_revision: u64,
        cancel: &CancellationToken,
    ) -> Result<Applied, Failed> {
        let result = step.binding_bytes().and_then(|params| {
            self.submit_inner(None, MULTICAM_STEP_PROVIDER, &params, expected_revision, cancel, Some(Step::Multicam(step)))
        });
        self.settle(result, |applied, report| applied.report = report)
    }

    /// As [`Session::submit_multicam`] for the command `context`: its report frame carries the
    /// command's correlation (see [`Session::submit_as`]).
    pub fn submit_multicam_as(
        &mut self,
        context: &CommandContext,
        step: &MulticamStep,
        expected_revision: u64,
        cancel: &CancellationToken,
    ) -> Result<Applied, Failed> {
        let result = step.binding_bytes().and_then(|params| {
            self.submit_inner(None, MULTICAM_STEP_PROVIDER, &params, expected_revision, cancel, Some(Step::Multicam(step)))
        });
        self.settle_correlated(result, context, |applied, report| applied.report = report)
    }

    /// As [`Session::submit_multicam`], idempotent under `key` (see [`Session::submit_keyed`]).
    pub fn submit_multicam_keyed(
        &mut self,
        key: &IdempotencyKey,
        step: &MulticamStep,
        expected_revision: u64,
        cancel: &CancellationToken,
    ) -> Result<Applied, Failed> {
        let result = step.binding_bytes().and_then(|params| {
            self.submit_inner(Some(key), MULTICAM_STEP_PROVIDER, &params, expected_revision, cancel, Some(Step::Multicam(step)))
        });
        self.settle(result, |applied, report| applied.report = report)
    }

    /// Submits one sequence-records step (module `sequence_records_step`): every sequence edit and
    /// the record entries change together at `expected_revision + 1`, through the same grant,
    /// admission, commit and publish path as [`Session::submit`]. The returned
    /// [`Applied::sequence_records_inverse`] is the undo (and the undo's inverse the redo). A step also
    /// carries the `track_display` and `media_markers` entries the same way (tests/track_display.rs,
    /// tests/media_markers.rs). Refusals
    /// change neither the document nor an entry: `value_conflict` (a quoted sequence or record set is
    /// not the live one, a held entry that does not parse or is repeated included, or a created id
    /// exists), `invalid_target`, `invalid_input`, `invalid_command`, `folio_rejected` /
    /// `budget_exceeded` (the document or a record set the step writes or keeps would not validate,
    /// including a removed sequence its settings entry still names, and a document marker taking an id
    /// a valid `media_markers` entry holds), `total_too_large`,
    /// `stale_revision`. A step that does not name an invalid entry leaves its bytes alone; one that
    /// quotes it and writes valid records replaces it. Tests in tests/sequence_records_commit.rs.
    pub fn submit_sequence_records(
        &mut self,
        step: &SequenceRecordsStep,
        expected_revision: u64,
        cancel: &CancellationToken,
    ) -> Result<Applied, Failed> {
        let result = step.binding_bytes().and_then(|params| {
            self.submit_inner(None, SEQUENCE_RECORDS_STEP_PROVIDER, &params, expected_revision, cancel, Some(Step::SequenceRecords(step)))
        });
        self.settle(result, |applied, report| applied.report = report)
    }

    /// As [`Session::submit_sequence_records`] for the command `context`: its report frame carries the
    /// command's correlation, and a context that does not fit the step is refused first
    /// (`actor_mismatch`, `command_mismatch`, `stale_revision`).
    pub fn submit_sequence_records_as(
        &mut self,
        context: &CommandContext,
        step: &SequenceRecordsStep,
        expected_revision: u64,
        cancel: &CancellationToken,
    ) -> Result<Applied, Failed> {
        let result = self.check_command_context(context, &step.command_id, expected_revision).and_then(|()| step.binding_bytes()).and_then(|params| {
            self.submit_inner(None, SEQUENCE_RECORDS_STEP_PROVIDER, &params, expected_revision, cancel, Some(Step::SequenceRecords(step)))
        });
        self.settle_correlated(result, context, |applied, report| applied.report = report)
    }

    /// As [`Session::submit_sequence_records`], idempotent under `key` (see [`Session::submit_keyed`]).
    pub fn submit_sequence_records_keyed(
        &mut self,
        key: &IdempotencyKey,
        step: &SequenceRecordsStep,
        expected_revision: u64,
        cancel: &CancellationToken,
    ) -> Result<Applied, Failed> {
        let result = step.binding_bytes().and_then(|params| {
            self.submit_inner(Some(key), SEQUENCE_RECORDS_STEP_PROVIDER, &params, expected_revision, cancel, Some(Step::SequenceRecords(step)))
        });
        self.settle(result, |applied, report| applied.report = report)
    }

    /// Runs one Folio sequence command (`sequence.preset.save_from_sequence`, `sequence.preset.apply`,
    /// `sequence.editing_mode.set`) under the caller's `context`, committed as one
    /// [`SequenceRecordsStep`] (one revision, one receipt, one inverse). The one report frame carries
    /// the context's correlation. Refusals change nothing: the checks of
    /// [`Session::submit_sequence_records_as`], `folio_rejected` / `budget_exceeded` when an entry the
    /// command reads is invalid (all three read the settings; `save` and `apply` read the presets),
    /// then Folio's codes (`command_missing`,
    /// `sequence_missing`, `settings_missing`, `preset_missing`, `duplicate_preset`,
    /// `invalid_preset_id`, `invalid_name`, `invalid_category`, `mode_unknown`, `mode_violation`,
    /// `invalid_input`, `budget_exceeded`). With a commit authority use
    /// [`Session::submit_sequence_command_keyed_as`].
    pub fn submit_sequence_command_as(
        &mut self,
        context: &CommandContext,
        command: &StudioSequenceSettingsCommand,
        expected_revision: u64,
        cancel: &CancellationToken,
    ) -> Result<Applied, Failed> {
        let result = self.sequence_command(None, context, command, expected_revision, cancel);
        self.settle_correlated(result, context, |applied, report| applied.report = report)
    }

    /// As [`Session::submit_sequence_command_as`], idempotent under `key`: an identical retry returns
    /// the stored receipt (see [`Session::submit_keyed`]).
    pub fn submit_sequence_command_keyed_as(
        &mut self,
        key: &IdempotencyKey,
        context: &CommandContext,
        command: &StudioSequenceSettingsCommand,
        expected_revision: u64,
        cancel: &CancellationToken,
    ) -> Result<Applied, Failed> {
        let result = self.sequence_command(Some(key), context, command, expected_revision, cancel);
        self.settle_correlated(result, context, |applied, report| applied.report = report)
    }

    fn sequence_command(
        &mut self,
        key: Option<&IdempotencyKey>,
        context: &CommandContext,
        command: &StudioSequenceSettingsCommand,
        expected_revision: u64,
        cancel: &CancellationToken,
    ) -> Result<Applied, SessionError> {
        self.check_command_context(context, command.command_id(), expected_revision)?;
        let params = sequence_records_step::command_binding_bytes(context, command)?;
        self.submit_inner(key, SEQUENCE_RECORDS_STEP_PROVIDER, &params, expected_revision, cancel, Some(Step::SequenceCommand(context, command)))
    }

    /// Runs one Folio track display command (`hsk_studio_folio::TRACK_DISPLAY_COMMAND_IDS`) under the
    /// caller's `context`, committed as one [`SequenceRecordsStep`] (one revision, one receipt, one
    /// inverse). The one report frame carries the context's correlation;
    /// [`Applied::track_display_report`] carries Folio's codes and counters. A command that changes
    /// nothing is no revision. Refusals change nothing: the checks of
    /// [`Session::submit_sequence_records_as`], `folio_rejected` / `budget_exceeded` when the entry is
    /// invalid, then Folio's codes (`command_missing`, `sequence_missing`, `preset_missing`,
    /// `duplicate_preset`, `invalid_preset_id`, `invalid_name`, `invalid_height`, `invalid_input`,
    /// `budget_exceeded`). With a commit authority use
    /// [`Session::submit_track_display_command_keyed_as`].
    pub fn submit_track_display_command_as(
        &mut self,
        context: &CommandContext,
        command: &StudioTrackDisplayCommand,
        expected_revision: u64,
        cancel: &CancellationToken,
    ) -> Result<Applied, Failed> {
        let result = self.track_display_command(None, context, command, expected_revision, cancel);
        self.settle_correlated(result, context, |applied, report| applied.report = report)
    }

    /// As [`Session::submit_track_display_command_as`], idempotent under `key`: an identical retry
    /// returns the stored receipt (see [`Session::submit_keyed`]).
    pub fn submit_track_display_command_keyed_as(
        &mut self,
        key: &IdempotencyKey,
        context: &CommandContext,
        command: &StudioTrackDisplayCommand,
        expected_revision: u64,
        cancel: &CancellationToken,
    ) -> Result<Applied, Failed> {
        let result = self.track_display_command(Some(key), context, command, expected_revision, cancel);
        self.settle_correlated(result, context, |applied, report| applied.report = report)
    }

    fn track_display_command(
        &mut self,
        key: Option<&IdempotencyKey>,
        context: &CommandContext,
        command: &StudioTrackDisplayCommand,
        expected_revision: u64,
        cancel: &CancellationToken,
    ) -> Result<Applied, SessionError> {
        self.check_command_context(context, command.command_id(), expected_revision)?;
        let params = sequence_records_step::track_display_binding_bytes(context, command)?;
        self.submit_inner(key, SEQUENCE_RECORDS_STEP_PROVIDER, &params, expected_revision, cancel, Some(Step::TrackDisplayCommand(context, command)))
    }

    /// Commits one composition token step (STU-TYP-130): an explicit upgrade, or the undo or redo of one,
    /// as ONE revision, one receipt and one inverse ([`Applied::composition_token_inverse`], its own
    /// inverse the redo), through the same grant, key, admission, commit and publish path as
    /// [`Session::submit`], with one Observe frame of codes and counters. [`Applied::composition_upgrade`]
    /// is the diff: the from-token, the to-token and the stories the change affects. An upgrade of a
    /// document with no token creates the entry and its undo removes it. The same token again is no change
    /// and no revision. Refusals change nothing: `composition_token_unknown` (a target this build does not
    /// know, or a stored token it does not know), `composition_token_older`, `composition_token_unrecorded`,
    /// `value_conflict` (the quote is not the live state; a held entry that does not parse or is repeated
    /// included), `invalid_command`, `folio_rejected` / `budget_exceeded` (a text entry the diff cannot
    /// read, a record that would not validate), `total_too_large`, `stale_revision`. Tests in
    /// tests/composition_token_upgrade.rs.
    pub fn submit_composition_token(
        &mut self,
        step: &CompositionTokenStep,
        expected_revision: u64,
        cancel: &CancellationToken,
    ) -> Result<Applied, Failed> {
        let result = step.binding_bytes().and_then(|params| {
            self.submit_inner(None, COMPOSITION_TOKEN_STEP_PROVIDER, &params, expected_revision, cancel, Some(Step::CompositionToken(step)))
        });
        self.settle(result, |applied, report| applied.report = report)
    }

    /// As [`Session::submit_composition_token`] for the command `context`: its report frame carries the
    /// command's correlation, and a context that does not fit the step is refused first
    /// (`actor_mismatch`, `command_mismatch`, `stale_revision`).
    pub fn submit_composition_token_as(
        &mut self,
        context: &CommandContext,
        step: &CompositionTokenStep,
        expected_revision: u64,
        cancel: &CancellationToken,
    ) -> Result<Applied, Failed> {
        let result = self.check_command_context(context, &step.command_id, expected_revision).and_then(|()| step.binding_bytes()).and_then(|params| {
            self.submit_inner(None, COMPOSITION_TOKEN_STEP_PROVIDER, &params, expected_revision, cancel, Some(Step::CompositionToken(step)))
        });
        self.settle_correlated(result, context, |applied, report| applied.report = report)
    }

    /// As [`Session::submit_composition_token`], idempotent under `key` (see [`Session::submit_keyed`]).
    pub fn submit_composition_token_keyed(
        &mut self,
        key: &IdempotencyKey,
        step: &CompositionTokenStep,
        expected_revision: u64,
        cancel: &CancellationToken,
    ) -> Result<Applied, Failed> {
        let result = step.binding_bytes().and_then(|params| {
            self.submit_inner(Some(key), COMPOSITION_TOKEN_STEP_PROVIDER, &params, expected_revision, cancel, Some(Step::CompositionToken(step)))
        });
        self.settle(result, |applied, report| applied.report = report)
    }

    /// Submits one artboard or page edit (module `container_step`) under the caller's `context`: both
    /// container lists change together at `expected_revision + 1`, through the same grant, admission,
    /// commit and publish path as [`Session::submit`]. The undo is [`ContainerStep::inverse`] (its
    /// inverse the redo), submitted the same way. The same lists again are no change and no revision.
    /// Refusals change nothing: `value_conflict`, `invalid_command`, `folio_rejected`, `budget_exceeded`,
    /// `actor_mismatch`, `command_mismatch`, `stale_revision`. With a commit authority use
    /// [`Session::submit_containers_keyed_as`]. Tests in tests/new_document.rs.
    pub fn submit_containers_as(
        &mut self,
        context: &CommandContext,
        step: &ContainerStep,
        expected_revision: u64,
        cancel: &CancellationToken,
    ) -> Result<Applied, Failed> {
        let result = self.check_command_context(context, &step.command_id, expected_revision).and_then(|()| step.binding_bytes()).and_then(|params| {
            self.submit_inner(None, CONTAINER_STEP_PROVIDER, &params, expected_revision, cancel, Some(Step::Containers(step)))
        });
        self.settle_correlated(result, context, |applied, report| applied.report = report)
    }

    /// As [`Session::submit_containers_as`], idempotent under `key` (see [`Session::submit_keyed`]).
    pub fn submit_containers_keyed_as(
        &mut self,
        context: &CommandContext,
        key: &IdempotencyKey,
        step: &ContainerStep,
        expected_revision: u64,
        cancel: &CancellationToken,
    ) -> Result<Applied, Failed> {
        let result = self.check_command_context(context, &step.command_id, expected_revision).and_then(|()| step.binding_bytes()).and_then(|params| {
            self.submit_inner(Some(key), CONTAINER_STEP_PROVIDER, &params, expected_revision, cancel, Some(Step::Containers(step)))
        });
        self.settle_correlated(result, context, |applied, report| applied.report = report)
    }

    /// Runs one Folio media marker command (`hsk_studio_folio::MEDIA_MARKER_COMMAND_IDS`) under the
    /// caller's `context`, committed as one [`SequenceRecordsStep`] (one revision, one receipt, one
    /// inverse). The one report frame carries the context's correlation;
    /// [`Applied::media_marker_report`] carries Folio's codes and counters. A command that changes
    /// nothing is no revision. Refusals change nothing: the checks of
    /// [`Session::submit_sequence_records_as`], `folio_rejected` / `budget_exceeded` when the entry is
    /// invalid, then Folio's codes (`command_missing`, `invalid_digest`, `invalid_marker`,
    /// `duplicate_marker`, `marker_missing`, `budget_exceeded`). With a commit authority use
    /// [`Session::submit_media_marker_command_keyed_as`].
    pub fn submit_media_marker_command_as(
        &mut self,
        context: &CommandContext,
        command: &StudioMediaMarkerCommand,
        expected_revision: u64,
        cancel: &CancellationToken,
    ) -> Result<Applied, Failed> {
        let result = self.media_marker_command(None, context, command, expected_revision, cancel);
        self.settle_correlated(result, context, |applied, report| applied.report = report)
    }

    /// As [`Session::submit_media_marker_command_as`], idempotent under `key`: an identical retry
    /// returns the stored receipt (see [`Session::submit_keyed`]).
    pub fn submit_media_marker_command_keyed_as(
        &mut self,
        key: &IdempotencyKey,
        context: &CommandContext,
        command: &StudioMediaMarkerCommand,
        expected_revision: u64,
        cancel: &CancellationToken,
    ) -> Result<Applied, Failed> {
        let result = self.media_marker_command(Some(key), context, command, expected_revision, cancel);
        self.settle_correlated(result, context, |applied, report| applied.report = report)
    }

    fn media_marker_command(
        &mut self,
        key: Option<&IdempotencyKey>,
        context: &CommandContext,
        command: &StudioMediaMarkerCommand,
        expected_revision: u64,
        cancel: &CancellationToken,
    ) -> Result<Applied, SessionError> {
        self.check_command_context(context, command.command_id(), expected_revision)?;
        let params = sequence_records_step::media_marker_binding_bytes(context, command)?;
        self.submit_inner(key, SEQUENCE_RECORDS_STEP_PROVIDER, &params, expected_revision, cancel, Some(Step::MediaMarkerCommand(context, command)))
    }

    /// Commits one layout step (module `layout_records`) for the command `context`: the document and the
    /// `layout_records` entry change together at `expected_revision + 1` as ONE revision, one receipt and
    /// one inverse ([`Applied::layout_inverse`], its own inverse the redo), through the grant, admission,
    /// commit and publish path of [`Session::submit`]; the one report frame carries the command's
    /// correlation. A step that writes the live state is no revision. Refusals change neither the document
    /// nor the entry: `actor_mismatch`, `command_mismatch`, `stale_revision`, `invalid_command`,
    /// `invalid_input`, `value_conflict`, `folio_rejected`, `layout_records_rejected`, `budget_exceeded`,
    /// `total_too_large`. Tests: hsk-studio-harness tests/layout_persist.rs.
    pub fn submit_layout_as(
        &mut self,
        context: &CommandContext,
        step: &LayoutStep,
        expected_revision: u64,
        cancel: &CancellationToken,
    ) -> Result<Applied, Failed> {
        let result = self.check_command_context(context, &step.command_id, expected_revision).and_then(|()| step.binding_bytes()).and_then(|params| {
            self.submit_inner(None, LAYOUT_STEP_PROVIDER, &params, expected_revision, cancel, Some(Step::Layout(step)))
        });
        self.settle_correlated(result, context, |applied, report| applied.report = report)
    }

    /// A command context must name this session's actor (it grants nothing, and grants and receipts
    /// are this session's: `actor_mismatch` otherwise), the command being run when it names one
    /// (`command_mismatch`), and the revision the caller expects (`stale_revision`).
    fn check_command_context(&self, context: &CommandContext, command_id: &str, expected_revision: u64) -> Result<(), SessionError> {
        if context.actor() != &self.config.actor {
            return Err(SessionError::Provider("actor_mismatch"));
        }
        if context.command().is_some_and(|c| c.as_str() != command_id) {
            return Err(SessionError::Provider("command_mismatch"));
        }
        if context.base_revision() != expected_revision {
            return Err(SessionError::StaleRevision { expected: context.base_revision(), current: self.snapshot.document().revision });
        }
        Ok(())
    }

    fn check_grant(&self, action: Action) -> Result<GrantToken, SessionError> {
        match &self.ports.grants {
            None => Ok(GrantToken(0)),
            Some(port) => port
                .check(&self.config.actor, &self.resource, action)
                .map_err(|error| match error {
                    GrantError::Revoked => SessionError::GrantRevoked,
                    GrantError::Missing => SessionError::GrantMissing,
                }),
        }
    }

    fn binding(&self, action: Action, provider: &str, params: &[u8], expected: u64) -> String {
        let actor = &self.config.actor;
        sha256_hex_of(
            format!(
                "hsk-studio-session-binding-1\0{}\0{}\0{}\0{}\0{}\0{}\0{}",
                actor.account_id(),
                actor.principal_id(),
                self.resource.as_str(),
                action.as_str(),
                provider,
                sha256_hex_of(params),
                expected
            )
            .as_bytes(),
        )
    }

    fn admit_job(&self, bytes: u64) -> Result<Option<JobGuard>, SessionError> {
        let Some(port) = &self.ports.jobs else {
            return Ok(None);
        };
        let ticket = port
            .admit(
                &JobScope {
                    resource: &self.resource,
                    action: Action::Edit,
                },
                Cost { jobs: 1, bytes },
            )
            .map_err(|refused| SessionError::Overloaded {
                retry_after_ms: refused.retry_after_ms,
            })?;
        Ok(Some(JobGuard {
            port: Arc::clone(port),
            ticket: Some(ticket),
        }))
    }

    fn submit_inner(
        &mut self,
        key: Option<&IdempotencyKey>,
        provider_id: &str,
        params: &[u8],
        expected: u64,
        cancel: &CancellationToken,
        step: Option<Step<'_>>,
    ) -> Result<Applied, SessionError> {
        cancel.check().map_err(|_| SessionError::Canceled)?;
        if self.closed {
            return Err(SessionError::Closed);
        }
        if key.is_none() && self.ports.commits.is_some() {
            return Err(SessionError::KeyRequired);
        }
        // Fresh grant check on every submit and every retry, before any receipt is consulted.
        let grant = self.check_grant(Action::Edit)?;
        let binding = key.map(|_| self.binding(Action::Edit, provider_id, params, expected));
        if let (Some(key), Some(binding)) = (key, binding.as_deref())
            && let Some(entry) = self.receipts.get(key.as_str())
        {
            if entry.binding != binding {
                return Err(SessionError::IdempotencyConflict);
            }
            if matches!(entry.state, EntryState::Pending(_)) {
                match self.resolve_pending(key.as_str()) {
                    Resolution::Adopted | Resolution::Cleared => {}
                    Resolution::StillUnknown => return Err(SessionError::OutcomeUnknown),
                    Resolution::Diverged => return Err(SessionError::ReceiptMismatch),
                }
            }
            if let Some(entry) = self.receipts.get_mut(key.as_str())
                && let EntryState::Committed(applied) = &entry.state
            {
                // Handing the receipt back is the acknowledgement: it becomes evictable.
                entry.acknowledged = true;
                let mut replay = Applied::clone(applied);
                replay.replayed = true;
                replay.receipts_evicted = 0;
                return Ok(replay);
            }
            // Cleared: the authority never saw it; fall through to a fresh, safe attempt.
        }
        if self
            .receipts
            .values()
            .any(|entry| matches!(entry.state, EntryState::Pending(_)))
        {
            return Err(SessionError::ReconciliationRequired);
        }
        let current = self.snapshot.document().revision;
        if expected != current {
            return Err(SessionError::StaleRevision { expected, current });
        }
        if key.is_some() {
            // Room is established before any work starts; the eviction itself happens only when
            // the new receipt is stored, so a submit that fails evicts nothing.
            self.ensure_receipt_room()?;
        }
        // Admission is acquired after the grant and released on every exit (RAII); it is not
        // held while a pending outcome is resolved (that path ran above, before this point).
        let cost_bytes =
            (params.len() as u64).saturating_add(self.snapshot.encoded_bytes().len() as u64);
        let _permit = self.ports.admission.try_acquire(cost_bytes)?;
        let _job = self.admit_job(cost_bytes)?;

        let Proposed {
            applied,
            successor,
            slots,
            entry,
        } = match step {
            Some(Step::Timeline(step)) => self.propose_timeline(step, current, cancel)?,
            Some(Step::Multicam(step)) => self.propose_multicam(step, current, cancel)?,
            Some(Step::SequenceRecords(step)) => self.propose_sequence_records(step, None, current, cancel)?,
            Some(Step::SequenceCommand(context, command)) => {
                let (step, report) = sequence_records_step::command_step(
                    self.snapshot.document(),
                    self.live_entries(),
                    context,
                    current,
                    command,
                    self.config.budgets.folio(),
                    cancel,
                )?;
                self.propose_sequence_records(&step, Some(report), current, cancel)?
            }
            Some(Step::TrackDisplayCommand(context, command)) => {
                let (step, report) = sequence_records_step::track_display_step(
                    self.snapshot.document(),
                    self.live_entries().track_display,
                    context,
                    current,
                    command,
                    self.config.budgets.folio(),
                    cancel,
                )?;
                let mut proposed = self.propose_sequence_records(&step, None, current, cancel)?;
                proposed.applied.track_display_report = Some(report);
                proposed
            }
            Some(Step::CompositionToken(step)) => self.propose_composition_token(step, current, cancel)?,
            Some(Step::Containers(step)) => self.propose_containers(step, current, cancel)?,
            Some(Step::MediaMarkerCommand(context, command)) => {
                let (step, report) = sequence_records_step::media_marker_step(
                    self.snapshot.document(),
                    self.live_entries().media_markers,
                    context,
                    current,
                    command,
                    self.config.budgets.folio(),
                    cancel,
                )?;
                let mut proposed = self.propose_sequence_records(&step, None, current, cancel)?;
                proposed.applied.media_marker_report = Some(report);
                proposed
            }
            Some(Step::Layout(step)) => self.propose_layout(step, current, cancel)?,
            None => self.propose_checked(provider_id, params, current, cancel)?,
        };
        if let Some(next) = &successor
            && next.document().sequences != self.snapshot.document().sequences
        {
            for token in [SEQUENCE_SETTINGS_ENTRY, MEDIA_MARKERS_ENTRY] {
                if !entry.iter().any(|(written, _)| *written == token) {
                    self.keep_entry_valid(token, next.document(), cancel)?;
                }
            }
            // A multicam step already validated the records it carries against this document.
            if applied.provider != MULTICAM_STEP_PROVIDER {
                sequence_records_step::keep_multicam_records_valid(
                    self.document_entry(MULTICAM_ENTRY),
                    self.snapshot.document(),
                    next.document(),
                    self.config.budgets.folio(),
                    cancel,
                )?;
            }
        }
        let Some(successor) = successor else {
            // No-change: nothing to commit anywhere; the receipt is still stored under the key.
            let mut applied = applied;
            if let (Some(key), Some(binding)) = (key, binding) {
                let stored = EntryState::Committed(Box::new(applied.clone()));
                applied.receipts_evicted = self.insert_receipt(key, binding, stored, true);
            }
            return Ok(applied);
        };

        let mut applied = applied;
        applied.routing_takeovers = self.routing_takeovers(successor.document(), cancel)?;
        if let (Some(key), Some(binding)) = (key, binding.as_deref()) {
            let outcome = self.ports.commits.as_ref().map(|port| {
                port.commit(&CommitRequest {
                    key,
                    resource: &self.resource,
                    grant,
                    epoch: self.config.epoch,
                    expected_revision: current,
                    successor_revision: applied.revision,
                    binding,
                    successor_document: successor.encoded_bytes(),
                    revision_updates: &applied.revision_updates,
                })
            });
            match outcome {
                None => {}
                Some(CommitOutcome::Committed(receipt)) => {
                    if receipt.revision != applied.revision || receipt.binding != binding {
                        // The authority answered with a receipt for something else: keep the
                        // transaction pending and diverged for an operator decision.
                        let disagreement = Disagreement {
                            binding: receipt.binding != binding,
                            revision: receipt.revision != applied.revision,
                            base: false,
                        };
                        let pending = PendingCommit {
                            base_revision: current,
                            successor,
                            slots,
                            draft: applied,
                            diverged: Some((receipt, disagreement)),
                            entry,
                        };
                        self.store_pending(key, binding, pending);
                        return Err(SessionError::ReceiptMismatch);
                    }
                    applied.commit = Some(receipt);
                }
                Some(CommitOutcome::Rejected(code)) => {
                    return Err(SessionError::CommitRejected(code));
                }
                Some(CommitOutcome::Stale { current_revision }) => {
                    return Err(SessionError::StaleRevision {
                        expected: current,
                        current: current_revision,
                    });
                }
                Some(CommitOutcome::StaleEpoch) => return Err(SessionError::StaleEpoch),
                Some(CommitOutcome::Unknown) => {
                    let pending = PendingCommit {
                        base_revision: current,
                        successor,
                        slots,
                        draft: applied,
                        diverged: None,
                        entry,
                    };
                    self.store_pending(key, binding, pending);
                    return Err(SessionError::OutcomeUnknown);
                }
            }
        }
        self.publish(successor, &slots);
        self.publish_entry(entry);
        // A cancel that arrived while the commit was happening does not erase the edit (test
        // `admission_overload_cancel_after_commit_and_shutdown_drain`).
        applied.cancel_too_late = cancel.check().is_err();
        if let (Some(key), Some(binding)) = (key, binding) {
            let stored = EntryState::Committed(Box::new(applied.clone()));
            applied.receipts_evicted = self.insert_receipt(key, binding, stored, true);
        }
        Ok(applied)
    }

    // ----- the idempotency table ---------------------------------------------------------

    /// The oldest committed receipt the caller already holds.
    fn oldest_evictable(&self) -> Option<String> {
        self.receipts
            .iter()
            .filter(|(_, entry)| {
                entry.acknowledged && matches!(entry.state, EntryState::Committed(_))
            })
            .min_by_key(|(_, entry)| entry.seq)
            .map(|(key, _)| key.clone())
    }

    /// Whether a new key can be stored without exceeding `max_receipts`.
    fn ensure_receipt_room(&self) -> Result<(), SessionError> {
        let budgets = &self.config.budgets;
        if self.receipts.len() < budgets.max_receipts {
            return Ok(());
        }
        match budgets.receipt_policy {
            ReceiptPolicy::RefuseWhenFull => Err(SessionError::ReceiptsFull),
            ReceiptPolicy::EvictAcknowledged => self
                .oldest_evictable()
                .map(|_| ())
                .ok_or(SessionError::ReceiptsFull),
        }
    }

    /// Stores a receipt under `key`, evicting acknowledged receipts first when the table is full
    /// and the policy allows it. Returns how many were evicted. `ensure_receipt_room` ran before
    /// the work this receipt records, so a victim exists whenever one is needed here.
    fn insert_receipt(
        &mut self,
        key: &IdempotencyKey,
        binding: String,
        state: EntryState,
        acknowledged: bool,
    ) -> u32 {
        let mut evicted = 0u32;
        while self.receipts.len() >= self.config.budgets.max_receipts
            && self.config.budgets.receipt_policy == ReceiptPolicy::EvictAcknowledged
        {
            let Some(victim) = self.oldest_evictable() else {
                break;
            };
            self.receipts.remove(&victim);
            evicted = evicted.saturating_add(1);
            self.receipts_evicted = self.receipts_evicted.saturating_add(1);
        }
        self.receipt_seq = self.receipt_seq.saturating_add(1);
        self.receipts.insert(
            key.as_str().to_owned(),
            Entry {
                binding,
                state,
                seq: self.receipt_seq,
                acknowledged,
            },
        );
        evicted
    }

    /// Checks a timeline step against the live snapshot without publishing anything.
    fn propose_timeline(
        &self,
        step: &TimelineStep,
        current: u64,
        cancel: &CancellationToken,
    ) -> Result<Proposed, SessionError> {
        let successor = timeline::successor(
            &self.snapshot,
            step,
            self.config.budgets.folio(),
            &*self.ports.resolver,
            cancel,
        )?;
        // Last point at which a cancel still prevents publication.
        cancel.check().map_err(|_| SessionError::Canceled)?;
        if let Some(next) = &successor
            && !self.assets_available(next.document())
        {
            return Err(SessionError::Package(PackageError::MissingAsset));
        }
        let changed = successor.is_some();
        let revision = if changed {
            current
                .checked_add(1)
                .ok_or(SessionError::ProposalInconsistent)?
        } else {
            current
        };
        Ok(Proposed {
            applied: Applied {
                provider: TIMELINE_STEP_PROVIDER.to_owned(),
                command_id: step.command_id.clone(),
                correlation_id: step.correlation_id,
                actor: timeline::actor_of(&self.config.actor),
                previous_revision: current,
                revision,
                changed,
                revision_updates: Vec::new(),
                inverse: None,
                timeline_inverse: changed
                    .then(|| step.inverse(step.command_id.clone(), step.correlation_id)),
                multicam_inverse: None,
                sequence_records_inverse: None,
                sequence_records_undo: None,
                sequence_settings_report: None,
                track_display_report: None,
                composition_token_inverse: None,
                composition_upgrade: None,
                media_marker_report: None,
                layout_inverse: None,
                routing_takeovers: Vec::new(),
                commit: None,
                replayed: false,
                cancel_too_late: false,
                receipts_evicted: 0,
                report: ReportStatus::Unaddressed,
            },
            successor,
            slots: Vec::new(),
            entry: Vec::new(),
        })
    }

    /// Checks a container step against the live snapshot without publishing anything. The chronicle
    /// `name` entry of a created container is new at the step's revision and of a renamed one advances,
    /// so a later chronicle patch of that name quotes a true revision.
    fn propose_containers(&self, step: &ContainerStep, current: u64, cancel: &CancellationToken) -> Result<Proposed, SessionError> {
        let successor = container_step::successor(&self.snapshot, step, self.config.budgets.folio(), &*self.ports.resolver, cancel)?;
        cancel.check().map_err(|_| SessionError::Canceled)?;
        let changed = successor.is_some();
        let revision = if changed { current.checked_add(1).ok_or(SessionError::ProposalInconsistent)? } else { current };
        let mut slots = Vec::new();
        if let Some(next) = &successor {
            fn name_of<'d>(document: &'d StudioDocument, id: &str) -> Option<&'d str> {
                document.artboards.iter().find(|a| a.artboard_id == id).map(|a| a.name.as_str()).or_else(|| document.page_spreads.iter().find(|s| s.page_spread_id == id).map(|s| s.name.as_str()))
            }
            let before = self.snapshot.document();
            for entry in chronicle::seed_revisions(next.document()) {
                let id = entry.address.target.node_id.as_str();
                let name = name_of(next.document(), id);
                if entry.address.property != Property::Name || name.is_none() || name_of(before, id) == name {
                    continue;
                }
                slots.push(match self.revisions.iter().position(|held| held.address == entry.address) {
                    Some(at) => Slot::Existing(at, revision),
                    None => Slot::New(RevisionEntry { address: entry.address, revision }),
                });
            }
        }
        Ok(Proposed {
            applied: Applied {
                provider: CONTAINER_STEP_PROVIDER.to_owned(),
                command_id: step.command_id.clone(),
                correlation_id: step.correlation_id,
                actor: timeline::actor_of(&self.config.actor),
                previous_revision: current,
                revision,
                changed,
                revision_updates: Vec::new(),
                inverse: None,
                timeline_inverse: None,
                multicam_inverse: None,
                sequence_records_inverse: None,
                sequence_records_undo: None,
                sequence_settings_report: None,
                track_display_report: None,
                composition_token_inverse: None,
                composition_upgrade: None,
                media_marker_report: None,
                layout_inverse: None,
                routing_takeovers: Vec::new(),
                commit: None,
                replayed: false,
                cancel_too_late: false,
                receipts_evicted: 0,
                report: ReportStatus::Unaddressed,
            },
            successor,
            slots,
            entry: Vec::new(),
        })
    }

    /// Checks a multicam step against the live snapshot and the live `multicam` entry without
    /// publishing anything.
    fn propose_multicam(
        &self,
        step: &MulticamStep,
        current: u64,
        cancel: &CancellationToken,
    ) -> Result<Proposed, SessionError> {
        let checked = multicam_step::successor(
            &self.snapshot,
            self.document_entry(MULTICAM_ENTRY),
            step,
            self.config.budgets.folio(),
            &*self.ports.resolver,
            cancel,
        )?;
        // Last point at which a cancel still prevents publication.
        cancel.check().map_err(|_| SessionError::Canceled)?;
        if let Some(checked) = &checked {
            if !self.assets_available(checked.successor.document()) {
                return Err(SessionError::Package(PackageError::MissingAsset));
            }
            if let Some(Some(body)) = &checked.entry
                && !self.document_entry_fits(MULTICAM_ENTRY, body.len())
            {
                return Err(SessionError::Package(PackageError::TotalTooLarge));
            }
        }
        let changed = checked.is_some();
        let revision = if changed {
            current
                .checked_add(1)
                .ok_or(SessionError::ProposalInconsistent)?
        } else {
            current
        };
        let (successor, entry, inverse) = match checked {
            Some(c) => (
                Some(c.successor),
                c.entry.map_or_else(Vec::new, |write| vec![(MULTICAM_ENTRY, write)]),
                Some(c.inverse),
            ),
            None => (None, Vec::new(), None),
        };
        Ok(Proposed {
            applied: Applied {
                provider: MULTICAM_STEP_PROVIDER.to_owned(),
                command_id: step.command_id.clone(),
                correlation_id: step.correlation_id,
                actor: timeline::actor_of(&self.config.actor),
                previous_revision: current,
                revision,
                changed,
                revision_updates: Vec::new(),
                inverse: None,
                timeline_inverse: None,
                multicam_inverse: inverse,
                sequence_records_inverse: None,
                sequence_records_undo: None,
                sequence_settings_report: None,
                track_display_report: None,
                composition_token_inverse: None,
                composition_upgrade: None,
                media_marker_report: None,
                layout_inverse: None,
                routing_takeovers: Vec::new(),
                commit: None,
                replayed: false,
                cancel_too_late: false,
                receipts_evicted: 0,
                report: ReportStatus::Unaddressed,
            },
            successor,
            slots: Vec::new(),
            entry,
        })
    }

    /// The live entries a sequence-records step is checked against.
    fn live_entries(&self) -> LiveEntries<'_> {
        LiveEntries {
            settings: sequence_records::held_body(&self.quarantined, SEQUENCE_SETTINGS_ENTRY),
            presets: sequence_records::held_body(&self.quarantined, SEQUENCE_PRESETS_ENTRY),
            track_display: sequence_records::held_body(&self.quarantined, TRACK_DISPLAY_ENTRY),
            media_markers: sequence_records::held_body(&self.quarantined, MEDIA_MARKERS_ENTRY),
        }
    }

    /// Checks a sequence-records step against the live snapshot and entries without publishing
    /// anything.
    fn propose_sequence_records(
        &self,
        step: &SequenceRecordsStep,
        report: Option<StudioSequenceSettingsReport>,
        current: u64,
        cancel: &CancellationToken,
    ) -> Result<Proposed, SessionError> {
        let checked = sequence_records_step::successor(
            &self.snapshot,
            self.live_entries(),
            step,
            self.config.budgets.folio(),
            &*self.ports.resolver,
            cancel,
        )?;
        // Last point at which a cancel still prevents publication.
        cancel.check().map_err(|_| SessionError::Canceled)?;
        if let Some(checked) = &checked {
            if !self.assets_available(checked.successor.document()) {
                return Err(SessionError::Package(PackageError::MissingAsset));
            }
            if !self.document_entries_fit(&checked.entries) {
                return Err(SessionError::Package(PackageError::TotalTooLarge));
            }
        }
        let changed = checked.is_some();
        let revision = if changed {
            current
                .checked_add(1)
                .ok_or(SessionError::ProposalInconsistent)?
        } else {
            current
        };
        let (successor, entry, inverse, undo) = match checked {
            Some(c) => (Some(c.successor), c.entries, c.inverse, Some(c.undo)),
            None => (None, Vec::new(), None, None),
        };
        Ok(Proposed {
            applied: Applied {
                provider: SEQUENCE_RECORDS_STEP_PROVIDER.to_owned(),
                command_id: step.command_id.clone(),
                correlation_id: step.correlation_id,
                actor: timeline::actor_of(&self.config.actor),
                previous_revision: current,
                revision,
                changed,
                revision_updates: Vec::new(),
                inverse: None,
                timeline_inverse: None,
                multicam_inverse: None,
                sequence_records_inverse: inverse,
                sequence_records_undo: undo,
                sequence_settings_report: report,
                track_display_report: None,
                composition_token_inverse: None,
                composition_upgrade: None,
                media_marker_report: None,
                layout_inverse: None,
                routing_takeovers: Vec::new(),
                commit: None,
                replayed: false,
                cancel_too_late: false,
                receipts_evicted: 0,
                report: ReportStatus::Unaddressed,
            },
            successor,
            slots: Vec::new(),
            entry,
        })
    }

    /// Checks a composition token step against the live snapshot and entry without publishing anything.
    fn propose_composition_token(&self, step: &CompositionTokenStep, current: u64, cancel: &CancellationToken) -> Result<Proposed, SessionError> {
        let checked = composition_token::successor(
            &self.snapshot,
            sequence_records::held_body(&self.quarantined, COMPOSITION_TOKEN_ENTRY),
            self.document_entry("text"),
            step,
            self.config.budgets.folio(),
            &*self.ports.resolver,
            cancel,
        )?;
        // Last point at which a cancel still prevents publication.
        cancel.check().map_err(|_| SessionError::Canceled)?;
        let entry: EntryWrite = match &checked {
            Some(c) => vec![(COMPOSITION_TOKEN_ENTRY, c.body.clone())],
            None => Vec::new(),
        };
        if let Some(c) = &checked {
            if !self.assets_available(c.successor.document()) {
                return Err(SessionError::Package(PackageError::MissingAsset));
            }
            if !self.document_entries_fit(&entry) {
                return Err(SessionError::Package(PackageError::TotalTooLarge));
            }
        }
        let changed = checked.is_some();
        let revision = if changed { current.checked_add(1).ok_or(SessionError::ProposalInconsistent)? } else { current };
        let (successor, inverse, diff) = match checked {
            Some(c) => (Some(c.successor), Some(c.inverse), Some(c.diff)),
            None => (None, None, None),
        };
        Ok(Proposed {
            applied: Applied {
                provider: COMPOSITION_TOKEN_STEP_PROVIDER.to_owned(),
                command_id: step.command_id.clone(),
                correlation_id: step.correlation_id,
                actor: timeline::actor_of(&self.config.actor),
                previous_revision: current,
                revision,
                changed,
                revision_updates: Vec::new(),
                inverse: None,
                timeline_inverse: None,
                multicam_inverse: None,
                sequence_records_inverse: None,
                sequence_records_undo: None,
                sequence_settings_report: None,
                track_display_report: None,
                composition_token_inverse: inverse,
                composition_upgrade: diff,
                media_marker_report: None,
                layout_inverse: None,
                routing_takeovers: Vec::new(),
                commit: None,
                replayed: false,
                cancel_too_late: false,
                receipts_evicted: 0,
                report: ReportStatus::Unaddressed,
            },
            successor,
            slots: Vec::new(),
            entry,
        })
    }

    /// Checks a layout step against the live snapshot and entry without publishing anything.
    fn propose_layout(&self, step: &LayoutStep, current: u64, cancel: &CancellationToken) -> Result<Proposed, SessionError> {
        let checked = layout_records::successor(&self.snapshot, &self.quarantined, step, self.config.budgets.folio(), &*self.ports.resolver, cancel)?;
        // Last point at which a cancel still prevents publication.
        cancel.check().map_err(|_| SessionError::Canceled)?;
        let entry: EntryWrite = match &checked {
            Some(c) => vec![(LAYOUT_RECORDS_ENTRY, c.entry.clone())],
            None => Vec::new(),
        };
        if let Some(c) = &checked {
            if !self.assets_available(c.successor.document()) {
                return Err(SessionError::Package(PackageError::MissingAsset));
            }
            if !self.document_entries_fit(&entry) {
                return Err(SessionError::Package(PackageError::TotalTooLarge));
            }
        }
        let changed = checked.is_some();
        let revision = if changed { current.checked_add(1).ok_or(SessionError::ProposalInconsistent)? } else { current };
        let (successor, inverse) = match checked {
            Some(c) => (Some(c.successor), Some(c.inverse)),
            None => (None, None),
        };
        Ok(Proposed {
            applied: Applied {
                provider: LAYOUT_STEP_PROVIDER.to_owned(),
                command_id: step.command_id.clone(),
                correlation_id: step.correlation_id,
                actor: timeline::actor_of(&self.config.actor),
                previous_revision: current,
                revision,
                changed,
                revision_updates: Vec::new(),
                inverse: None,
                timeline_inverse: None,
                multicam_inverse: None,
                sequence_records_inverse: None,
                sequence_records_undo: None,
                sequence_settings_report: None,
                track_display_report: None,
                composition_token_inverse: None,
                composition_upgrade: None,
                media_marker_report: None,
                layout_inverse: inverse,
                routing_takeovers: Vec::new(),
                commit: None,
                replayed: false,
                cancel_too_late: false,
                receipts_evicted: 0,
                report: ReportStatus::Unaddressed,
            },
            successor,
            slots: Vec::new(),
            entry,
        })
    }

    /// A commit or resync that changes the sequences may not make a valid held `sequence_settings`
    /// entry invalid (module `sequence_records`). Refused `folio_rejected` (`budget_exceeded` and
    /// `canceled` keep their codes), as a multicam step whose records no longer validate against its
    /// result. An entry already invalid, or repeated, is not this commit's to judge: it stays as it came.
    /// The `track_display` entry is not held here: display state blocks no document edit. A valid
    /// `media_markers` entry is, for its one link to the document, the marker id space: a document
    /// marker may not take an id it holds.
    fn keep_entry_valid(&self, token: &str, document: &StudioDocument, cancel: &CancellationToken) -> Result<(), SessionError> {
        let Ok(Some(bytes)) = sequence_records::held_body(&self.quarantined, token) else {
            return Ok(());
        };
        let budget = self.config.budgets.folio();
        let validates = |against: &StudioDocument| match token {
            MEDIA_MARKERS_ENTRY => folio::parse_media_marker_records(bytes, against, budget, cancel).map(drop),
            _ => folio::parse_sequence_settings_records(bytes, against, budget, cancel).map(drop),
        };
        match validates(self.snapshot.document()) {
            Ok(()) => {}
            Err(d) if d.code == folio::Code::Canceled => return Err(SessionError::Canceled),
            Err(_) => return Ok(()),
        }
        validates(document).map_err(sequence_records_step::folio_code)
    }

    /// Runs the provider and checks everything about its proposal without publishing anything.
    fn propose_checked(
        &self,
        provider_id: &str,
        params: &[u8],
        current: u64,
        cancel: &CancellationToken,
    ) -> Result<Proposed, SessionError> {
        let prepared = {
            let provider = self
                .ports
                .providers
                .get(provider_id)
                .ok_or(SessionError::ProviderUnavailable)?;
            provider
                .propose(&ProposalRequest {
                    snapshot: &self.snapshot,
                    revisions: &self.revisions,
                    params,
                    budget: self.config.budgets.chronicle,
                    resolver: &*self.ports.resolver,
                    cancel,
                })
                .map_err(|error| match error {
                    crate::ProviderError::Canceled => SessionError::Canceled,
                    crate::ProviderError::Rejected(code) => SessionError::Provider(code),
                })?
        };
        // Last point at which a cancel still prevents publication.
        cancel.check().map_err(|_| SessionError::Canceled)?;
        let (observed, command_id, correlation_id, actor, changed) = match prepared.wire() {
            SourceResult::Changed {
                document_id,
                command_id,
                correlation_id,
                actor,
                observed_current_revision,
                ..
            } => (
                (document_id, *observed_current_revision),
                command_id.clone(),
                *correlation_id,
                actor.clone(),
                true,
            ),
            SourceResult::NoChange {
                document_id,
                command_id,
                correlation_id,
                actor,
                observed_current_revision,
            } => (
                (document_id, *observed_current_revision),
                command_id.clone(),
                *correlation_id,
                actor.clone(),
                false,
            ),
        };
        if observed.0 != &self.snapshot.document().document_id {
            return Err(SessionError::ProposalInconsistent);
        }
        if observed.1 != current {
            return Err(SessionError::StaleRevision {
                expected: observed.1,
                current,
            });
        }
        let mut revision = current;
        let mut successor_snapshot = None;
        let mut slots = Vec::new();
        if changed {
            let successor = prepared
                .successor()
                .ok_or(SessionError::ProposalInconsistent)?;
            revision = current
                .checked_add(1)
                .ok_or(SessionError::ProposalInconsistent)?;
            if successor.document().document_id != self.snapshot.document().document_id
                || successor.document().revision != revision
            {
                return Err(SessionError::ProposalInconsistent);
            }
            for update in prepared.revision_updates() {
                let Some(slot) = self
                    .revisions
                    .iter()
                    .position(|entry| entry.address == update.address)
                else {
                    // A layer the session has never held (chronicle `placement` create): its
                    // placement starts at revision 0 and gets a new vector entry.
                    if update.address.property != Property::Placement
                        || update.previous_revision != 0
                        || update.revision <= update.previous_revision
                        || slots
                            .iter()
                            .any(|s| matches!(s, Slot::New(e) if e.address == update.address))
                    {
                        return Err(SessionError::ProposalInconsistent);
                    }
                    slots.push(Slot::New(RevisionEntry {
                        address: update.address.clone(),
                        revision: update.revision,
                    }));
                    continue;
                };
                if self.revisions[slot].revision != update.previous_revision
                    || update.revision <= update.previous_revision
                    || slots
                        .iter()
                        .any(|s| matches!(s, Slot::Existing(taken, _) if *taken == slot))
                {
                    return Err(SessionError::ProposalInconsistent);
                }
                slots.push(Slot::Existing(slot, update.revision));
            }
            // Lineage: the successor must be the live document advanced by the declared writes.
            if !derives_from(
                self.snapshot.document(),
                successor.document(),
                prepared.revision_updates(),
            ) {
                return Err(SessionError::ProposalNotDerived);
            }
            // A pixel edit (chronicle `tiles`) may only name tiles whose bytes the session can
            // write: in the source package or staged. Refused before anything is published.
            if !self.assets_available(successor.document()) {
                return Err(SessionError::Package(PackageError::MissingAsset));
            }
            successor_snapshot = Some(successor.clone());
        }
        Ok(Proposed {
            applied: Applied {
                provider: provider_id.to_owned(),
                command_id,
                correlation_id,
                actor,
                previous_revision: current,
                revision,
                changed,
                revision_updates: prepared.revision_updates().to_vec(),
                inverse: prepared.inverse().cloned(),
                timeline_inverse: None,
                multicam_inverse: None,
                sequence_records_inverse: None,
                sequence_records_undo: None,
                sequence_settings_report: None,
                track_display_report: None,
                composition_token_inverse: None,
                composition_upgrade: None,
                media_marker_report: None,
                layout_inverse: None,
                routing_takeovers: Vec::new(),
                commit: None,
                replayed: false,
                cancel_too_late: false,
                receipts_evicted: 0,
                report: ReportStatus::Unaddressed,
            },
            successor: successor_snapshot,
            slots,
            entry: Vec::new(),
        })
    }

    /// Everything was checked; this cannot fail. After a structural edit (a placement update) the
    /// vector gains a revision-0 entry for every address chronicle seeds on the successor that the
    /// vector lacks (the properties of a created layer). Deleted layers keep their revisions until
    /// the history owner retires them (tests/revision_retirement.rs, undo_across_a_retirement_recreates_the_newest_deleted_layer_at_its_true_revisions).
    fn publish(&mut self, successor: Snapshot, slots: &[Slot]) {
        let mut structural = false;
        for slot in slots {
            match slot {
                Slot::Existing(at, revision) => {
                    self.revisions[*at].revision = *revision;
                    structural |= self.revisions[*at].address.property == Property::Placement;
                }
                Slot::New(entry) => {
                    self.revisions.push(entry.clone());
                    structural = true;
                }
            }
        }
        // A step that adds or removes layers or page spreads outside chronicle (a layout step) seeds the
        // revisions of the new nodes too, so a later chronicle edit of them finds its address.
        let ids = |d: &StudioDocument| -> (Vec<String>, Vec<String>) {
            (d.layers.iter().map(|l| l.layer_id.clone()).collect(), d.page_spreads.iter().map(|s| s.page_spread_id.clone()).collect())
        };
        structural |= ids(self.snapshot.document()) != ids(successor.document());
        if structural {
            let known: BTreeSet<(String, Property)> = self
                .revisions
                .iter()
                .map(|e| (e.address.target.node_id.clone(), e.address.property))
                .collect();
            for entry in chronicle::seed_revisions(successor.document()) {
                let key = (entry.address.target.node_id.clone(), entry.address.property);
                if !known.contains(&key) {
                    self.revisions.push(entry);
                }
            }
        }
        let next = &successor.document().sequences;
        for gone in self.snapshot.document().sequences.iter().filter(|s| !next.iter().any(|n| n.sequence_id == s.sequence_id)) {
            self.removed.note(gone);
        }
        self.snapshot = successor;
    }

    fn store_pending(&mut self, key: &IdempotencyKey, binding: &str, pending: PendingCommit) {
        // A pending receipt is unacknowledged by definition and is not an eviction victim; room
        // for it was established by `ensure_receipt_room` before the commit was sent.
        let state = EntryState::Pending(Box::new(pending));
        self.insert_receipt(key, binding.to_owned(), state, false);
    }

    fn disagreement(
        &self,
        receipt: &CommitReceipt,
        binding: &str,
        pending: &PendingCommit,
    ) -> Disagreement {
        Disagreement {
            binding: receipt.binding != binding,
            revision: receipt.revision != pending.draft.revision,
            base: pending.base_revision != self.snapshot.document().revision,
        }
    }

    // ----- reconcile and drain -----------------------------------------------------------

    /// Asks the authority about one pending key and adopts, clears or keeps it.
    fn resolve_pending(&mut self, key: &str) -> Resolution {
        let (Some(port), Ok(parsed)) = (&self.ports.commits, IdempotencyKey::parse(key)) else {
            return Resolution::StillUnknown;
        };
        match port.lookup(&parsed) {
            Lookup::Unknown => Resolution::StillUnknown,
            Lookup::Absent => {
                self.receipts.remove(key);
                Resolution::Cleared
            }
            Lookup::Found(receipt) => {
                let Some(entry) = self.receipts.remove(key) else {
                    return Resolution::StillUnknown;
                };
                let Entry {
                    binding,
                    state,
                    seq,
                    acknowledged,
                } = entry;
                let EntryState::Pending(mut pending) = state else {
                    self.receipts.insert(
                        key.to_owned(),
                        Entry {
                            binding,
                            state,
                            seq,
                            acknowledged,
                        },
                    );
                    return Resolution::StillUnknown;
                };
                let disagreement = self.disagreement(&receipt, &binding, &pending);
                if disagreement.any() {
                    // Not resolved here: it stays pending and is listed by `diverged()` until an
                    // operator calls `discard_diverged` or `resync_diverged` (test
                    // `diverged_pending_commit_is_resolved_only_by_the_operator_discard_or_resync`).
                    pending.diverged = Some((receipt, disagreement));
                    self.receipts.insert(
                        key.to_owned(),
                        Entry {
                            binding,
                            state: EntryState::Pending(pending),
                            seq,
                            acknowledged,
                        },
                    );
                    return Resolution::Diverged;
                }
                let PendingCommit {
                    successor,
                    slots,
                    mut draft,
                    entry,
                    ..
                } = *pending;
                self.publish(successor, &slots);
                self.publish_entry(entry);
                draft.commit = Some(receipt);
                // Adopted here, not handed to the caller: unacknowledged until a replay of the
                // key or `acknowledge_receipt` returns it, so eviction does not take it (test
                // `unacknowledged_and_pending_receipts_are_kept_and_a_full_table_refuses_typed`).
                self.receipts.insert(
                    key.to_owned(),
                    Entry {
                        binding,
                        state: EntryState::Committed(Box::new(draft)),
                        seq,
                        acknowledged: false,
                    },
                );
                Resolution::Adopted
            }
        }
    }

    fn pending_keys(&self) -> Vec<String> {
        self.receipts
            .iter()
            .filter(|(_, entry)| matches!(entry.state, EntryState::Pending(_)))
            .map(|(key, _)| key.clone())
            .collect()
    }

    /// Resolves every pending commit by lookup. With `deadline`, entries not reached before the
    /// deadline are left pending (and counted as unknown).
    fn resolve_all(&mut self, deadline: Option<(u64, u64)>) -> Tally {
        let mut tally = Tally::default();
        for key in self.pending_keys() {
            if let Some((start, limit)) = deadline
                && self.ports.clock.now_ms().saturating_sub(start) >= limit
            {
                Tally::bump(&mut tally.unknown);
                continue;
            }
            match self.resolve_pending(&key) {
                Resolution::Adopted => Tally::bump(&mut tally.adopted),
                Resolution::Cleared => Tally::bump(&mut tally.cleared),
                Resolution::StillUnknown => Tally::bump(&mut tally.unknown),
                Resolution::Diverged => Tally::bump(&mut tally.diverged),
            }
        }
        tally
    }

    /// Looks up every pending commit: found -> adopted exactly once, absent -> cleared (the
    /// caller may retry it with the same key), unreachable -> still pending, a receipt that
    /// disagrees -> still pending and listed in `diverged_keys` for an operator decision.
    pub fn reconcile(&mut self, cancel: &CancellationToken) -> Result<ReconcileReport, Failed> {
        let result = cancel
            .check()
            .map_err(|_| SessionError::Canceled)
            .map(|()| {
                let tally = self.resolve_all(None);
                ReconcileReport {
                    adopted: tally.adopted,
                    cleared: tally.cleared,
                    still_unknown: tally.unknown,
                    diverged: tally.diverged,
                    diverged_keys: self.diverged(),
                    report: ReportStatus::Unaddressed,
                }
            });
        self.settle_with(
            result,
            |r| {
                if r.still_unknown > 0 || r.diverged > 0 {
                    Outcome::Failure(hsk_studio_observe::FailureCode::Unavailable)
                } else {
                    Outcome::Success
                }
            },
            |r, report| r.report = report,
        )
    }

    /// Stops accepting submits (`closed`); save, export, reconcile and drain stay available.
    pub fn close_admission(&mut self) {
        self.closed = true;
    }

    /// Shutdown: closes admission, resolves pending commits until `deadline_ms` on the injected
    /// clock, and reports whatever is still unresolved instead of dropping it (tests
    /// `admission_overload_cancel_after_commit_and_shutdown_drain`,
    /// `inconsistent_proposals_are_refused_and_a_zero_deadline_drain_reports_what_it_left`).
    pub fn drain(&mut self, deadline_ms: u64) -> Result<DrainReport, Failed> {
        self.closed = true;
        let start = self.ports.clock.now_ms();
        let tally = self.resolve_all(Some((start, deadline_ms)));
        let elapsed_ms = self.ports.clock.now_ms().saturating_sub(start);
        let result = Ok(DrainReport {
            adopted: tally.adopted,
            cleared: tally.cleared,
            abandoned: self.pending_keys(),
            elapsed_ms,
            deadline_met: elapsed_ms <= deadline_ms,
            report: ReportStatus::Unaddressed,
        });
        self.settle_with(
            result,
            |r| {
                if r.abandoned.is_empty() && r.deadline_met {
                    Outcome::Success
                } else {
                    Outcome::Failure(hsk_studio_observe::FailureCode::Unavailable)
                }
            },
            |r, report| r.report = report,
        )
    }

    // ----- receipts and the operator's decision on a diverged commit -----------------------

    /// Keys of pending commits whose authority receipt disagreed with the transaction the
    /// session sent. They stay pending, and block every later submit with
    /// `reconciliation_required`, until `discard_diverged` or `resync_diverged` resolves them.
    pub fn diverged(&self) -> Vec<String> {
        self.receipts
            .iter()
            .filter(
                |(_, entry)| matches!(&entry.state, EntryState::Pending(p) if p.diverged.is_some()),
            )
            .map(|(key, _)| key.clone())
            .collect()
    }

    /// A snapshot of the idempotency table: size, bound, pending and unacknowledged receipts
    /// and the eviction count.
    pub fn receipt_stats(&self) -> ReceiptStats {
        let count =
            |keep: &dyn Fn(&Entry) -> bool| self.receipts.values().filter(|e| keep(e)).count();
        ReceiptStats {
            held: self.receipts.len(),
            capacity: self.config.budgets.max_receipts,
            pending: count(&|e| matches!(e.state, EntryState::Pending(_))),
            unacknowledged: count(&|e| {
                !e.acknowledged && matches!(e.state, EntryState::Committed(_))
            }),
            evicted: self.receipts_evicted,
        }
    }

    /// Hands the caller the committed receipt held under `key` (as a replay) and marks it
    /// acknowledged, which makes it evictable. A pending key answers `outcome_unknown` (or
    /// `receipt_mismatch` when diverged); a key that is not held answers `receipt_not_held`.
    /// Grants are checked afresh, like any replay.
    pub fn acknowledge_receipt(&mut self, key: &IdempotencyKey) -> Result<Applied, Failed> {
        let result = self.acknowledge_inner(key);
        self.settle(result, |applied, report| applied.report = report)
    }

    fn acknowledge_inner(&mut self, key: &IdempotencyKey) -> Result<Applied, SessionError> {
        self.check_grant(Action::Edit)?;
        let Some(entry) = self.receipts.get_mut(key.as_str()) else {
            return Err(SessionError::ReceiptNotHeld);
        };
        match &entry.state {
            EntryState::Pending(pending) if pending.diverged.is_some() => {
                Err(SessionError::ReceiptMismatch)
            }
            EntryState::Pending(_) => Err(SessionError::OutcomeUnknown),
            EntryState::Committed(applied) => {
                entry.acknowledged = true;
                let mut replay = Applied::clone(applied);
                replay.replayed = true;
                replay.receipts_evicted = 0;
                Ok(replay)
            }
        }
    }

    /// Operator decision: drop a diverged pending commit. The session's document is untouched
    /// (it may now be behind the authority; the next commit then answers `stale_revision`) and
    /// the key stops blocking submits. The command looks the authority up again first, so it
    /// acts on the receipt as it is now: `not_diverged` when the key is not held pending
    /// diverged, `outcome_unknown` when the authority cannot be asked; nothing changes then.
    pub fn discard_diverged(
        &mut self,
        key: &IdempotencyKey,
        cancel: &CancellationToken,
    ) -> Result<DivergenceReport, Failed> {
        let result = self.discard_inner(key, cancel);
        self.settle(result, |report, status| report.report = status)
    }

    fn discard_inner(
        &mut self,
        key: &IdempotencyKey,
        cancel: &CancellationToken,
    ) -> Result<DivergenceReport, SessionError> {
        let (authority, disagreement, draft_revision) = self.diverged_precondition(key, cancel)?;
        self.receipts.remove(key.as_str());
        let revision = self.snapshot.document().revision;
        Ok(DivergenceReport {
            key: key.as_str().to_owned(),
            resolution: Divergence::Discarded,
            revision_before: revision,
            revision_after: revision,
            draft_revision,
            authority,
            disagreement,
            routing_takeovers: Vec::new(),
            report: ReportStatus::Unaddressed,
        })
    }

    /// Operator decision: replace the session's document with `authority_document`, the
    /// authority's own document at the revision its receipt names, and drop the diverged
    /// pending commit. The bytes are untrusted: they are bounded by the folio input budget,
    /// parsed by folio under the session budgets, and must name this session's document at the
    /// receipt's revision with every raster asset present in the source package; otherwise
    /// `authority_document_*` and nothing changes. The property revision vector restarts at 0,
    /// as after an open. An authority document a valid held `sequence_settings` or `media_markers` entry
    /// does not validate against is refused `folio_rejected` (nothing changes; removing the entry stays possible
    /// while the key is pending). Same lookup preconditions as [`Session::discard_diverged`].
    pub fn resync_diverged(
        &mut self,
        key: &IdempotencyKey,
        authority_document: &[u8],
        cancel: &CancellationToken,
    ) -> Result<DivergenceReport, Failed> {
        let result = self.resync_inner(key, authority_document, cancel);
        self.settle(result, |report, status| report.report = status)
    }

    fn resync_inner(
        &mut self,
        key: &IdempotencyKey,
        authority_document: &[u8],
        cancel: &CancellationToken,
    ) -> Result<DivergenceReport, SessionError> {
        let (authority, disagreement, draft_revision) = self.diverged_precondition(key, cancel)?;
        let snapshot =
            self.inspect_authority_document(authority_document, authority.revision, cancel)?;
        for token in [SEQUENCE_SETTINGS_ENTRY, MEDIA_MARKERS_ENTRY] {
            self.keep_entry_valid(token, snapshot.document(), cancel)?;
        }
        // As the settings entry: an authority document may not orphan a multicam entry that validates now.
        sequence_records_step::keep_multicam_records_valid(
            self.document_entry(MULTICAM_ENTRY),
            self.snapshot.document(),
            snapshot.document(),
            self.config.budgets.folio(),
            cancel,
        )?;
        let routing_takeovers = self.routing_takeovers(snapshot.document(), cancel)?;
        let revision_before = self.snapshot.document().revision;
        let revision_after = snapshot.document().revision;
        self.revisions = chronicle::seed_revisions(snapshot.document());
        self.snapshot = snapshot;
        self.receipts.remove(key.as_str());
        Ok(DivergenceReport {
            key: key.as_str().to_owned(),
            resolution: Divergence::Resynced,
            revision_before,
            revision_after,
            draft_revision,
            authority,
            disagreement,
            routing_takeovers,
            report: ReportStatus::Unaddressed,
        })
    }

    /// Both operator commands act only on a pending key whose receipt, looked up now, still
    /// disagrees. Returns that receipt, how it disagrees and the revision the dropped commit
    /// would have produced.
    fn diverged_precondition(
        &self,
        key: &IdempotencyKey,
        cancel: &CancellationToken,
    ) -> Result<(CommitReceipt, Disagreement, u64), SessionError> {
        cancel.check().map_err(|_| SessionError::Canceled)?;
        self.check_grant(Action::Edit)?;
        let Some(entry) = self.receipts.get(key.as_str()) else {
            return Err(SessionError::ReceiptNotHeld);
        };
        let (EntryState::Pending(pending), Some(port)) = (&entry.state, &self.ports.commits) else {
            return Err(SessionError::NotDiverged);
        };
        let receipt = match port.lookup(key) {
            Lookup::Unknown => return Err(SessionError::OutcomeUnknown),
            Lookup::Absent => return Err(SessionError::NotDiverged),
            Lookup::Found(receipt) => receipt,
        };
        let disagreement = self.disagreement(&receipt, &entry.binding, pending);
        if !disagreement.any() {
            return Err(SessionError::NotDiverged);
        }
        Ok((receipt, disagreement, pending.draft.revision))
    }

    /// Parses the authority's document under the session budgets and checks it is this
    /// session's document at `receipt_revision` and writable from the source package.
    fn inspect_authority_document(
        &self,
        bytes: &[u8],
        receipt_revision: u64,
        cancel: &CancellationToken,
    ) -> Result<Snapshot, SessionError> {
        let fault = SessionError::AuthorityDocument;
        let budget = self.config.budgets.folio();
        if bytes.len() > budget.input_bytes {
            return Err(fault(AuthorityFault::TooLarge));
        }
        let inspection = folio::inspect_bytes(bytes, budget, cancel, &*self.ports.resolver)
            .map_err(|diagnostic| match diagnostic.code {
                folio::Code::Canceled => SessionError::Canceled,
                folio::Code::BudgetExceeded => fault(AuthorityFault::TooLarge),
                _ => fault(AuthorityFault::Invalid),
            })?;
        let snapshot = match inspection {
            folio::Inspection::Editable(snapshot) => snapshot,
            folio::Inspection::ReadOnly(_) => return Err(fault(AuthorityFault::ReadOnly)),
        };
        let document = snapshot.document();
        if document.document_id != self.snapshot.document().document_id {
            return Err(fault(AuthorityFault::WrongDocument));
        }
        if document.revision != receipt_revision {
            return Err(fault(AuthorityFault::WrongRevision));
        }
        let source = self.source.lock().unwrap_or_else(PoisonError::into_inner);
        require_tile_assets(document, source.manifest(), &self.quarantined).map_err(|error| match error {
            PackageError::InvalidDigest => fault(AuthorityFault::Invalid),
            _ => fault(AuthorityFault::MissingAsset),
        })?;
        drop(source);
        Ok(snapshot)
    }

    // ----- save and export ---------------------------------------------------------------

    /// Says that this session, opened from memory or an import, came from the file at `path`, which held `bytes`: from
    /// now on `path` is the file [`Session::save`] writes and [`Session::save_to`] compares (the Viewer reads a file
    /// whole and opens the bytes). In-memory content bounds the work; nothing is read from disk here.
    pub fn expect_on_disk(&mut self, path: &Path, bytes: &[u8]) -> Result<(), SessionError> {
        self.origin_disk = Some(fingerprint_bytes(bytes)?);
        self.origin = Some(path.to_path_buf());
        Ok(())
    }

    /// Saves to the path the session was opened from; [`Session::save_to`] says when it refuses.
    pub fn save(&mut self, cancel: &CancellationToken) -> Result<SaveReceipt, Failed> {
        match self.origin.clone() {
            Some(path) => self.save_to(&path, cancel),
            None => {
                let result = Err(SessionError::NoDestination);
                self.settle(result, |receipt: &mut SaveReceipt, report| {
                    receipt.report = report
                })
            }
        }
    }

    /// Atomically saves the current revision to `path` (last-good destination stays intact on any
    /// failure), then re-reads the destination's manifest to confirm the revision landed.
    ///
    /// When `path` is the file this session opened or last saved, it must still hold what the session
    /// read or wrote: otherwise `destination_changed` or `destination_missing`. Any other `path` is
    /// replaced if it exists, as the caller named it; [`Session::save_new`] refuses instead. After a
    /// refusal the session keeps its edits and [`SessionError::recovery`] names the way out. Module
    /// `save_guard` says what is closed against other processes and what is not.
    pub fn save_to(
        &mut self,
        path: &Path,
        cancel: &CancellationToken,
    ) -> Result<SaveReceipt, Failed> {
        let expect = match (&self.origin, &self.origin_disk) {
            (Some(origin), Some(disk)) if same_destination(origin, path) => Expect::Unchanged(disk.clone()),
            _ => Expect::Anything,
        };
        let result = self.save_inner(path, expect, cancel);
        self.settle(result, |receipt, report| receipt.report = report)
    }

    /// [`Session::save_to`] that refuses `destination_exists` when anything is at `path`, so two
    /// writers creating one new file cannot replace each other.
    pub fn save_new(
        &mut self,
        path: &Path,
        cancel: &CancellationToken,
    ) -> Result<SaveReceipt, Failed> {
        let result = self.save_inner(path, Expect::Absent, cancel);
        self.settle(result, |receipt, report| receipt.report = report)
    }

    /// [`Session::save_to`] without the compare: the explicit overwrite after `destination_changed`
    /// or `destination_missing`. The other writer's file is lost by the caller's own decision.
    pub fn save_replacing(
        &mut self,
        path: &Path,
        cancel: &CancellationToken,
    ) -> Result<SaveReceipt, Failed> {
        let result = self.save_inner(path, Expect::Anything, cancel);
        self.settle(result, |receipt, report| receipt.report = report)
    }

    /// [`Session::save_to`] writing `bytes` as the document entry `token` in place of the held one (lane
    /// SMB-DS-VARIABLES-AUTHOR-1, lead ruling P3 2026-11-13: the saved, pruned form of an entry the session
    /// keeps whole for its undo). The package gets a COPY of the held entries with that token's entry
    /// replaced under the name rule of [`Session::set_document_entry`]; the session's own entries are never
    /// touched, so a refused, failed or canceled save leaves the session as it was (the same atomic write
    /// path, the same compare as `save_to`). After the save the session is clean, also when the written entry
    /// differs from the held one (lead ruling Q3: the difference is undo-reachable history, which is never
    /// saved). Refused like `set_document_entry` before anything is written: an unknown
    /// token is `unsafe_name`; all entries above `max_entry_bytes` `total_too_large`; a validated sequence
    /// token's bytes must validate.
    pub fn save_to_with_entry(
        &mut self,
        path: &Path,
        token: &str,
        bytes: Vec<u8>,
        cancel: &CancellationToken,
    ) -> Result<SaveReceipt, Failed> {
        let result = self.save_with_entry_inner(path, token, bytes, cancel);
        self.settle(result, |receipt, report| receipt.report = report)
    }

    fn save_with_entry_inner(
        &mut self,
        path: &Path,
        token: &str,
        bytes: Vec<u8>,
        cancel: &CancellationToken,
    ) -> Result<SaveReceipt, SessionError> {
        cancel.check().map_err(|_| SessionError::Canceled)?;
        let token = *DOCUMENT_ENTRY_TOKENS
            .iter()
            .find(|t| **t == token)
            .ok_or(SessionError::Package(PackageError::UnsafeName))?;
        if !self.document_entry_fits(token, bytes.len()) {
            return Err(SessionError::Package(PackageError::TotalTooLarge));
        }
        if sequence_records::validated_token(token) {
            if !self.pending_keys().is_empty() {
                return Err(SessionError::ReconciliationRequired);
            }
            sequence_records::check_entry(token, &bytes, self.snapshot.document(), self.config.budgets.folio(), cancel)?;
        }
        let sha256_hex = sha256_hex_of(&bytes);
        let mut held: Vec<Quarantined> = self
            .quarantined
            .iter()
            .filter(|q| document_entry(&q.name, &q.sha256_hex) != Some(token))
            .cloned()
            .collect();
        held.push(Quarantined {
            name: format!("{DOCUMENT_ENTRY_PREFIX}{token}.{sha256_hex}"),
            bytes,
            sha256_hex,
        });
        held.sort_by(|a, b| a.name.cmp(&b.name));
        let expect = match (&self.origin, &self.origin_disk) {
            (Some(origin), Some(disk)) if same_destination(origin, path) => Expect::Unchanged(disk.clone()),
            _ => Expect::Anything,
        };
        self.save_inner_with(path, expect, Some(&held), cancel)
    }

    /// The previews to write: only those that describe the revision being written. Host-supplied
    /// ones for this revision replace the source's; anything rendered for another revision is
    /// dropped and counted (second value).
    fn gather_previews(
        &self,
        cancel: &CancellationToken,
    ) -> Result<(Vec<PreviewImage>, usize), SessionError> {
        let revision = self.snapshot.document().revision;
        let mut images: Vec<PreviewImage> = Vec::new();
        let mut dropped = 0usize;
        let mut replaced = false;
        if let Some((rendered_for, supplied)) = &self.supplied_previews {
            if *rendered_for == revision {
                images.extend(supplied.iter().cloned());
                replaced = true;
            } else {
                dropped = dropped.saturating_add(supplied.len());
            }
        }
        if replaced || self.preview_revision != revision {
            dropped = dropped.saturating_add(self.preview_refs.len());
        } else {
            let mut reader = self.source.lock().unwrap_or_else(PoisonError::into_inner);
            for declared in &self.preview_refs {
                match reader.read_preview(&declared.name, cancel) {
                    Ok(image) => images.push(image),
                    Err(PackageError::Canceled) => return Err(SessionError::Canceled),
                    Err(_) => dropped = dropped.saturating_add(1),
                }
            }
        }
        Ok((images, dropped))
    }

    /// The writer only knows "asset absent"; the source knows why.
    fn writer_cause(assets: &LazyAssets<'_>, error: PackageError) -> SessionError {
        let cause = if matches!(error, PackageError::Asset(_)) {
            assets.take_failure().unwrap_or(error)
        } else {
            error
        };
        SessionError::from_package(cause)
    }

    fn write_options(&self) -> WriteOptions {
        WriteOptions {
            asset_codec: self.asset_codec,
            // A reference embedded in the source package stays embedded (the lazy source grants
            // exactly its own assets and staged bodies); every other one stays a link.
            embed_external: hsk_studio_package::EmbedExternal::Granted,
            ..WriteOptions::default()
        }
    }

    /// Serializes the current revision into memory (export only: a checkpoint is an in-memory
    /// package by contract). Asset bodies are pulled from the source package one at a time while
    /// the writer needs them.
    fn build_package(&self, cancel: &CancellationToken) -> Result<Built, SessionError> {
        let (images, dropped) = self.gather_previews(cancel)?;
        let assets = LazyAssets::new(&self.source, &self.raw, &self.staged, cancel);
        let mut bytes = Vec::new();
        let receipt = write_package_with(
            &self.snapshot,
            &assets,
            &Extras {
                quarantined: &self.quarantined,
                previews: &images,
            },
            &self.write_options(),
            &self.config.budgets.limits,
            cancel,
            &mut bytes,
        )
        .map_err(|error| Self::writer_cause(&assets, error))?;
        Ok(Built {
            bytes,
            receipt,
            previews_written: images.len(),
            previews_dropped: dropped,
        })
    }

    /// Supplies fresh preview images rendered by the host for `rendered_for_revision`, which must
    /// be the current document revision. They replace the previews in the source package the
    /// next time the session saves or exports at that revision; if the document is edited
    /// first they no longer describe it and are dropped (and counted) instead of written.
    pub fn set_previews(
        &mut self,
        rendered_for_revision: u64,
        images: Vec<PreviewImage>,
        cancel: &CancellationToken,
    ) -> Result<PreviewReceipt, Failed> {
        let result = self.set_previews_inner(rendered_for_revision, images, cancel);
        self.settle(result, |receipt, report| receipt.report = report)
    }

    fn set_previews_inner(
        &mut self,
        rendered_for: u64,
        images: Vec<PreviewImage>,
        cancel: &CancellationToken,
    ) -> Result<PreviewReceipt, SessionError> {
        cancel.check().map_err(|_| SessionError::Canceled)?;
        self.check_grant(Action::Save)?;
        let current = self.snapshot.document().revision;
        if rendered_for != current {
            return Err(SessionError::StaleRevision {
                expected: rendered_for,
                current,
            });
        }
        let limits = self.config.budgets.limits;
        if images.len() > MAX_SUPPLIED_PREVIEWS {
            return Err(SessionError::Package(PackageError::TooManyEntries));
        }
        let mismatch = || SessionError::Package(PackageError::PreviewMismatch);
        let dimension_ok = |d: u32| (1..=limits.max_preview_dimension).contains(&d);
        let (mut seen, mut total) = (BTreeSet::new(), 0u64);
        for image in &images {
            cancel.check().map_err(|_| SessionError::Canceled)?;
            let info = &image.info;
            if !dimension_ok(info.width) || !dimension_ok(info.height) {
                return Err(mismatch());
            }
            let expected = info.byte_len();
            let color_ok = (1..=64).contains(&info.color.len())
                && info
                    .color
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'));
            if expected > limits.max_preview_bytes
                || image.pixels.len() as u64 != expected
                || !color_ok
                || !seen.insert(sha256_hex_of(&image.pixels))
            {
                return Err(mismatch());
            }
            // The running aggregate is checked as it grows, before anything is kept.
            total = total
                .checked_add(expected)
                .filter(|sum| *sum <= limits.max_entry_bytes)
                .ok_or(SessionError::Package(PackageError::TotalTooLarge))?;
        }
        let accepted = images.len();
        self.supplied_previews = Some((current, images));
        Ok(PreviewReceipt {
            revision: current,
            accepted,
            bytes: total,
            report: ReportStatus::Unaddressed,
        })
    }

    fn save_inner(
        &mut self,
        path: &Path,
        expect: Expect,
        cancel: &CancellationToken,
    ) -> Result<SaveReceipt, SessionError> {
        self.save_inner_with(path, expect, None, cancel)
    }

    /// [`Self::save_inner`] writing `held` (when given) as the entries kept beside the document instead
    /// of the session's own (`save_to_with_entry`); everything else is the same save.
    fn save_inner_with(
        &mut self,
        path: &Path,
        expect: Expect,
        held: Option<&[Quarantined]>,
        cancel: &CancellationToken,
    ) -> Result<SaveReceipt, SessionError> {
        cancel.check().map_err(|_| SessionError::Canceled)?;
        self.check_grant(Action::Save)?;
        let mut guard = GuardedFs::new(expect, self.config.save_lock_wait, cancel);
        guard.precheck(path)?;
        let limits = self.config.budgets.limits;
        let (images, previews_dropped) = self.gather_previews(cancel)?;
        // Streamed: raw assets flow from the source file into the temp file through one bounded
        // chunk (hash- and length-verified on the way), so peak memory does not grow with the
        // assets. The package re-verifies the finished temp from disk before the atomic replace; the
        // guard compares the destination under its lock just before that replace.
        let assets = LazyAssets::new(&self.source, &self.raw, &self.staged, cancel);
        let written = save_atomic_streaming_with(
            &mut guard,
            path,
            &StreamSave {
                doc: &self.snapshot,
                assets: &assets,
                extras: Extras {
                    quarantined: held.unwrap_or(&self.quarantined),
                    previews: &images,
                },
                options: self.write_options(),
            },
            &limits,
            cancel,
        )
        .map_err(|error| guard.refusal_for(path).unwrap_or_else(|| Self::writer_cause(&assets, error)))?;
        // The rename has landed: from here this file is what the next save compares against, also
        // if the reopen below fails.
        self.origin = Some(path.to_path_buf());
        self.origin_disk = guard.landed.take();
        // The new file holds only the tiles the document references; tiles a pixel edit replaced
        // stay readable for undo/redo by moving into the staged set before the source changes.
        self.retain_replaced_assets(cancel);
        let revision = self.snapshot.document().revision;
        let (landed, landed_raw) = File::open(path)
            .map_err(|e| SessionError::Io(e.kind()))
            .and_then(|file| {
                let (for_reader, raw) =
                    Handle::pair(Box::new(file), Arc::clone(&self.source_bytes));
                PackageReader::open(for_reader, &limits, cancel)
                    .map(|reader| (reader, raw))
                    .map_err(SessionError::from_package)
            })?;
        if landed.manifest().revision != revision
            || landed.manifest().document_id != self.snapshot.document().document_id
        {
            return Err(SessionError::VerifyMismatch);
        }
        // The file just written is the source from now on (and the old one is released); the
        // previews it holds describe exactly this revision.
        self.preview_refs = landed.previews();
        self.preview_revision = revision;
        self.supplied_previews = None;
        *self
            .source
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner) = landed;
        self.raw = landed_raw;
        self.saved_revision = Some(revision);
        self.entries_changed = false;
        // Releases the lock: everything from the compare to this reopen ran under it.
        drop(guard);
        Ok(SaveReceipt {
            revision,
            entries: written.entries,
            bytes_written: written.bytes_written,
            quarantined_preserved: self.quarantined.len().saturating_sub(self.imports.len()),
            imports_preserved: self.imports.len(),
            previews_preserved: images.len(),
            previews_dropped,
            report: ReportStatus::Unaddressed,
        })
    }

    /// Writes the current revision to memory and re-reads it with the package reader before
    /// returning it, so the receipt names the exact immutable revision it carries (test
    /// `export_checkpoint_is_verified_and_previews_follow_the_revision`).
    pub fn export_checkpoint(&mut self, cancel: &CancellationToken) -> Result<Checkpoint, Failed> {
        let result = self.export_inner(cancel);
        self.settle(result, |checkpoint, report| checkpoint.report = report)
    }

    fn export_inner(&self, cancel: &CancellationToken) -> Result<Checkpoint, SessionError> {
        cancel.check().map_err(|_| SessionError::Canceled)?;
        self.check_grant(Action::Export)?;
        let built = self.build_package(cancel)?;
        let revision = self.snapshot.document().revision;
        let reread = read_package(
            &built.bytes,
            &self.config.budgets.limits,
            self.config.budgets.folio(),
            &*self.ports.resolver,
            cancel,
        )
        .map_err(SessionError::from_package)?;
        let same = reread
            .snapshot()
            .is_some_and(|s| s.encoded_bytes() == self.snapshot.encoded_bytes())
            && reread.manifest.revision == revision
            && reread.imports == self.imports
            && reread.quarantined.len() == self.quarantined.len()
            && {
                let digests = |q: &[Quarantined]| -> BTreeSet<(String, String)> {
                    q.iter()
                        .map(|e| (e.name.clone(), e.sha256_hex.clone()))
                        .collect()
                };
                digests(&reread.quarantined) == digests(&self.quarantined)
            }
            && reread.previews.len() == built.previews_written;
        if !same {
            return Err(SessionError::VerifyMismatch);
        }
        Ok(Checkpoint {
            revision,
            sha256_hex: sha256_hex_of(&built.bytes),
            entries: built.receipt.entries,
            quarantined_preserved: self.quarantined.len().saturating_sub(self.imports.len()),
            imports_preserved: self.imports.len(),
            previews_preserved: built.previews_written,
            previews_dropped: built.previews_dropped,
            bytes: built.bytes,
            report: ReportStatus::Unaddressed,
        })
    }

    // ----- bookkeeping -------------------------------------------------------------------

    /// Counts the operation, emits its single report and stores it as `last_report`.
    fn settle<T>(
        &mut self,
        result: Result<T, SessionError>,
        attach: impl FnOnce(&mut T, ReportStatus),
    ) -> Result<T, Failed> {
        self.settle_with(result, |_| Outcome::Success, attach)
    }

    fn settle_with<T>(
        &mut self,
        result: Result<T, SessionError>,
        ok_outcome: impl FnOnce(&T) -> Outcome,
        attach: impl FnOnce(&mut T, ReportStatus),
    ) -> Result<T, Failed> {
        self.settle_report(result, None, ok_outcome, attach)
    }

    /// [`Self::settle`] for a command: the report frame carries `context`'s correlation (R48 F-R48-6).
    fn settle_correlated<T>(
        &mut self,
        result: Result<T, SessionError>,
        context: &CommandContext,
        attach: impl FnOnce(&mut T, ReportStatus),
    ) -> Result<T, Failed> {
        let correlation = context.correlation().value();
        self.settle_report(result, Some(correlation), |_| Outcome::Success, attach)
    }

    /// Counts the operation and emits its one report under `correlation` (the operation counter
    /// when `None`).
    fn settle_report<T>(
        &mut self,
        result: Result<T, SessionError>,
        correlation: Option<u64>,
        ok_outcome: impl FnOnce(&T) -> Outcome,
        attach: impl FnOnce(&mut T, ReportStatus),
    ) -> Result<T, Failed> {
        self.operations = self.operations.saturating_add(1);
        let outcome = match &result {
            Ok(value) => ok_outcome(value),
            Err(error) => error.outcome(),
        };
        let report = emit_report(
            &mut *self.ports.sink,
            correlation.unwrap_or(self.operations),
            self.snapshot.document().revision,
            Some(&self.resource),
            &self.config.actor,
            outcome,
        );
        self.last_report = report;
        match result {
            Ok(mut value) => {
                attach(&mut value, report);
                Ok(value)
            }
            Err(error) => Err(Failed { error, report }),
        }
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    /// True when every tile the document references (raster and mask) is in the source package
    /// or staged.
    fn assets_available(&self, document: &StudioDocument) -> bool {
        let reader = self.source.lock().unwrap_or_else(PoisonError::into_inner);
        let manifest = reader.manifest();
        let Ok(digests) = referenced_digests(document, &self.quarantined) else {
            return false;
        };
        digests.iter().all(|digest| {
            self.staged.contains_key(digest)
                || manifest.entries.iter().any(|e| {
                    e.kind == hsk_studio_package::EntryKind::Asset
                        && e.name.strip_prefix(hsk_studio_package::ASSET_PREFIX)
                            == Some(digest.as_str())
                })
        })
    }

    /// Stages the body of a new tile (a pixel edit) and returns its sha256 identity for a tile
    /// reference. Nothing in the document changes until a chronicle `tiles` write names it; save
    /// and checkpoint then write it. Bounded: one body at most the package's `max_entry_bytes`,
    /// all staged bodies at most [`MAX_STAGED_BYTES`] (`entry_too_large` / `total_too_large`).
    /// Staging the same bytes twice keeps one copy.
    pub fn stage_tile(
        &mut self,
        bytes: Vec<u8>,
        cancel: &CancellationToken,
    ) -> Result<folio::ContentDigest, SessionError> {
        cancel.check().map_err(|_| SessionError::Canceled)?;
        let len = bytes.len() as u64;
        if len > self.config.budgets.limits.max_entry_bytes {
            return Err(SessionError::Package(PackageError::EntryTooLarge));
        }
        let digest = sha256_hex_of(&bytes);
        if !self.staged.contains_key(&digest) {
            let total = self
                .staged_bytes
                .checked_add(len)
                .filter(|total| *total <= MAX_STAGED_BYTES)
                .ok_or(SessionError::Package(PackageError::TotalTooLarge))?;
            self.staged.insert(digest.clone(), bytes);
            self.staged_bytes = total;
        }
        Ok(folio::ContentDigest {
            algorithm: "sha256".into(),
            digest,
        })
    }

    /// The bytes of one tile asset: staged first, else read from the source package
    /// (hash-verified by the package reader). For viewers and editors that need pixels.
    pub fn tile_bytes(
        &self,
        digest: &folio::ContentDigest,
        cancel: &CancellationToken,
    ) -> Result<Vec<u8>, SessionError> {
        cancel.check().map_err(|_| SessionError::Canceled)?;
        if digest.algorithm != "sha256" {
            return Err(SessionError::Package(PackageError::InvalidDigest));
        }
        if let Some(bytes) = self.staged.get(&digest.digest) {
            return Ok(bytes.clone());
        }
        let mut reader = self.source.lock().unwrap_or_else(PoisonError::into_inner);
        reader
            .read_asset(&digest.digest, cancel)
            .map_err(SessionError::from_package)
    }

    /// Render-ready view of the current revision: the snapshot plus the bytes of every tile it
    /// references (raster and mask), keyed by sha256 hex, so a viewer needs no package decoding of
    /// its own. Bodies are read one at a time from the source (or staged); the map is the
    /// caller's to keep or drop.
    pub fn render_assets(
        &self,
        cancel: &CancellationToken,
    ) -> Result<BTreeMap<String, Vec<u8>>, SessionError> {
        let mut out = BTreeMap::new();
        for digest in referenced_digests(self.snapshot.document(), &self.quarantined)
            .map_err(SessionError::from_package)?
        {
            let reference = folio::ContentDigest {
                algorithm: "sha256".into(),
                digest,
            };
            let bytes = self.tile_bytes(&reference, cancel)?;
            out.insert(reference.digest, bytes);
        }
        Ok(out)
    }

    /// Copies every asset of the current source that the document no longer references (tiles a
    /// pixel edit replaced) into the staged set, up to [`MAX_STAGED_BYTES`], so an inverse that
    /// brings such a tile back still finds its bytes after the source is replaced by a save.
    /// Best effort: an asset that cannot be read or does not fit is left out, and an undo naming
    /// it is then refused `missing_asset` (never a broken save).
    fn retain_replaced_assets(&mut self, cancel: &CancellationToken) {
        let Ok(referenced) = referenced_digests(self.snapshot.document(), &self.quarantined) else {
            return;
        };
        let Ok(embedded) =
            hsk_studio_package::embeddable_digests(self.snapshot.document(), &self.quarantined)
        else {
            return;
        };
        let embedded: Vec<String> = embedded.into_iter().map(|(digest, _)| digest).collect();
        // Embedded external bodies (media, stored text) stay in the source; they are not replaced.
        let referenced: BTreeSet<&str> =
            referenced.iter().chain(&embedded).map(String::as_str).collect();
        let mut reader = self.source.lock().unwrap_or_else(PoisonError::into_inner);
        let replaced: Vec<String> = reader
            .manifest()
            .entries
            .iter()
            .filter(|e| e.kind == hsk_studio_package::EntryKind::Asset)
            .filter_map(|e| e.name.strip_prefix(hsk_studio_package::ASSET_PREFIX))
            .filter(|hex| !referenced.contains(hex) && !self.staged.contains_key(*hex))
            .map(str::to_owned)
            .collect();
        for hex in replaced {
            let Ok(bytes) = reader.read_asset(&hex, cancel) else {
                continue;
            };
            let Some(total) = self
                .staged_bytes
                .checked_add(bytes.len() as u64)
                .filter(|t| *t <= MAX_STAGED_BYTES)
            else {
                continue;
            };
            self.staged.insert(hex, bytes);
            self.staged_bytes = total;
        }
    }

    /// The bytes of the document entry `token` (`studio/<token>.<sha256>`, one of
    /// [`DOCUMENT_ENTRY_TOKENS`]) the session holds, if any.
    pub fn document_entry(&self, token: &str) -> Option<&[u8]> {
        self.quarantined
            .iter()
            .find(|q| document_entry(&q.name, &q.sha256_hex) == Some(token))
            .map(|q| q.bytes.as_slice())
    }

    /// Sets (`Some`) or removes (`None`) the document entry `token`: state that belongs to the
    /// document but is not a Folio record (lane SMB-HARNESS-UI-3: the active selection, text
    /// stories and styles). The package carries it as the opaque entry `studio/<token>.<sha256>`;
    /// every save and checkpoint writes it, a reopen holds it again without a loss note (test
    /// `document_entries_save_reopen_and_stay_bounded`). Not undoable and not a revision: the
    /// session is dirty until the next save. Refusals change nothing: an unknown token is
    /// `unsafe_name`; all opaque entries together above `limits.max_entry_bytes` (the bound a
    /// reopen enforces) is `total_too_large`. Bytes stored under the `sequence_settings`,
    /// `sequence_presets`, `track_display` and `media_markers` tokens must parse and validate (module
    /// `sequence_records`); they replace
    /// every entry of the token, an invalid one included, and storing one while a commit is pending is
    /// `reconciliation_required`.
    pub fn set_document_entry(
        &mut self,
        token: &str,
        bytes: Option<Vec<u8>>,
        cancel: &CancellationToken,
    ) -> Result<(), SessionError> {
        cancel.check().map_err(|_| SessionError::Canceled)?;
        let token = *DOCUMENT_ENTRY_TOKENS
            .iter()
            .find(|t| **t == token)
            .ok_or(SessionError::Package(PackageError::UnsafeName))?;
        if let Some(body) = &bytes
            && !self.document_entry_fits(token, body.len())
        {
            return Err(SessionError::Package(PackageError::TotalTooLarge));
        }
        if let Some(body) = &bytes
            && sequence_records::validated_token(token)
        {
            if !self.pending_keys().is_empty() {
                return Err(SessionError::ReconciliationRequired);
            }
            sequence_records::check_entry(token, body, self.snapshot.document(), self.config.budgets.folio(), cancel)?;
        }
        self.put_document_entry(token, bytes);
        Ok(())
    }

    /// What this session removed (module `sequence_records`).
    pub(crate) fn removed_sequences(&self) -> &RemovedSequences {
        &self.removed
    }

    /// The folio budget of this session.
    pub(crate) fn folio_budget(&self) -> folio::Budget {
        self.config.budgets.folio()
    }

    /// Every entry the session holds beside the document.
    pub(crate) fn held_entries(&self) -> &[Quarantined] {
        &self.quarantined
    }

    /// Whether a `len`-byte body for `token` keeps all opaque entries within `max_entry_bytes`.
    fn document_entry_fits(&self, token: &str, len: usize) -> bool {
        let others: u64 = self
            .quarantined
            .iter()
            .filter(|q| document_entry(&q.name, &q.sha256_hex) != Some(token))
            .map(|q| q.bytes.len() as u64)
            .fold(0u64, u64::saturating_add);
        others.saturating_add(len as u64) <= self.config.budgets.limits.max_entry_bytes
    }

    /// Whether `writes` together keep all opaque entries within `max_entry_bytes`.
    fn document_entries_fit(&self, writes: &EntryWrite) -> bool {
        let written = |q: &Quarantined| {
            document_entry(&q.name, &q.sha256_hex).is_some_and(|token| writes.iter().any(|(t, _)| *t == token))
        };
        let others = self
            .quarantined
            .iter()
            .filter(|q| !written(q))
            .map(|q| q.bytes.len() as u64)
            .fold(0u64, u64::saturating_add);
        let bodies = writes
            .iter()
            .filter_map(|(_, body)| body.as_ref())
            .map(|body| body.len() as u64)
            .fold(0u64, u64::saturating_add);
        others.saturating_add(bodies) <= self.config.budgets.limits.max_entry_bytes
    }

    /// Publishes checked entry writes that travel with a successor (multicam and sequence-records
    /// steps).
    fn publish_entry(&mut self, entry: EntryWrite) {
        for (token, bytes) in entry {
            self.put_document_entry(token, bytes);
        }
    }

    /// Stores or removes the entry `token` (already a known token, size already checked). The loss
    /// note of a replaced sequence entry goes with it: it named an entry the session no longer holds.
    fn put_document_entry(&mut self, token: &str, bytes: Option<Vec<u8>>) {
        if sequence_records::noted_token(token) {
            let held = &self.quarantined;
            let replaced = |name: &str| {
                held.iter().any(|q| q.name == name && document_entry(&q.name, &q.sha256_hex) == Some(token))
            };
            self.loss.retain(|note| !replaced(&note.name));
        }
        self.quarantined
            .retain(|q| document_entry(&q.name, &q.sha256_hex) != Some(token));
        if let Some(body) = bytes {
            let sha256_hex = sha256_hex_of(&body);
            self.quarantined.push(Quarantined {
                name: format!("{DOCUMENT_ENTRY_PREFIX}{token}.{sha256_hex}"),
                bytes: body,
                sha256_hex,
            });
            self.quarantined.sort_by(|a, b| a.name.cmp(&b.name));
        }
        self.entries_changed = true;
    }

    /// Bytes currently staged by [`Session::stage_tile`].
    pub fn staged_bytes(&self) -> u64 {
        self.staged_bytes
    }

    pub fn document_revision(&self) -> u64 {
        self.snapshot.document().revision
    }

    /// Per-property revision vector (starts at 0 for every editable property at open).
    pub fn revisions(&self) -> &[RevisionEntry] {
        &self.revisions
    }

    /// The most entries the revision vector may hold before chronicle refuses every proposal
    /// `budget_exceeded` (`Budgets::chronicle.revisions`), for a caller that decides when to call
    /// [`Session::retire_revisions`].
    pub fn revision_budget(&self) -> usize {
        self.config.budgets.chronicle.revisions
    }

    /// Sets that budget for the proposals from now on (the caller declares its budgets, [STU-CON-026]);
    /// a vector already over it is refused `budget_exceeded` until entries are retired. Nothing else
    /// changes. Test: hsk-studio-harness-core tests/run_revision_retirement.rs.
    pub fn set_revision_budget(&mut self, revisions: usize) {
        self.config.budgets.chronicle.revisions = revisions;
    }

    /// Drop addresses absent from both the live document and the caller's retained history.
    /// The caller supplies node ids reachable through undo, redo and any other held inverses.
    /// No document edit or receipt. Pending commits pin vector indices until reconciliation.
    pub fn retire_revisions(&mut self, reachable: &BTreeSet<String>) -> usize {
        if self.receipts.values().any(|entry| matches!(entry.state, EntryState::Pending(_))) {
            return 0;
        }
        let doc = self.snapshot.document();
        let live: BTreeSet<&str> = doc.layers.iter().map(|l| l.layer_id.as_str())
            .chain(doc.artboards.iter().map(|a| a.artboard_id.as_str()))
            .chain(doc.page_spreads.iter().map(|p| p.page_spread_id.as_str()))
            .collect();
        let before = self.revisions.len();
        self.revisions.retain(|entry| {
            let id = entry.address.target.node_id.as_str();
            live.contains(id) || reachable.contains(id)
        });
        before.saturating_sub(self.revisions.len())
    }

    /// Stack parent and index (0 = bottom-most) of a layer of the current revision, as chronicle's
    /// `placement` property reads it; `None` for an absent or unstacked layer.
    pub fn layer_placement(&self, layer_id: &str) -> Option<(folio::Parent, u64)> {
        chronicle::placement(self.snapshot.document(), layer_id)
    }

    pub fn actor(&self) -> &ActorContext {
        &self.config.actor
    }

    pub fn epoch(&self) -> u64 {
        self.config.epoch
    }

    pub fn origin(&self) -> Option<&Path> {
        self.origin.as_deref()
    }

    pub fn is_dirty(&self) -> bool {
        self.entries_changed || self.saved_revision != Some(self.snapshot.document().revision)
    }

    pub fn is_closed(&self) -> bool {
        self.closed
    }

    /// Typed import entries of the opened package (`import/<records|receipt|original>.<sha256>`),
    /// carried verbatim through save and checkpoint and not reported by [`Session::loss`].
    pub fn imports(&self) -> &[ImportRef] {
        &self.imports
    }

    /// Verified bytes of the first matching typed import, as in `Opened::import_bytes`.
    /// Import entries stay immutable through edits, saves and checkpoints.
    pub fn import_bytes(&self, role: hsk_studio_package::ImportRole) -> Option<&[u8]> {
        let reference = self.imports.iter().find(|e| e.role == role)?;
        self.quarantined.iter().find(|q| q.name == reference.name).map(|q| q.bytes.as_slice())
    }

    /// Entries the package kept verbatim or could not import (opaque / unlisted).
    pub fn loss(&self) -> &[LossNote] {
        &self.loss
    }

    /// Every reference of the current revision to data outside the document JSON (timeline media,
    /// stored story text, import-original parts, primitives, colour profiles, LUTs, fonts,
    /// composition audio) with its link state against this session's resolver and source package
    /// (embedded = the source carries or the session staged its bytes), and the relink data
    /// (handle, content hash, location). Lane SMB-PACKAGE-COMPLETENESS.
    pub fn externals(&self) -> Result<Vec<hsk_studio_package::ExternalRef>, SessionError> {
        let reader = self.source.lock().unwrap_or_else(PoisonError::into_inner);
        let manifest = reader.manifest();
        let present = |d: &str| {
            self.staged.contains_key(d)
                || manifest.entries.iter().any(|e| {
                    e.kind == hsk_studio_package::EntryKind::Asset
                        && e.name.strip_prefix(hsk_studio_package::ASSET_PREFIX) == Some(d)
                })
        };
        let linked = self
            .origin
            .as_deref()
            .and_then(|p| p.parent())
            .map(|dir| hsk_studio_package::LinkedFileResolver::new(&*self.ports.resolver, dir));
        let resolver: &dyn Resolver = match &linked {
            Some(l) => l,
            None => &*self.ports.resolver,
        };
        hsk_studio_package::external_references(
            self.snapshot.document(),
            &self.quarantined,
            &present,
            resolver,
        )
        .map_err(SessionError::from_package)
    }

    /// Operations performed, counting the open.
    pub fn operations(&self) -> u64 {
        self.operations
    }

    pub fn last_report(&self) -> ReportStatus {
        self.last_report
    }

    /// Idempotency receipts held (committed and pending).
    pub fn receipt_count(&self) -> usize {
        self.receipts.len()
    }

    /// Keys whose commit outcome is still unknown.
    pub fn pending(&self) -> Vec<String> {
        self.pending_keys()
    }

    pub fn providers(&self) -> &ProviderRegistry {
        &self.ports.providers
    }

    pub fn providers_mut(&mut self) -> &mut ProviderRegistry {
        &mut self.ports.providers
    }

    /// Total bytes read from the package source so far (open verification, on-demand asset and
    /// preview reads, post-save verification). An edit reads none.
    pub fn source_bytes_read(&self) -> u64 {
        self.source_bytes.load(Ordering::Relaxed)
    }

    /// Bytes the session itself keeps resident: the document, preserved unknown entries and
    /// host-supplied previews. Asset and source preview bodies are not part of it (test
    /// `lazy_source_holds_no_assets_and_save_streams_them_on_demand`).
    pub fn resident_bytes(&self) -> u64 {
        let quarantined: usize = self.quarantined.iter().map(|q| q.bytes.len()).sum();
        let supplied: usize = self
            .supplied_previews
            .iter()
            .flat_map(|(_, images)| images)
            .map(|image| image.pixels.len())
            .sum();
        ((self.snapshot.encoded_bytes().len())
            .saturating_add(quarantined)
            .saturating_add(supplied) as u64)
            .saturating_add(self.staged_bytes)
    }
}
