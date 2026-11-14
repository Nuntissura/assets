//! Lane SMB-PR-TIMELINE-FIXES-1 (feature `viewer`, egui-free): F-R58-6, Open Nested on a reversed nested
//! clip landed one frame past the picture ([STU-VID-030] "re-entered by an explicit reveal command that
//! opens it in the timeline"). Port of the validator probe `r58_v1_open_nested_on_a_reversed_nested_clip`
//! (it printed rows and built an `egui::Context` it never drew with; this port drives the Viewer through
//! `TimelineCommand` alone and asserts).
//!
//! Oracle: the program monitor's own path, pulse `frame_layers_nested` over the document's sequences at the
//! parent playhead: the nested frame its layer shows. Open Nested must land the nested sequence's playhead on
//! that frame, for every playhead frame inside the clip, at each reversed speed of the probe; the forward
//! speeds are the control (equal before and after the fix). Open Nested is view state: no undo step.
#![cfg(feature = "viewer")]

mod support_context;

use hsk_studio_accord::{CancellationToken, Ticks};
use hsk_studio_folio::{self as folio, *};
use hsk_studio_harness_view::view::Viewer;
use hsk_studio_harness_view::view::render::Prefer;
use hsk_studio_harness_view::view::shell::{Panel, ShellCommand};
use hsk_studio_harness_view::view::timeline::TimelineCommand;
use std::path::{Path, PathBuf};

/// 25 fps ticks per frame (STU-VID-013).
const F: u64 = 10_160_640_000;

