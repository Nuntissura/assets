//! Lane SMB-PR-TIMELINE-FIXES-1: two validator findings, ported from their probes with the finding's
//! expected behaviour as the assertion.
//!
//! - F-R56-12 (probe `r56_m7_group_move_keeps_a_transition_between_its_members`, [STU-VID-029] group): a
//!   group move of both clips of a transition keeps it with a known source length and dropped it with an
//!   unknown one, though the cut does not change. Oracle: the moved sequence keeps the record and lists no
//!   drop for either extent; a move of one clip alone still ends it; undo restores the sequence.
//! - F-PR59-2 (probe `r59_c5_next_marker_at_the_end`, [STU-VID-035] "to a marker"): Next Marker stuck on a
//!   reversed audio in point at the sequence's end and on a marker off the frame grid. Oracle: the
//!   playhead as the program monitor holds it, `PlaybackScheduler::scrub` to the tick the read answers:
//!   every press moves the playhead or answers none, never the same position. A work area clamps the
//!   playhead the same way at its bounds (V4-06 sibling, same class).
use hsk_studio_accord::{CancellationToken, Ticks};
use hsk_studio_folio::*;
use hsk_studio_pulse::*;

/// 25 fps ticks per frame (STU-VID-013).
const F: u64 = 10_160_640_000;
const SEQ: &str = "seq-main";

fn token() -> CancellationToken {
    CancellationToken::default()
}
fn id(prefix: &str, n: u32) -> String {
    format!("{prefix}-019abcde-0000-7000-8000-{n:012x}")
}
fn cid(n: u32) -> String {
    id("SCLP", n)
}

struct Media;
impl Resolver for Media {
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
        true
    }
    fn media(&self, _: &str, _: &ContentDigest) -> Resolution {
        Resolution::Available
    }
}

struct Extent(Option<u64>);
impl SourceExtents for Extent {
    fn extent(&self, _: &ClipSource) -> Option<Ticks> {
        self.0.map(Ticks::new)
    }
}

/// Source `[source_in, source_out)` at timeline `start` for `duration` ticks, unit speed.
fn clip(n: u32, source_in: u64, source_out: u64, start: u64, duration: u64) -> StudioClip {
    StudioClip {
        schema_id: ClipSchema::V1,
        clip_id: cid(n),
        source_ref: ClipSource::Media {
            artifact_manifest_id: format!("manifest-{n}"),
            content_digest: ContentDigest { algorithm: "sha256".into(), digest: "abc123".into() },
            asset_id: None,
        },
        source_in: Ticks::new(source_in),
        source_out: Ticks::new(source_out),
        timeline_start: Ticks::new(start),
        duration: Ticks::new(duration),
        speed: Speed::UNIT,
        enabled: true,
        link_group: None,
        markers: Vec::new(),
        transitions: ClipTransitions::default(),
        retime: ClipRetime::default(),
    }
}
/// A clip `frames` long at frame `start`, reading its source from frame 0.
fn fclip(n: u32, start: u64, frames: u64) -> StudioClip {
    clip(n, 0, frames * F, start * F, frames * F)
}
/// Source frames `[si, so)` at timeline frame `start`, at `num / den`.
fn sped(n: u32, si: u64, so: u64, start: u64, num: i64, den: u64) -> StudioClip {
    let mut c = clip(n, si * F, so * F, start * F, (so - si) * F * den / num.unsigned_abs());
    c.speed = Speed { numerator: num, denominator: den };
    c
}
fn point(n: u32, at: u64) -> StudioMarker {
    StudioMarker { marker_id: format!("mk-{n}"), name: "clap".into(), comment: String::new(), color: LabelColor::Rose, start: Ticks::new(at), duration: Ticks::new(0), role: None }
}
fn track(n: u32, kind: TrackKind, clips: Vec<StudioClip>) -> StudioTrack {
    StudioTrack {
        schema_id: TrackSchema::V1,
        track_id: id("STRK", n),
        kind,
        index: 0,
        name: format!("track-{n}"),
        enabled: true,
        locked: false,
        sync_locked: true,
        targeted: true,
        muted: false,
        soloed: false,
        volume: 1.0,
        pan: 0.0,
        clips,
    }
}
fn sequence(tracks: Vec<StudioTrack>) -> StudioSequence {
    let end = tracks.iter().flat_map(|t| t.clips.iter()).map(|c| c.timeline_start.value() + c.duration.value()).max().unwrap_or(0);
    StudioSequence {
        schema_id: SequenceSchema::V1,
        sequence_id: SEQ.into(),
        name: "main".into(),
        frame_rate: SequenceFrameRate { ticks_per_frame: F },
        duration: Ticks::new(end),
        tracks,
        markers: Vec::new(),
        work_area: None,
    }
}
fn snapshot(tracks: Vec<StudioTrack>) -> Snapshot {
    let unassigned = || ProfileBinding::Unassigned(());
    let document = StudioDocument {
        schema_id: DocumentSchema::V1,
        document_id: id("SDOC", 1),
        revision: 3,
        geometry_unit: GeometryUnit::Px,
        colour_mode: 3,
        bits_per_channel: 8,
        working_space_rgb: unassigned(),
        working_space_cmyk: unassigned(),
        working_space_gray: unassigned(),
        working_space_spot: unassigned(),
        blending_space: unassigned(),
        artboards: vec![],
        page_spreads: vec![],
        layers: vec![],
        graph: StudioLayerGraph { schema_id: GraphSchema::V1, operations: vec![], edges: vec![], outputs: vec![] },
        sequences: vec![sequence(tracks)],
    };
    validate_document(document, Budget::default(), &token(), &Media).expect("fixture is a valid Folio document")
}
fn with_ctx<R>(extent: Option<u64>, f: impl FnOnce(&EditContext) -> R) -> R {
    let cancel = token();
    let extents = Extent(extent);
    f(&EditContext { budget: Budget::default(), resolver: &Media, extents: &extents, cancel: &cancel })
}
fn rev(s: &Snapshot) -> u64 {
    s.document().revision
}
fn find(s: &Snapshot, n: u32) -> StudioClip {
    s.document().sequences[0].tracks.iter().flat_map(|t| t.clips.iter()).find(|c| c.clip_id == cid(n)).expect("clip present").clone()
}
fn undo_restores(p: &EditProposal, original: &Snapshot) {
    let undo = with_ctx(Some(1000 * F), |ctx| plan_timeline_revert(p.snapshot(), SEQ, rev(p.snapshot()), p.inverse(), ctx)).expect("undo");
    assert_eq!(undo.snapshot().document().sequences, original.document().sequences, "undo restores the sequence");
}
fn group_move(s: &Snapshot, list: &[u32], frames: i64, extent: Option<u64>) -> EditProposal {
    let request = MoveClips { clip_ids: list.iter().map(|n| cid(*n)).collect(), delta: TickDelta::new(i128::from(frames) * i128::from(F)).unwrap(), linked: LinkedSelection::On };
    with_ctx(extent, |ctx| plan_move_clips(s, SEQ, rev(s), &request, ctx)).unwrap_or_else(|e| panic!("move {list:?} by {frames}F, extent {extent:?}: {}", e.code()))
}
fn tail_of(s: &Snapshot, n: u32) -> Option<String> {
    find(s, n).transitions.tail.map(|t| t.transition_id)
}

/// F-R56-12, port of `r56_m7_group_move_keeps_a_transition_between_its_members`: a group move of both clips
/// of a transition moves its cut and changes nothing it reads, so the transition stays whatever the source
/// length; a move of the incoming clip alone ends the cut and lists the drop. Undo restores both.
#[test]
fn a_group_move_of_both_clips_keeps_their_transition_whatever_the_extent_r56_m7() {
    let dissolve = TimelineTransition { schema_id: TransitionSchema::V1, transition_id: "tr-1".into(), transition_kind: "cross_dissolve".into(), duration: Ticks::new(2 * F), alignment: TransitionAlignment::CenteredOnCut, center_offset: 0, parameters: Vec::new(), repeat_end_frame: false };
    let mut outgoing = clip(1, 0, 10 * F, 0, 10 * F);
    outgoing.transitions.tail = Some(dissolve);
    let snap = snapshot(vec![track(1, TrackKind::Video, vec![outgoing, clip(2, 2 * F, 12 * F, 10 * F, 10 * F), fclip(5, 60, 5)])]);
    let mut wrong = Vec::new();
    for extent in [Some(1000 * F), None] {
        let both = group_move(&snap, &[1, 2], 5, extent);
        if !both.dropped_transitions().is_empty() || tail_of(both.snapshot(), 1).as_deref() != Some("tr-1") {
            wrong.push(format!("both moved, extent {extent:?}: dropped {:?}, tail {:?}", both.dropped_transitions(), tail_of(both.snapshot(), 1)));
        }
        assert_eq!((find(both.snapshot(), 1).timeline_start.value(), find(both.snapshot(), 2).timeline_start.value()), (5 * F, 15 * F), "extent {extent:?}");
        let one = group_move(&snap, &[2], 5, extent);
        assert_eq!(one.dropped_transitions(), ["tr-1"], "extent {extent:?}: the incoming clip alone leaves the cut");
        assert_eq!(tail_of(one.snapshot(), 1), None, "extent {extent:?}");
        undo_restores(&one, &snap);
        undo_restores(&both, &snap);
    }
    assert!(wrong.is_empty(), "a group move of both clips of a transition ends it: {wrong:#?}");
}