struct Scratch(PathBuf);
impl Scratch {
    fn new(label: &str) -> Self {
        let base = std::env::temp_dir();
        let text = base.to_string_lossy().to_ascii_uppercase();
        assert!(!(cfg!(windows) && text.starts_with("C:")), "TMP is on C: ({}); run through studio-env.sh", base.display());
        let dir = base.join(format!("hsk-harness-view-timeline-fixes-{}-{label}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn cid(n: u32) -> String {
    format!("SCLP-019abcde-0000-7000-8000-{n:012x}")
}
/// Clip `n`: source frames `[si, so)` at timeline frame `start`, unit speed.
fn clip(n: u32, si: u64, so: u64, start: u64) -> StudioClip {
    StudioClip {
        schema_id: ClipSchema::V1,
        clip_id: cid(n),
        source_ref: ClipSource::Media { artifact_manifest_id: "b".into(), content_digest: ContentDigest { algorithm: "sha256".into(), digest: "abc123".into() }, asset_id: None },
        source_in: Ticks::new(si * F),
        source_out: Ticks::new(so * F),
        timeline_start: Ticks::new(start * F),
        duration: Ticks::new((so - si) * F),
        speed: Speed::UNIT,
        enabled: true,
        link_group: None,
        markers: Vec::new(),
        transitions: ClipTransitions::default(),
        retime: Default::default(),
    }
}
fn track(n: u32, clips: Vec<StudioClip>) -> StudioTrack {
    StudioTrack {
        schema_id: TrackSchema::V1,
        track_id: format!("STRK-019abcde-0000-7000-8000-{n:012x}"),
        kind: TrackKind::Video,
        index: 0,
        name: "V1".into(),
        enabled: true,
        locked: false,
        sync_locked: true,
        targeted: true,
        muted: false,
        soloed: false,
        clips,
        volume: 1.0,
        pan: 0.0,
    }
}
/// seq-main: V1 holds one clip of seq-inner, window [4, 16) at frame 2, `num / den`; seq-inner: V1 holds a media
/// clip [0, 40) at [0, 40), unit speed (the probe's fixture).
fn outer(num: i64, den: u64) -> StudioSequence {
    let mut c = clip(1, 4, 16, 2);
    c.source_ref = ClipSource::Sequence { sequence_id: "seq-inner".into() };
    c.speed = Speed { numerator: num, denominator: den };
    c.duration = Ticks::new(12 * F * den / num.unsigned_abs());
    let d = c.timeline_start.value() + c.duration.value();
    StudioSequence { schema_id: SequenceSchema::V1, sequence_id: "seq-main".into(), name: "main".into(), frame_rate: SequenceFrameRate { ticks_per_frame: F }, duration: Ticks::new(d), tracks: vec![track(1, vec![c])], markers: Vec::new(), work_area: None }
}
fn inner() -> StudioSequence {
    StudioSequence { schema_id: SequenceSchema::V1, sequence_id: "seq-inner".into(), name: "inner".into(), frame_rate: SequenceFrameRate { ticks_per_frame: F }, duration: Ticks::new(40 * F), tracks: vec![track(2, vec![clip(2, 0, 40, 0)])], markers: Vec::new(), work_area: None }
}

struct Any;
impl folio::Resolver for Any {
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
    fn media(&self, _: &str, _: &ContentDigest) -> Resolution {
        Resolution::Available
    }
}

fn package(dir: &Path, num: i64, den: u64) -> PathBuf {
    let doc = serde_json::json!({
        "schema_id":"hsk.studio.document@1","document_id":"SDOC-019abcde-0000-7000-8000-000000000009","revision":1,"geometry_unit":"px","colour_mode":3,"bits_per_channel":8,
        "working_space_rgb":null,"working_space_cmyk":null,"working_space_gray":null,"working_space_spot":null,"blending_space":null,
        "artboards":[],"page_spreads":[],
        "layers":[{"schema_id":"hsk.studio.layer@1","layer_id":"SLYR-019abcde-0000-7000-8000-000000000001","name":"group","parent":null,"kind":"group","payload":{"payload_kind":"group"},"visible":true}],
        "graph":{"schema_id":"hsk.studio.layer_graph@1","operations":[],"edges":[],"outputs":[]},
        "sequences":[serde_json::to_value(outer(num, den)).unwrap(), serde_json::to_value(inner()).unwrap()]
    });
    let token = CancellationToken::default();
    let snapshot = match folio::inspect_bytes(&serde_json::to_vec(&doc).unwrap(), Budget::default(), &token, &Any).unwrap() {
        Inspection::Editable(s) => s,
        Inspection::ReadOnly(_) => panic!("read-only fixture"),
    };
    let assets = hsk_studio_package::MemoryAssetSource::new();
    let mut bytes = Vec::new();
    hsk_studio_package::write_package_with(
        &snapshot,
        &assets as &dyn hsk_studio_package::AssetSource,
        &hsk_studio_package::Extras { quarantined: &[], previews: &[] },
        &hsk_studio_package::WriteOptions::default(),
        &hsk_studio_package::Limits::default(),
        &token,
        &mut bytes,
    )
    .unwrap();
    let path = dir.join("nest.handshake");
    std::fs::write(&path, bytes).unwrap();
    path
}

/// A package holding `sequences` (the writer of [`package`]).
fn package_of(dir: &Path, sequences: &[StudioSequence]) -> PathBuf {
    let doc = serde_json::json!({
        "schema_id":"hsk.studio.document@1","document_id":"SDOC-019abcde-0000-7000-8000-000000000009","revision":1,"geometry_unit":"px","colour_mode":3,"bits_per_channel":8,
        "working_space_rgb":null,"working_space_cmyk":null,"working_space_gray":null,"working_space_spot":null,"blending_space":null,
        "artboards":[],"page_spreads":[],
        "layers":[{"schema_id":"hsk.studio.layer@1","layer_id":"SLYR-019abcde-0000-7000-8000-000000000001","name":"group","parent":null,"kind":"group","payload":{"payload_kind":"group"},"visible":true}],
        "graph":{"schema_id":"hsk.studio.layer_graph@1","operations":[],"edges":[],"outputs":[]},
        "sequences": serde_json::to_value(sequences).unwrap()
    });
    let token = CancellationToken::default();
    let snapshot = match folio::inspect_bytes(&serde_json::to_vec(&doc).unwrap(), Budget::default(), &token, &Any).unwrap() {
        Inspection::Editable(s) => s,
        Inspection::ReadOnly(_) => panic!("read-only fixture"),
    };
    let assets = hsk_studio_package::MemoryAssetSource::new();
    let mut bytes = Vec::new();
    hsk_studio_package::write_package_with(
        &snapshot,
        &assets as &dyn hsk_studio_package::AssetSource,
        &hsk_studio_package::Extras { quarantined: &[], previews: &[] },
        &hsk_studio_package::WriteOptions::default(),
        &hsk_studio_package::Limits::default(),
        &token,
        &mut bytes,
    )
    .unwrap();
    let path = dir.join("markers.handshake");
    std::fs::write(&path, bytes).unwrap();
    path
}

/// The viewer with the fixture open and the timeline shown (source lengths unknown); no egui context.
fn opened(label: &str, num: i64, den: u64) -> (Scratch, Viewer) {
    let scratch = Scratch::new(label);
    let mut v = crate::support_context::viewer(Prefer::Cpu);
    v.open(&package(&scratch.0, num, den)).unwrap_or_else(|e| panic!("{e}"));
    v.shell_command(ShellCommand::Panel(Panel::Timeline)).unwrap();
    (scratch, v)
}

/// F-R58-6: for each playhead frame inside the nested clip, Open Nested lands on the nested frame the program
/// monitor's nested layer shows there (`frame_layers_nested`), reversed and forward; Back to Parent returns
/// to the parent playhead, and neither adds an undo step.
#[test]
fn open_nested_lands_on_the_nested_frame_the_program_monitor_shows_r58_v1() {
    let cancel = CancellationToken::default();
    let mut off = Vec::new();
    for (num, den, what) in [(-1i64, 1u64, "-1"), (-2, 1, "-2"), (-1, 2, "-1/2"), (1, 1, "forward control"), (2, 1, "2 forward control")] {
        let (_s, mut v) = opened(&format!("r58-{}-{den}-{}", num.unsigned_abs(), if num < 0 { "rev" } else { "fwd" }), num, den);
        let steps = (v.run().history(), v.state_json()["revision"].clone());
        let dur = 12 * F * den / num.unsigned_abs();
        let sequences = vec![outer(num, den), inner()];
        let ext = hsk_studio_pulse::NestedExtents::new(&sequences, &hsk_studio_pulse::UnknownExtents);
        let mut k = 2 * F;
        let mut playheads = 0;
        while k < 2 * F + dur {
            v.timeline_command(TimelineCommand::Scrub(Ticks::new(k))).unwrap();
            assert_eq!(v.timeline_playhead(), Some(Ticks::new(k)), "speed {what}: the parent playhead is on frame {}", k / F);
            let picture = hsk_studio_pulse::frame_layers_nested(&sequences, &sequences[0], Ticks::new(k), &ext, 64, &cancel).unwrap();
            assert!(picture.unresolved.is_empty(), "speed {what} at {}F: {:?}", k / F, picture.unresolved);
            let shown = picture.layers.first().map(|l| l.layer.source_tick.value()).unwrap_or_else(|| panic!("speed {what} at {}F: the monitor shows the nested clip", k / F));
            v.timeline_command(TimelineCommand::Select(Some(cid(1)))).unwrap();
            v.timeline_command(TimelineCommand::OpenNested(None)).unwrap();
            assert_eq!(v.timeline().unwrap().sequence_id(), "seq-inner");
            assert_eq!(v.monitor().map(|m| m.sequence().sequence_id.clone()).as_deref(), Some("seq-inner"));
            let opened_at = v.timeline_playhead().map(|t| t.value());
            if opened_at.map(|o| o / F) != Some(shown / F) {
                off.push(format!("speed {what}: playhead frame {} shows nested frame {}, Open Nested lands on {:?}", k / F, shown / F, opened_at.map(|o| o as f64 / F as f64)));
            }
            v.timeline_command(TimelineCommand::BackToParent).unwrap();
            assert_eq!(v.timeline().unwrap().sequence_id(), "seq-main");
            assert_eq!(v.timeline_playhead(), Some(Ticks::new(k)), "speed {what}: Back to Parent returns to the parent playhead");
            playheads += 1;
            k += F;
        }
        assert_eq!(playheads, dur / F, "speed {what}: every frame of the clip was opened");
        assert_eq!((v.run().history(), v.state_json()["revision"].clone()), steps, "speed {what}: Open Nested and Back to Parent add no undo step and no revision");
    }
    assert!(off.is_empty(), "Open Nested lands away from the frame the program monitor shows: {off:#?}");
}

/// F-PR59-2 through the Viewer's own Next Marker (lane SMB-PR-TIMELINE-FIXES-1): a reversed audio clip whose
/// clap sits on its in point reads at the sequence's end (26F), where the playhead never stands, and a forward
/// 2x audio clip puts a marker off the frame grid (3.5F). Every press moves the program monitor's playhead or
/// refuses `no_next_marker`, never leaves it where it was; Previous Marker likewise; no undo step.
#[test]
fn next_marker_moves_the_playhead_or_answers_none_in_the_viewer_r59_c5() {
    let audio = |n: u32, si: u64, so: u64, start: u64, num: i64, marker_at: u64| {
        let mut c = clip(n, si, so, start);
        c.speed = Speed { numerator: num, denominator: 1 };
        c.duration = Ticks::new((so - si) * F / num.unsigned_abs());
        c.markers.push(StudioMarker { marker_id: format!("mk-{n}"), name: "clap".into(), comment: String::new(), color: LabelColor::Rose, start: Ticks::new(marker_at * F), duration: Ticks::new(0), role: None });
        c
    };
    // V1 [0, 26F) unit; A1 reversed [2F, 26F) at 2F, clap on its in point; A2 forward 2x [2F, 14F), clap at source 5F.
    let mut a1 = track(3, vec![audio(3, 2, 26, 2, -1, 2)]);
    a1.kind = TrackKind::Audio;
    let mut a2 = track(4, vec![audio(4, 2, 26, 2, 2, 5)]);
    a2.kind = TrackKind::Audio;
    a2.index = 1;
    let seq = StudioSequence {
        schema_id: SequenceSchema::V1,
        sequence_id: "seq-main".into(),
        name: "main".into(),
        frame_rate: SequenceFrameRate { ticks_per_frame: F },
        duration: Ticks::new(26 * F),
        tracks: vec![track(1, vec![clip(1, 0, 26, 0)]), a1, a2],
        markers: Vec::new(),
        work_area: None,
    };
    let scratch = Scratch::new("markers");
    let mut v = crate::support_context::viewer(Prefer::Cpu);
    v.open(&package_of(&scratch.0, &[seq])).unwrap_or_else(|e| panic!("{e}"));
    v.shell_command(ShellCommand::Panel(Panel::Timeline)).unwrap();
    let steps = (v.run().history(), v.state_json()["revision"].clone());
    let at = |v: &Viewer| v.timeline_playhead().map(|t| t.value() as f64 / F as f64);
    v.timeline_command(TimelineCommand::Scrub(Ticks::new(0))).unwrap();
    let mut path = vec![at(&v)];
    for _ in 0..8 {
        let before = v.timeline_playhead();
        match v.timeline_command(TimelineCommand::NextMarker) {
            Ok(()) => assert!(v.timeline_playhead() > before, "Next Marker left the playhead at {:?} (path {path:?})", at(&v)),
            Err(e) => {
                assert_eq!(e, "no_next_marker", "path {path:?}");
                assert_eq!(v.timeline_playhead(), before);
                break;
            }
        }
        path.push(at(&v));
    }
    assert_eq!(path, [Some(0.0), Some(3.0), Some(25.0)], "the off-grid clap lands on frame 3, the end clap on the last frame 25");
    for _ in 0..8 {
        let before = v.timeline_playhead();
        match v.timeline_command(TimelineCommand::PreviousMarker) {
            Ok(()) => assert!(v.timeline_playhead() < before, "Previous Marker left the playhead at {:?} (path {path:?})", at(&v)),
            Err(e) => {
                assert_eq!(e, "no_previous_marker", "path {path:?}");
                break;
            }
        }
        path.push(at(&v));
    }
    assert_eq!(path.last(), Some(&Some(3.0)), "back to the off-grid clap's frame, then none before it");
    assert_eq!((v.run().history(), v.state_json()["revision"].clone()), steps, "marker navigation adds no undo step");
}

/// 24 fps ticks per frame: 24 of these are 25 of [`F`], one second.
const G: u64 = 10_584_000_000;

/// Review F4 of 06485ee9 (lead ruling 5): the nested sequence runs at another frame rate than its parent
/// (24 fps inside 25 fps), so the nested clip is read on the nested sequence's own grid, the rule of pulse
/// `frame_layers_nested`. Open Nested lands on the nested frame the program monitor shows for every parent
/// frame of the clip, reversed and forward. A copy of that rule that drifts from pulse shows here.
#[test]
fn open_nested_lands_on_the_monitors_frame_for_a_nested_sequence_of_another_rate_r58_v1_f4() {
    let cancel = CancellationToken::default();
    let mut off = Vec::new();
    for (num, den, what) in [(-1i64, 1u64, "-1"), (-1, 2, "-1/2"), (1, 1, "forward control")] {
        // seq-main (25 fps): one clip of seq-inner, inner frames [4, 28) (one second) at frame 2.
        let mut c = clip(1, 0, 1, 2);
        c.source_ref = ClipSource::Sequence { sequence_id: "seq-inner".into() };
        c.source_in = Ticks::new(4 * G);
        c.source_out = Ticks::new(28 * G);
        c.speed = Speed { numerator: num, denominator: den };
        let dur = 25 * F * den / num.unsigned_abs();
        c.duration = Ticks::new(dur);
        let main = StudioSequence { schema_id: SequenceSchema::V1, sequence_id: "seq-main".into(), name: "main".into(), frame_rate: SequenceFrameRate { ticks_per_frame: F }, duration: Ticks::new(2 * F + dur), tracks: vec![track(1, vec![c])], markers: Vec::new(), work_area: None };
        // seq-inner (24 fps): a media clip of 40 inner frames.
        let mut m = clip(2, 0, 1, 0);
        m.source_out = Ticks::new(40 * G);
        m.duration = Ticks::new(40 * G);
        let nested = StudioSequence { schema_id: SequenceSchema::V1, sequence_id: "seq-inner".into(), name: "inner".into(), frame_rate: SequenceFrameRate { ticks_per_frame: G }, duration: Ticks::new(40 * G), tracks: vec![track(2, vec![m])], markers: Vec::new(), work_area: None };
        let sequences = vec![main, nested];
        let scratch = Scratch::new(&format!("r58-rate-{}-{den}-{}", num.unsigned_abs(), if num < 0 { "rev" } else { "fwd" }));
        let mut v = crate::support_context::viewer(Prefer::Cpu);
        v.open(&package_of(&scratch.0, &sequences)).unwrap_or_else(|e| panic!("{e}"));
        v.shell_command(ShellCommand::Panel(Panel::Timeline)).unwrap();
        let ext = hsk_studio_pulse::NestedExtents::new(&sequences, &hsk_studio_pulse::UnknownExtents);
        let mut k = 2 * F;
        while k < 2 * F + dur {
            v.timeline_command(TimelineCommand::Scrub(Ticks::new(k))).unwrap();
            let picture = hsk_studio_pulse::frame_layers_nested(&sequences, &sequences[0], Ticks::new(k), &ext, 64, &cancel).unwrap();
            assert!(picture.unresolved.is_empty(), "speed {what} at {}F: {:?}", k / F, picture.unresolved);
            let shown = picture.layers.first().map(|l| l.layer.source_tick.value()).unwrap_or_else(|| panic!("speed {what} at {}F: the monitor shows the nested clip", k / F));
            v.timeline_command(TimelineCommand::OpenNested(Some(cid(1)))).unwrap();
            assert_eq!(v.timeline().unwrap().sequence_id(), "seq-inner");
            let opened_at = v.timeline_playhead().map(|t| t.value());
            if opened_at.map(|o| o / G) != Some(shown / G) {
                off.push(format!("speed {what}: playhead frame {} shows nested frame {}, Open Nested lands on {:?}", k / F, shown / G, opened_at.map(|o| o as f64 / G as f64)));
            }
            v.timeline_command(TimelineCommand::BackToParent).unwrap();
            assert_eq!(v.timeline_playhead(), Some(Ticks::new(k)), "speed {what}: Back to Parent returns to the parent playhead");
            k += F;
        }
    }
    assert!(off.is_empty(), "Open Nested lands away from the frame the program monitor shows: {off:#?}");
}

/// Review F5 of 06485ee9 (lead ruling 6): where the program monitor refuses the parent frame (here a second
/// video track's dissolve past its cut with no tail handle: `insufficient_handle`), Open Nested refuses with
/// that code and changes nothing: it does not open at the continuous tick, one frame past the picture for a
/// reversed clip. On a frame the monitor draws, the same clip opens.
#[test]
fn open_nested_refuses_where_the_program_monitor_refuses_the_frame_r58_v1_f5() {
    // V1: the reversed nested clip [2F, 14F). V2: two media clips cut at 8F under a centred 4F dissolve
    // [6F, 10F); source lengths are unknown, so past the cut the outgoing clip has no source to play.
    let mut outgoing = clip(10, 0, 6, 2);
    outgoing.transitions.tail = Some(TimelineTransition { schema_id: TransitionSchema::V1, transition_id: "tr-1".into(), transition_kind: "cross_dissolve".into(), duration: Ticks::new(4 * F), alignment: TransitionAlignment::CenteredOnCut, center_offset: 0, parameters: Vec::new(), repeat_end_frame: false });
    let mut v2 = track(5, vec![outgoing, clip(11, 2, 8, 8)]);
    v2.index = 1;
    v2.name = "V2".into();
    let mut main = outer(-1, 1);
    main.tracks.push(v2);
    let sequences = vec![main, inner()];
    let cancel = CancellationToken::default();
    let ext = hsk_studio_pulse::NestedExtents::new(&sequences, &hsk_studio_pulse::UnknownExtents);
    let refused = hsk_studio_pulse::frame_layers_nested(&sequences, &sequences[0], Ticks::new(9 * F), &ext, 64, &cancel).map(|_| ()).map_err(|e| e.code());
    assert_eq!(refused, Err("insufficient_handle"), "the monitor's own read refuses frame 9");
    let scratch = Scratch::new("r58-refused");
    let mut v = crate::support_context::viewer(Prefer::Cpu);
    v.open(&package_of(&scratch.0, &sequences)).unwrap_or_else(|e| panic!("{e}"));
    v.shell_command(ShellCommand::Panel(Panel::Timeline)).unwrap();
    let steps = (v.run().history(), v.state_json()["revision"].clone());
    v.timeline_command(TimelineCommand::Scrub(Ticks::new(9 * F))).unwrap();
    assert_eq!(v.timeline_playhead(), Some(Ticks::new(9 * F)));
    let answer = v.timeline_command(TimelineCommand::OpenNested(Some(cid(1))));
    assert_eq!(
        (answer, v.timeline().unwrap().sequence_id().to_owned(), v.timeline_playhead()),
        (Err("insufficient_handle".to_owned()), "seq-main".to_owned(), Some(Ticks::new(9 * F))),
        "Open Nested on a frame the monitor refuses: a typed refusal, the timeline and playhead as they were"
    );
    assert_eq!(v.timeline_command(TimelineCommand::BackToParent), Err("no_parent".to_owned()), "nothing went on the back stack");
    // Frame 4 is outside the dissolve: the monitor draws it and the clip opens on the frame it shows.
    v.timeline_command(TimelineCommand::Scrub(Ticks::new(4 * F))).unwrap();
    let picture = hsk_studio_pulse::frame_layers_nested(&sequences, &sequences[0], Ticks::new(4 * F), &ext, 64, &cancel).unwrap();
    let shown = picture.layers.first().map(|l| l.layer.source_tick.value()).expect("the nested layer is the bottom one");
    v.timeline_command(TimelineCommand::OpenNested(Some(cid(1)))).unwrap();
    assert_eq!((v.timeline().unwrap().sequence_id(), v.timeline_playhead().map(|t| t.value() / F)), ("seq-inner", Some(shown / F)));
    v.timeline_command(TimelineCommand::BackToParent).unwrap();
    assert_eq!((v.run().history(), v.state_json()["revision"].clone()), steps, "no undo step and no revision");
}