/// The Viewer's Next / Previous Marker as it runs: the read answers a tick and the program monitor's
/// scheduler scrubs there (`PlaybackScheduler::scrub`, the frame holding it, clamped into the play range).
/// From `from`, press until the read answers none; a press that leaves the playhead where it was is stuck.
fn presses(seq: &StudioSequence, from: Ticks, forward: bool) -> std::result::Result<Vec<u64>, String> {
    let clock = HeadlessClock::new(48_000);
    let mut s = PlaybackScheduler::new(seq, DropPolicy::DropLate).unwrap();
    s.scrub(from, &clock).unwrap();
    let mut path = vec![s.playhead().value()];
    for _ in 0..64 {
        let here = s.playhead();
        let read = if forward { next_marker(seq, here, &token()) } else { prev_marker(seq, here, &token()) };
        let Some(to) = read.unwrap() else { return Ok(path) };
        s.scrub(to, &clock).unwrap();
        let moved = if forward { s.playhead() > here } else { s.playhead() < here };
        if !moved {
            return Err(format!("{} from {:.3}F answers {:.3}F, the playhead stays at {:.3}F (path {:?})", if forward { "next" } else { "previous" }, fr(here), fr(to), fr(s.playhead()), path.iter().map(|t| *t as f64 / F as f64).collect::<Vec<_>>()));
        }
        path.push(s.playhead().value());
    }
    Err("no end in 64 presses".into())
}
fn fr(t: Ticks) -> f64 {
    t.value() as f64 / F as f64
}

/// F-PR59-2, port of `r59_c5_next_marker_at_the_end`, with the finding's other case (a marker off the frame
/// grid: forward 2x on audio) and the work area's bounds: every press moves the playhead or answers none.
#[test]
fn next_and_previous_marker_move_the_playhead_or_answer_none_r59_c5() {
    let mut stuck = Vec::new();
    // r59 c5: a reversed audio clip [2F, 26F) at -1, the clap on its in point: read at the clip's end, 26F,
    // the sequence's exclusive end (the mix plays that sample last), which the playhead never reaches.
    let mut c = sped(1, 2, 26, 2, -1, 1);
    c.markers.push(point(1, 2 * F));
    let end = sequence(vec![track(1, TrackKind::Audio, vec![c])]);
    assert_eq!(marker_spans(&end, &token()).unwrap()[0].1.start(), Ticks::new(26 * F), "the read the probe printed");
    assert_eq!(end.duration, Ticks::new(26 * F));
    // Forward 2x on audio: source 5F plays at 2F + 3F / 2 = 3.5F, off the frame grid.
    let mut c = sped(1, 2, 26, 2, 2, 1);
    c.markers.extend([point(1, 5 * F), point(2, 9 * F), point(3, 20 * F)]);
    let off_grid = sequence(vec![track(1, TrackKind::Audio, vec![c])]);
    assert_eq!(marker_spans(&off_grid, &token()).unwrap()[0].1.start(), Ticks::new(3 * F + F / 2), "off the frame grid");
    // A work area [5F, 15F) over a unit clip [0, 24F) with markers before, inside and after it.
    let mut c = sped(1, 0, 24, 0, 1, 1);
    c.markers.extend([point(1, F), point(2, 8 * F), point(3, 20 * F)]);
    let mut area = sequence(vec![track(1, TrackKind::Audio, vec![c])]);
    area.work_area = Some(WorkArea { start: Ticks::new(5 * F), end: Ticks::new(15 * F) });
    for (name, seq, from, forward) in [
        ("reversed in point at the end, from 25F", &end, 25 * F, true),
        ("reversed in point at the end, from 0", &end, 0, true),
        ("reversed in point at the end, back from 25F", &end, 25 * F, false),
        ("forward 2x off the grid, from 0", &off_grid, 0, true),
        ("forward 2x off the grid, back from the last frame", &off_grid, 13 * F, false),
        ("work area, from its start", &area, 5 * F, true),
        ("work area, back from its last frame", &area, 14 * F, false),
    ] {
        match presses(seq, Ticks::new(from), forward) {
            Ok(path) => println!("{name}: {:?}", path.iter().map(|t| *t as f64 / F as f64).collect::<Vec<_>>()),
            Err(e) => stuck.push(format!("{name}: {e}")),
        }
    }
    assert!(stuck.is_empty(), "a marker press leaves the playhead where it was: {stuck:#?}");
}

fn transition(id: &str, frames: u64, alignment: TransitionAlignment, repeat_end_frame: bool) -> TimelineTransition {
    TimelineTransition { schema_id: TransitionSchema::V1, transition_id: id.into(), transition_kind: "cross_dissolve".into(), duration: Ticks::new(frames * F), alignment, center_offset: 0, parameters: Vec::new(), repeat_end_frame }
}

/// Review F1 of 06485ee9 (lead ruling 2): a cut the group move leaves as it was keeps its transition against
/// an unknown source length only; a handle that is known and short still ends it. The incoming clip starts at
/// source 0, so the centred dissolve's head handle (1F) is known and missing whatever the source length; the
/// outgoing tail handle is the unknown one. Dropped and listed for the unknown extent as for the known one.
#[test]
fn a_group_move_ends_a_transition_whose_known_handle_is_short_r56_m7_f1() {
    let mut outgoing = clip(1, 0, 10 * F, 0, 10 * F);
    outgoing.transitions.tail = Some(transition("tr-1", 2, TransitionAlignment::CenteredOnCut, false));
    let snap = snapshot(vec![track(1, TrackKind::Video, vec![outgoing, clip(2, 0, 10 * F, 10 * F, 10 * F), fclip(5, 60, 5)])]);
    let mut wrong = Vec::new();
    for extent in [Some(1000 * F), None] {
        let handles = transition_handles(&snap.document().sequences[0], &cid(1), &Extent(extent)).unwrap();
        assert_eq!((handles.incoming_required, handles.incoming_available), (Ticks::new(F), Some(Ticks::new(0))), "extent {extent:?}: the head handle is known and short");
        let both = group_move(&snap, &[1, 2], 5, extent);
        if both.dropped_transitions() != ["tr-1"] || tail_of(both.snapshot(), 1).is_some() {
            wrong.push(format!("extent {extent:?}: dropped {:?}, tail {:?}", both.dropped_transitions(), tail_of(both.snapshot(), 1)));
        }
        undo_restores(&both, &snap);
    }
    assert!(wrong.is_empty(), "a transition with a known short handle outlives the group move: {wrong:#?}");
}

/// Review F3 of 06485ee9 (lead ruling 4): where two transitions overlap inside one clip, pruning keeps the
/// earlier and ends the later. The earlier one here sits on a cut the move leaves as it was and needs a tail
/// handle (unknown source length); the later one declares `repeat_end_frame` and plays whatever the length.
/// The same two stay and go for a known and an unknown source length.
#[test]
fn an_unchanged_cut_wins_over_a_later_overlapping_transition_as_pruning_rules_r56_m7_f3() {
    let mut first = clip(1, 0, 10 * F, 0, 10 * F);
    first.transitions.tail = Some(transition("tr-1", 6, TransitionAlignment::StartAtCut, false));
    let mut second = clip(2, 2 * F, 12 * F, 10 * F, 10 * F);
    second.transitions.tail = Some(transition("tr-2", 6, TransitionAlignment::EndAtCut, true));
    let snap = snapshot(vec![track(1, TrackKind::Video, vec![first, second, clip(3, 8 * F, 18 * F, 20 * F, 10 * F)])]);
    let seq = &snap.document().sequences[0];
    let (a, b) = (transition_placement(seq, &cid(1)).unwrap().span, transition_placement(seq, &cid(2)).unwrap().span);
    assert_eq!(((a.start().value(), a.end().value()), (b.start().value(), b.end().value())), ((10 * F, 16 * F), (14 * F, 20 * F)), "the two overlap inside clip 2");
    let mut rows = Vec::new();
    for extent in [Some(1000 * F), None] {
        let moved = group_move(&snap, &[1, 2, 3], 5, extent);
        rows.push((extent, moved.dropped_transitions().to_vec(), tail_of(moved.snapshot(), 1), tail_of(moved.snapshot(), 2)));
        undo_restores(&moved, &snap);
    }
    for (extent, dropped, first, second) in &rows {
        assert_eq!((dropped.as_slice(), first.as_deref(), second.as_deref()), (["tr-2".to_owned()].as_slice(), Some("tr-1"), None), "extent {extent:?}: the earlier stays, the later is listed (all rows {rows:?})");
    }
}
