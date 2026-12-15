//! Desktop viewer state and UI (feature `viewer`; the window host is feature `desktop`, binary
//! `studio-harness`). Everything here runs without a window: [`Viewer`] is the whole application
//! state and [`Viewer::ui`] draws one egui frame into any `egui::Context`, so tests drive it
//! headlessly (`tests/viewer_headless.rs`).
//!
//! Flow: open a file (PSD/PSB, TIFF, camera raw, PDF through `import::convert_to_native` and
//! `Run::open_import_detailed`; a native `.handshake` package through `Run::open_bytes`) -> render
//! the composite ([`render::render`]: render-gpu, render-cpu fallback) -> layer tree with
//! visibility toggles and the controls-descriptor panel of the selected layer (name, visible,
//! opacity and blend mode commit through the session's chronicle provider) -> editing tools
//! (module [`edit`]: selections, brush, undo/redo) -> import receipt and loss panel -> save as a
//! native package (`Run::save_to`, never over the opened source).
//!
//! Model navigation: every interactive widget has a stable id from [`widget`] (`hsk-studio-ui`
//! plus a name, layer rows add the layer id); [`Viewer::ui`] records the ids it drew in
//! [`Viewer::drawn`], and [`Viewer::state_json`] is a structured projection of the whole state.
#![deny(clippy::arithmetic_side_effects)]

pub mod commands;
#[cfg(feature = "desktop")]
pub mod display;
pub mod develop;
pub mod develop_entry;
/// New Document, artboards and pages (lane SMB-DOC-NEW-1; egui-free).
pub mod document_new;
pub mod develop_more;
pub mod edit;
pub mod export;
pub mod doc_export;
/// Per-board and per-node export and the node export settings (lane SMB-ARTBOARD-EXPORT-1; egui-free).
pub mod export_set;
/// In-crate file dialog of the desktop shell (lane SMB-HARNESS-SHELL-1).
pub mod file_dialog;
/// Menu bar, shortcuts, recent files and WORKSPACE panel hosting (lane SMB-HARNESS-SHELL-1).
pub mod shell;
/// Panels hosted behind WORKSPACE > Panels for the Viewer-API-only surfaces (lane SMB-HARNESS-PANELS-1).
pub mod hosted;
pub mod brush_mix;
pub mod layers;
mod layer_records;
/// Decode hook of the program monitor: reel decoders behind pulse's frame cache (lane
/// SMB-PULSE-PLAYBACK-2, feature `media`).
#[cfg(feature = "media")]
pub mod media;
/// Program monitor audio out through score-device (lane SMB-PULSE-PLAYBACK-2, feature
/// `audio-device`).
#[cfg(feature = "audio-device")]
pub mod audio_out;
/// Audio file import into a score mixdown and FLAC / AIFF mixdown export (lane
/// SMB-AUDIO-IMPORT-WIRING, feature `media`).
#[cfg(feature = "media")]
pub mod audio_import;
/// Batch processing of audio files: import, score effect chain, export, with progress, cancel and
/// receipts (lane SMB-AUDIO-IMPORT-2, feature `audio-batch`).
#[cfg(feature = "audio-batch")]
pub mod audio_batch;
/// The sequence mix graph (routing, buses, clip gains) saved with the session (lane
/// SMB-AUDITION-SESSION-2, feature `audio-batch`).
#[cfg(feature = "audio-batch")]
pub mod audio_session;
/// Mixer and routing editor over the sequence bus graph (lane SMB-AUDITION-UI, feature
/// `audio-batch`).
#[cfg(feature = "audio-batch")]
pub mod mixer;
/// Waveform (sample) editor with the edit list in the session (lane SMB-AU-WAVEFORM-EDITOR, feature
/// `audio-batch`).
#[cfg(feature = "audio-batch")]
pub mod waveform;
/// Spectral frequency display of the waveform editor (lane SMB-AU-WAVEFORM-EDITOR slice 2).
#[cfg(feature = "audio-batch")]
pub mod spectral_display;
/// Hosted plugins on a waveform selection through score-plugin's isolated host (lane
/// SMB-AU-WAVEFORM-EDITOR slice 4b, feature `audio-plugin`).
#[cfg(feature = "audio-plugin")]
pub mod waveform_plugin;
/// Program monitor over a document sequence (lane SMB-PULSE-PLAYBACK).
pub mod monitor;
/// Prototype play mode over an imported Figma file (lane SMB-HARNESS-PROTOTYPE-PLAY).
pub mod prototype;
/// New Project, project bin, import and bin source binding (lane SMB-PROJECT-BIN-1).
pub mod project;
/// Design files opened as editable native documents and the instance inspector (lane SMB-FIG-EDIT-1).
pub mod design;
/// Source monitor, marks and insert / overwrite into the program sequence (lane SMB-PR-SOURCE-MONITOR).
pub mod source_monitor;
/// Timeline panel: tracks, clips, markers and the playhead, edits through pulse (lane SMB-TIMELINE-UI-1).
pub mod timeline;
mod timeline_ui;
/// Magic wand, quick selection and liquify brush (lane SMB-PS-SELECT-LIQUIFY).
pub mod select_liquify;
pub mod fill_tools;
pub mod selection_store;
pub mod text;
/// Layout PDF and IDML export, preflight before export, page size of a new layout (lane SMB-LAYOUT-PDF-HOST-1).
pub mod layout_export;
/// The layout PDF's asset resolver: graphic frames' tiles and the working profile (lane SMB-LAYOUT-PLACE-1).
mod layout_assets;
/// Render-queue export of a timeline range through reel (lane SMB-REEL-ENCODE, feature `media`).
#[cfg(feature = "media")]
pub mod timeline_export;
/// One headless delivery queue for sequence recipes and composition render queue items (lane SMB-DELIVERY-QUEUE-1).
#[cfg(feature = "media")]
pub mod delivery;
pub mod render;
/// One admitted job path for the local queues and the preview stale-frame gate (lane SMB-JOB-ADMISSION-1).
pub mod job_admission;
pub mod preview_gate;
pub mod settings_catalog;
/// Soft proofing in the window: VIEW / COLOR > Proof, proof preview and gamut overlay on the canvas,
/// `state_json()["proof"]` (lane SMB-PS-SOFT-PROOF-2).
pub mod proof;
/// Info panel: histogram, pointer readout, colour samplers and eyedropper, `state_json()["info"]`
/// (lane SMB-PS-INFO-HISTOGRAM-1).
pub mod info;
/// Pen, direct selection, shape tools and pathfinder on vector layers (lane SMB-ILLUSTRATOR-PEN).
pub mod vector;
/// Items of wrapping rows under stable ids (toolbar, Layers panel, develop rows; lane SMB-SHELL-ROW-WRAP-1).
mod wrap;
/// Web document commands on the viewer's run (lane SMB-WEB-HOST-1; no drawing).
pub mod web;
/// Place embedded or linked assets, raster Move and Free transform (lane SMB-PLACE-ASSET-1; egui-free).
pub mod place;
/// The Studio menu tree as egui-free descriptors: the designed tree, one availability predicate, leaves that run
/// (lane SMB-GUI-MENU-1, build-order B6).
pub mod menu_tree;
pub mod palette;
/// Smart filter effects and adjustment layers as typed commands (lane SMB-PS-FILTER-ADJUST-COMMANDS-1; egui-free).
pub mod raster_effects;
/// Whiteboard mode: boards, board nodes, connectors and the board export (lane SMB-BOARD-1; egui-free).
pub mod board;

use crate::harness::{Harness, References, Run, Selection};
use hsk_studio_harness_core::RunContext;
use crate::panel::{self, PanelValues, Route};
use hsk_studio_accord::CancellationToken;
use hsk_studio_folio::{Parent, StudioLayer};
use hsk_studio_package::ImportRole;
use export::ExportFormat;
use edit::{EditState, Tool};
use hsk_studio_pigment::brush::StrokeSample;
use hsk_studio_pigment::selection::CombineMode;
use render::{Assets, Frame, GpuDisplay, Prefer, RenderFail};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// Stable widget ids (egui `Id` sources) of the viewer.
pub mod widget {
    pub const PATH_FIELD: &str = "open.path";
    pub const OPEN_BUTTON: &str = "open.button";
    pub const SAVE_FIELD: &str = "save.path";
    pub const SAVE_OVERWRITE: &str = "save.overwrite";
    pub const SAVE_BUTTON: &str = "save.button";
    /// Export the composite as PNG / JPEG next to the save path (extension replaced).
    pub const EXPORT_PNG_BUTTON: &str = "export.png";
    pub const EXPORT_JPEG_BUTTON: &str = "export.jpeg";
    pub const RENDER_BACKEND: &str = "render.prefer_gpu";
    pub const FIT_BUTTON: &str = "view.fit";
    pub const ACTUAL_SIZE_BUTTON: &str = "view.actual_size";
    pub const ZOOM_SLIDER: &str = "view.zoom";
    pub const CANVAS: &str = "view.canvas";
    pub const LAYER_PANEL: &str = "layers";
    pub const PROPERTIES_PANEL: &str = "properties";
    pub const RECEIPT_PANEL: &str = "receipt";
    pub const STATUS_PANEL: &str = "status";
    /// Editing (lane SMB-HARNESS-UI-2): tool buttons `tool.<key>` (keys of `edit::Tool`).
    pub const UNDO_BUTTON: &str = "edit.undo";
    pub const REDO_BUTTON: &str = "edit.redo";
    pub const COMBINE: &str = "select.combine";
    pub const CLEAR_SELECTION: &str = "select.clear";
    pub const BRUSH_SIZE: &str = "brush.size";
    pub const BRUSH_HARDNESS: &str = "brush.hardness";
    pub const BRUSH_OPACITY: &str = "brush.opacity";
    pub const BRUSH_COLOUR: &str = "brush.colour";
    /// Layer management (lane SMB-HARNESS-UI-3), acting on the selected layer.
    pub const LAYER_NEW: &str = "layers.new";
    pub const LAYER_DUPLICATE: &str = "layers.duplicate";
    pub const LAYER_DELETE: &str = "layers.delete";
    pub const LAYER_UP: &str = "layers.up";
    pub const LAYER_DOWN: &str = "layers.down";
    pub const LAYER_GROUP: &str = "layers.group";
    pub const LAYER_UNGROUP: &str = "layers.ungroup";
    /// Develop panel (lane SMB-HARNESS-DEVELOP-EXPORT): the sliders use the control ids of
    /// `develop::CONTROLS` (`develop.exposure`, ...); these export the developed raw.
    pub const DEVELOP_PANEL: &str = "develop";
    pub const DEVELOP_EXPORT_PNG: &str = "develop.export.png";
    pub const DEVELOP_EXPORT_JPEG: &str = "develop.export.jpeg";
    /// Develop structure buttons (lane SMB-HARNESS-DEVELOP-2); per item `develop.point.<i>.remove`,
    /// `develop.local.<i>.remove`.
    pub const DEVELOP_KELVIN: &str = "develop.wb.kelvin";
    pub const DEVELOP_AS_SHOT: &str = "develop.wb.as_shot";
    pub const DEVELOP_ADD_POINT: &str = "develop.point.add";
    pub const DEVELOP_ADD_LUMINANCE: &str = "develop.local.add_luminance";
    pub const DEVELOP_ADD_COLOUR: &str = "develop.local.add_colour";
    /// Lane SMB-HARNESS-DEVELOP-3: gradient and brush corrections, grayscale convert; per mask
    /// `develop.local.<i>.mask.<j>.invert` and `.remove`.
    pub const DEVELOP_ADD_LINEAR: &str = "develop.local.add_linear";
    pub const DEVELOP_ADD_RADIAL: &str = "develop.local.add_radial";
    pub const DEVELOP_ADD_BRUSH: &str = "develop.local.add_brush";
    pub const DEVELOP_GRAYSCALE: &str = "develop.grayscale.convert";
    pub fn tool(key: &str) -> String {
        format!("tool.{key}")
    }
    /// Layer rows: `layer.<layer_id>.visible` (checkbox) and `layer.<layer_id>.select` (label).
    pub fn layer(layer_id: &str, part: &str) -> String {
        format!("layer.{layer_id}.{part}")
    }
    /// The egui `Id` of a viewer widget name.
    pub fn id(name: &str) -> egui::Id {
        egui::Id::new(("hsk-studio-ui", name))
    }
}

/// One row of the layer tree (top-first, depth = nesting level).
#[derive(Clone, Debug, PartialEq)]
pub struct LayerRow {
    pub layer_id: String,
    pub name: String,
    pub kind: String,
    pub depth: usize,
    pub visible: bool,
    pub opacity: f64,
}

/// The application state of the desktop viewer.
pub struct Viewer {
    /// The application's harness (FILE > Close starts a fresh run on it).
    harness: &'static Harness,
    run: Run<'static>,
    /// The host session's attribution (lane SMB-ATTRIBUTION-1): every run of this viewer (FILE >
    /// Close starts a fresh one) is attributed to it and shares its correlation source.
    context: RunContext,
    /// Menu bar, dialogs, recent files, panel visibility, hosted layout editor (module [`shell`]).
    shell: shell::ShellState,
    /// Feature flags accumulated during this document session (STU-SHL-048).
    menu_flags: std::collections::BTreeSet<String>,
    pub path_input: String,
    pub save_input: String,
    pub overwrite: bool,
    pub prefer: Prefer,
    source: Option<PathBuf>,
    assets: Assets,
    receipt: Option<Value>,
    frame: Option<Frame>,
    render_error: Option<RenderFail>,
    texture: Option<egui::TextureHandle>,
    dirty: bool,
    gpu: Option<hsk_studio_render_gpu::GpuBackend>,
    gpu_options: hsk_studio_render_gpu::DeviceOptions,
    /// Host display path (desktop: eframe's wgpu device); when set, GPU frames render straight into
    /// the display texture and no own render-gpu device is created.
    display: Option<Box<dyn GpuDisplay>>,
    /// Tools, selection, brush (module `edit`).
    edit: EditState,
    /// Fonts the text tool draws with (module `text`; the bundled `Ubuntu-Light` first).
    fonts: Vec<text::FontFile>,
    /// Size of new text layers in points (1 pt = 1 document pixel).
    pub text_size_pt: f64,
    selected: Option<String>,
    /// Develop state of an opened camera raw / DNG (module `develop`).
    develop: Option<develop::DevelopDoc>,
    status: Vec<String>,
    /// Lane SMB-FIX-LAYER-RECORD-PRUNE-1 (lead ruling Q3): `prune_skipped:<entry>` warnings of the structure steps since the last driven row.
    prune_warnings: Vec<String>,
    zoom: f32,
    pan: egui::Vec2,
    fit: bool,
    drawn: Vec<String>,
    cancel: &'static CancellationToken,
    /// Program monitor of a document sequence (module [`monitor`]), its decoded-frame port and
    /// wall clock (no audio device in the viewer).
    monitor: Option<MonitorState>,
    /// Source monitor (module [`source_monitor`]).
    source_monitor: Option<source_monitor::SourceState>,
    /// Timeline panel (module [`timeline`]).
    timeline: Option<timeline::TimelineState>,
    /// Prototype play mode (module [`prototype`]) and the clock of its last frame.
    prototype: Option<(prototype::PrototypePlay, std::time::Instant)>,
    /// Instance records changed in this session and the last design command (module [`design`]).
    design: design::DesignState,
    /// Selections before each wand / quick-select step (module [`select_liquify`]).
    selection_history: Vec<Option<hsk_studio_pigment::selection::CoveragePlane>>,
    /// The document's raster records (package records entry), rendered through composite's
    /// adapter (lane SMB-HARNESS-RENDER-RECORDS).
    records: Option<hsk_studio_folio::StudioRasterRecords>,
    /// Proof window and the canvas proof view (module [`proof`]; the state itself is the document
    /// entry `proof`).
    proof: proof::ProofState,
    /// Info panel state (module [`info`]; the document-scoped part is the entry `info`).
    info: info::InfoState,
    /// The open audio file (module [`audio_import`]).
    #[cfg(feature = "media")]
    audio: Option<audio_import::ViewerAudio>,
    /// External audio decoder for audio files (D24-A OS AAC decoder; lane SMB-PR-SOURCE-MONITOR).
    #[cfg(feature = "media")]
    audio_decoder: Option<std::sync::Arc<dyn hsk_studio_reel::ExternalAudioDecoder>>,
    /// The mixer of a sequence (module [`mixer`]).
    #[cfg(feature = "audio-batch")]
    mixer: Option<mixer::MixerState>,
    /// The waveform editor (module [`waveform`]).
    #[cfg(feature = "audio-batch")]
    waveform: Option<waveform::WaveformState>,
    /// The spectral display of the waveform editor (module [`spectral_display`]).
    #[cfg(feature = "audio-batch")]
    spectral: Option<spectral_display::SpectralDisplayState>,
    /// The program audio output (module [`audio_session::playback`], lane SMB-AUDIO-OUT-MIX-1).
    #[cfg(all(feature = "audio-batch", feature = "audio-device"))]
    program_audio: Option<audio_session::playback::ProgramAudio>,
    /// The live-text status line of each live story at the last render, `(text_id, line)` (lane
    /// SMB-VIEW-POLISH-1: [`Viewer::render_if_dirty`] says the lines that changed).
    live_text_seen: Vec<(String, String)>,
    /// Job port, lifecycle and preview gate (module [`job_admission`]).
    jobs: job_admission::ViewerJobs,
    /// Import records and link states of the placed assets (module [`place`]).
    place: place::PlaceState,
    /// The delivery queue (module [`delivery`]; per Viewer, not saved).
    #[cfg(feature = "media")]
    delivery: delivery::DeliveryState,
}

struct MonitorState {
    monitor: monitor::ProgramMonitor,
    sources: Option<Box<dyn monitor::FrameSource>>,
    extents: Box<dyn hsk_studio_pulse::SourceExtents>,
    clock: monitor::WallClock,
    texture: Option<egui::TextureHandle>,
    shown: Option<u64>,
}

const MAX_STATUS: usize = 200;

impl Viewer {
    /// A viewer with the chronicle provider selected (edits commit through the session) and
    /// development references (`trust_all`, recorded in every harness report), attributed to the
    /// asset-local test host's fixed context (feature `asset-local-test-host`; hosts use
    /// [`Viewer::with_context`]).
    #[cfg(feature = "asset-local-test-host")]
    pub fn new(prefer: Prefer) -> Self {
        Self::with_gpu_options(prefer, hsk_studio_render_gpu::DeviceOptions::default())
    }

    /// As [`Viewer::new`] with explicit render-gpu device options (tests pass `BackendChoice::None`
    /// to prove the render-cpu fallback without touching a GPU).
    #[cfg(feature = "asset-local-test-host")]
    pub fn with_gpu_options(prefer: Prefer, gpu_options: hsk_studio_render_gpu::DeviceOptions) -> Self {
        Self::with_context(prefer, gpu_options, hsk_studio_harness_core::asset_local_test_context())
    }

    /// A viewer attributed to the host session's `context` (lane SMB-ATTRIBUTION-1): every edit,
    /// fill, effect and batch it runs carries that actor, client session and correlation source.
    pub fn with_context(prefer: Prefer, gpu_options: hsk_studio_render_gpu::DeviceOptions, context: RunContext) -> Self {
        let selection = Selection { providers: vec![hsk_studio_session::CHRONICLE_PROVIDER_ID.to_string()], references: References::TrustAll };
        // The application owns one harness and one token for its whole life; a `Run` borrows both.
        let harness: &'static Harness = Box::leak(Box::new(Harness::new(selection).expect("the chronicle provider is available")));
        let cancel: &'static CancellationToken = Box::leak(Box::new(CancellationToken::default()));
        #[allow(unused_mut)]
        let mut viewer = Self {
            harness,
            run: harness.run(context.clone(), cancel),
            context,
            shell: shell::ShellState::default(),
            menu_flags: Default::default(),
            path_input: String::new(),
            save_input: String::new(),
            overwrite: false,
            prefer,
            source: None,
            assets: Assets::new(),
            receipt: None,
            frame: None,
            render_error: None,
            texture: None,
            dirty: false,
            gpu: None,
            gpu_options,
            display: None,
            edit: EditState::default(),
            fonts: text::FontFile::bundled().into_iter().collect(),
            text_size_pt: 24.0,
            selected: None,
            develop: None,
            status: Vec::new(),
            prune_warnings: Vec::new(),
            zoom: 1.0,
            pan: egui::Vec2::ZERO,
            fit: true,
            drawn: Vec::new(),
            cancel,
            monitor: None,
            source_monitor: None,
            timeline: None,
            prototype: None,
            design: design::DesignState::default(),
            selection_history: Vec::new(),
            records: None,
            proof: proof::ProofState::default(),
            info: info::InfoState::default(),
            #[cfg(feature = "media")]
            audio: None,
            #[cfg(feature = "media")]
            audio_decoder: None,
            #[cfg(feature = "audio-batch")]
            mixer: None,
            #[cfg(feature = "audio-batch")]
            waveform: None,
            #[cfg(feature = "audio-batch")]
            spectral: None,
            #[cfg(all(feature = "audio-batch", feature = "audio-device"))]
            program_audio: None,
            live_text_seen: Vec::new(),
            jobs: job_admission::ViewerJobs::default(),
            place: place::PlaceState::default(),
            #[cfg(feature = "media")]
            delivery: delivery::DeliveryState::default(),
        };
        // D24-A (lane SMB-PR-SOURCE-MONITOR): AAC decodes by default through the OS decoder, reel-native's
        // isolated Media Foundation AAC worker (`reel-native-mf-worker --aac` beside the executable).
        #[cfg(feature = "media-native")]
        viewer.register_os_audio_decoder(hsk_studio_reel_native::MfWorkerOptions::default());
        viewer
    }

    /// Registers reel-native's `WorkerMfAacProvider` (D24-A OS AAC decoder) built from `options` as the
    /// viewer's external audio decoder; a worker that cannot be configured (for example
    /// `worker_program_missing`) leaves AAC undecodable and is reported in the status log. Returns
    /// whether the decoder is registered.
    #[cfg(feature = "media-native")]
    pub fn register_os_audio_decoder(&mut self, options: hsk_studio_reel_native::MfWorkerOptions) -> bool {
        match hsk_studio_reel_native::WorkerMfAacProvider::new(options) {
            Ok(p) => {
                self.audio_decoder = Some(std::sync::Arc::new(p));
                true
            }
            Err(e) => {
                self.audio_decoder = None;
                self.say(format!("AAC: OS decoder worker unavailable ({e:?}); AAC files are codec_unavailable"));
                false
            }
        }
    }

    /// Opens the prototype play mode on a Figma `.fig` (its first flow starting point), under the viewer's token.
    pub fn open_prototype(&mut self, fig: &[u8]) -> Result<(), prototype::PlayFail> {
        let play = prototype::PrototypePlay::open_with(fig, None, self.cancel)?;
        self.prototype = Some((play, std::time::Instant::now()));
        Ok(())
    }

    /// The open prototype play mode.
    pub fn prototype(&mut self) -> Option<&mut prototype::PrototypePlay> {
        self.prototype.as_mut().map(|p| &mut p.0)
    }

    /// Opens the program monitor on sequence `sequence_id` of the open document at
    /// `width` x `height` (lane SMB-PULSE-PLAYBACK). Frames need a decoder: see
    /// [`Viewer::set_monitor_sources`]. The monitor gets the document's sequences at once (lane
    /// SMB-PR-NEST-2), so a nested sequence clip resolves without the timeline panel.
    pub fn open_monitor(&mut self, sequence_id: &str, width: u32, height: u32) -> Result<(), monitor::MonitorFail> {
        let doc = self.run.snapshot().map(|s| s.document());
        let sequence = doc
            .and_then(|d| d.sequences.iter().find(|q| q.sequence_id == sequence_id))
            .cloned()
            .ok_or(monitor::MonitorFail { code: "unknown_sequence", detail: sequence_id.to_owned() })?;
        let mut program = monitor::ProgramMonitor::new(sequence, width, height, monitor::DropPolicy::DropLate)?;
        if let Some(d) = doc {
            program.set_document(Some(d.revision), d.sequences.clone());
        }
        self.monitor = Some(MonitorState {
            monitor: program,
            sources: None,
            extents: Box::new(hsk_studio_pulse::UnknownExtents),
            clock: monitor::WallClock::new(48_000),
            texture: None,
            shown: None,
        });
        Ok(())
    }

    /// Decoded-frame port and source lengths of the open monitor.
    pub fn set_monitor_sources(&mut self, sources: Box<dyn monitor::FrameSource>, extents: Box<dyn hsk_studio_pulse::SourceExtents>) {
        if let Some(m) = &mut self.monitor {
            m.sources = Some(sources);
            m.extents = extents;
        }
    }

    /// The open program monitor.
    pub fn monitor(&self) -> Option<&monitor::ProgramMonitor> {
        self.monitor.as_ref().map(|m| &m.monitor)
    }

    fn monitor_ui(&mut self, ctx: &egui::Context) {
        // Lane SMB-PR-NEST-2: the monitor follows the document (nested sequences, its own sequence)
        // on every refresh, whether or not the timeline panel is open.
        self.nest_sync_monitor();
        let Some(m) = &mut self.monitor else { return };
        if let Some(sources) = &m.sources {
            let _ = m.monitor.refresh(&m.clock, sources.as_ref(), m.extents.as_ref(), self.cancel);
        }
        let frame = m.monitor.shown().map(|f| f.frame);
        if frame != m.shown {
            m.shown = frame;
            m.texture = m.monitor.shown().map(|f| {
                let (w, h) = (f.image.width, f.image.height);
                let mut rgba = Vec::with_capacity((w as usize).saturating_mul(h as usize).saturating_mul(4));
                for y in 0..h {
                    for x in 0..w {
                        let p = f.image.pixel(x, y).unwrap_or([0.0; 4]);
                        rgba.extend(p.map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8));
                    }
                }
                let image = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
                ctx.load_texture("hsk-studio-monitor", image, egui::TextureOptions::NEAREST)
            });
        }
        let drawn = egui::TopBottomPanel::bottom(widget::id(monitor::widget::PANEL))
            .show(ctx, |ui| {
                if let Some(t) = &m.texture {
                    ui.image((t.id(), t.size_vec2()));
                }
                m.monitor.ui(ui, &m.clock)
            })
            .inner;
        self.drawn.push(monitor::widget::PANEL.into());
        self.drawn.extend(drawn.into_iter().map(String::from));
        if m.monitor.scheduler().transport() == monitor::Transport::Playing {
            ctx.request_repaint();
        }
    }

    /// Uses `display` for GPU frames (lane SMB-RENDER-GPU-SHARED-DEVICE): no read-back, no upload,
    /// no second device. The read-back path stays the fallback when the display refuses a frame.
    pub fn set_display(&mut self, display: Box<dyn GpuDisplay>) {
        self.display = Some(display);
        self.gpu = None;
        self.dirty = true;
    }

    /// Appends a line to the status log (hosts report their own setup there).
    pub fn status_line(&mut self, line: String) {
        self.say(line);
    }

    fn say(&mut self, line: String) {
        self.status.push(line);
        if self.status.len() > MAX_STATUS {
            let excess = self.status.len().saturating_sub(MAX_STATUS);
            self.status.drain(..excess);
        }
    }

    fn last_op(&self) -> Value {
        self.run.ops().last().cloned().unwrap_or(Value::Null)
    }

    fn op_error(&self) -> String {
        let op = self.last_op();
        op["error"].as_str().unwrap_or("failed").to_string()
    }

    /// Opens `path`: a recognised source format is imported and converted to native; anything else
    /// is opened as a native package. Bounded by `import::MAX_SOURCE_BYTES`.
    pub fn open(&mut self, path: &Path) -> Result<(), String> {
        let result = self.open_inner(path);
        match &result {
            Ok(()) => self.shell.remember(path),
            Err(e) => self.say(e.clone()),
        }
        result
    }

    fn open_inner(&mut self, path: &Path) -> Result<(), String> {
        let len = std::fs::metadata(path).map_err(|e| format!("open {}: {e}", path.display()))?.len();
        if len > crate::import::MAX_SOURCE_BYTES {
            return Err(format!("open {}: {len} bytes exceeds {}", path.display(), crate::import::MAX_SOURCE_BYTES));
        }
        let bytes = std::fs::read(path).map_err(|e| format!("open {}: {e}", path.display()))?;
        // Lane SMB-AUDIO-OUT-MIX-1: an output never plays the document or file this open replaces.
        #[cfg(all(feature = "audio-batch", feature = "audio-device"))]
        self.audio_out_close();
        // Audio files (WAV, MP3, FLAC, Ogg, AAC, AIFF) land in a score mixdown (module audio_import).
        #[cfg(feature = "media")]
        {
            if crate::import::sniff(&bytes).is_none() && audio_import::sniff(&bytes) {
                return self.open_audio_bytes(path, bytes);
            }
            self.audio = None;
        }
        let (package, receipt) = if crate::import::sniff(&bytes).is_some() {
            match self.run.open_import_detailed(&bytes) {
                Some((package, receipt)) => (package, Some(receipt)),
                None => return Err(format!("import {}: {}", path.display(), self.last_op())),
            }
        } else {
            if !self.run.open_bytes(&bytes) {
                return Err(format!("open {}: {}", path.display(), self.op_error()));
            }
            (bytes.clone(), None)
        };
        self.reset_menu_flags();
        // A save over this file compares it with what was read here (lane SMB-SESSION-WRITE-SAFETY-1).
        self.run.expect_on_disk(path, &bytes);
        let opened = hsk_studio_package::read_package(
            &package,
            &hsk_studio_package::Limits::default(),
            hsk_studio_folio::Budget::default(),
            &crate::harness::TrustAll,
            self.cancel,
        )
        .map_err(|e| format!("tiles {}: {}", path.display(), e.code()))?;
        let just_imported = receipt.is_some();
        let receipt = receipt.or_else(|| opened.import_bytes(ImportRole::Receipt).and_then(|b| serde_json::from_slice(b).ok()));
        let original = opened.import_bytes(ImportRole::Original).map(<[u8]>::to_vec);
        // Raster records (lane SMB-HARNESS-RENDER-RECORDS): rendered through composite's adapter; the
        // session entry `raster_records` supersedes them and both are validated after open (module place).
        self.records = None;
        let mut import_records = None;
        if let Some(bytes) = opened.import_bytes(ImportRole::Records) {
            match serde_json::from_slice::<hsk_studio_folio::StudioRasterRecords>(bytes) {
                Ok(r) => import_records = Some(r),
                Err(e) => self.say(format!("raster records not applied: {e}")),
            }
        }
        // Tile bodies come from the session (render-ready view of the opened revision).
        self.assets = self.run.render_assets().map_err(|e| format!("tiles {}: {e}", path.display()))?;
        self.edit = EditState { tool: self.edit.tool, combine: self.edit.combine, brush: self.edit.brush, ..EditState::default() };
        drop(opened);
        // A selection saved with the document comes back (session document entry `selection`).
        if let Some(bytes) = self.run.document_entry("selection").map(<[u8]>::to_vec) {
            match selection_store::decode(&bytes, &hsk_studio_pigment::selection::SelectionLimits::default()) {
                Ok(plane) => self.restore_selection(plane),
                Err(code) => self.say(format!("saved selection not restored: {code}")),
            }
        }
        self.receipt = receipt;
        self.attach_develop(original.as_deref(), just_imported);
        drop(original);
        self.source = Some(path.to_path_buf());
        self.place_opened(import_records);
        self.design_opened();
        // Lane SMB-BOARD-1 (review F1): board records of absent layers are dropped with a loss note.
        self.board_opened();
        self.selected = None;
        self.frame = None;
        self.render_error = None;
        self.dirty = true;
        self.fit = true;
        self.pan = egui::Vec2::ZERO;
        if self.save_input.is_empty() {
            self.save_input = path.with_extension("handshake").to_string_lossy().into_owned();
            if self.source.as_deref() == Some(Path::new(&self.save_input)) {
                self.save_input = path.with_extension("saved.handshake").to_string_lossy().into_owned();
            }
        }
        // Fonts kept with the document (lane SMB-ILLUSTRATOR-INTEROP-2) are drawable at once.
        self.adopt_document_fonts();
        let revision = self.run.snapshot().map_or(0, |s| s.document().revision);
        self.say(format!("opened {} (revision {revision}, {} tile assets)", path.display(), self.assets.len()));
        Ok(())
    }

    /// The layer tree in stack order, top-first, depth-first (the stack is Folio's graph: group
    /// inputs by ordinal, the root by graph outputs); layers outside any stack (no graph operation)
    /// follow their stacked siblings in document order.
    pub fn layers(&self) -> Vec<LayerRow> {
        let Some(snap) = self.run.snapshot() else {
            return Vec::new();
        };
        let doc = snap.document();
        let children = |parent: Option<&str>| -> Vec<&StudioLayer> {
            let stacked = layers::stack(doc, parent);
            let mut out: Vec<&StudioLayer> = stacked.iter().rev().filter_map(|id| doc.layers.iter().find(|l| &l.layer_id == id)).collect();
            out.extend(doc.layers.iter().filter(|l| {
                let under = match (&l.parent, parent) {
                    (Parent::Root(()), None) => true,
                    (Parent::Node(n), Some(p)) => n.node_id == p,
                    _ => false,
                };
                under && !stacked.contains(&l.layer_id)
            }));
            out
        };
        let mut rows = Vec::new();
        let mut stack: Vec<(&StudioLayer, usize)> = children(None).into_iter().rev().map(|l| (l, 0)).collect();
        while let Some((layer, depth)) = stack.pop() {
            rows.push(LayerRow {
                layer_id: layer.layer_id.clone(),
                name: layer.name.clone(),
                kind: layer.kind.clone(),
                depth,
                visible: layer.visible,
                opacity: layer.effective_appearance().opacity,
            });
            let next = depth.saturating_add(1);
            stack.extend(children(Some(&layer.layer_id)).into_iter().rev().map(|c| (c, next)));
        }
        rows
    }

    /// Shows or hides a layer through the layer panel's `layer.visible` control (descriptor-parsed,
    /// committed by the chronicle provider). Returns the new document revision.
    pub fn set_visible(&mut self, layer_id: &str, visible: bool) -> Result<u64, String> {
        self.commit(layer_id, panel::VISIBLE, if visible { "true" } else { "false" })
    }

    /// Sets a panel control of a layer from its text value (`layer.panel_set`, undoable). Returns the
    /// new revision.
    pub fn panel_set(&mut self, layer_id: &str, control: &str, text: &str) -> Result<u64, String> {
        self.commit(layer_id, control, text)
    }

    fn commit(&mut self, layer_id: &str, control: &str, text: &str) -> Result<u64, String> {
        if self.run.panel_set(layer_id, control, text, None) {
            let revision = self.run.snapshot().map_or(0, |s| s.document().revision);
            self.dirty = true;
            self.say(format!("{control} = {text} on {layer_id} (revision {revision})"));
            Ok(revision)
        } else {
            let e = format!("{control} on {layer_id} refused: {}", self.op_error());
            self.say(e.clone());
            Err(e)
        }
    }

    fn is_source(&self, path: &Path) -> bool {
        self.source.as_deref().is_some_and(|source| match (std::fs::canonicalize(source), std::fs::canonicalize(path)) {
            (Ok(a), Ok(b)) => a == b,
            _ => source == path,
        })
    }

    /// Exports the current composite (rendered first when the document changed) as PNG or JPEG through
    /// [`export::encode_frame`] and writes it atomically. Refuses the opened source path unless
    /// `overwrite` is set. Returns the export report (format, size, notes, backend, revision, path).
    pub fn export(&mut self, path: &Path, format: ExportFormat, overwrite: bool) -> Result<Value, String> {
        // Admission (lane SMB-R60-FOLLOWUPS-1, review F3 of c43f2d90): after the cheap path checks, which
        // `export_inner` refuses unadmitted, one export job through the bound JobPort before the first byte.
        let result = if path.as_os_str().is_empty() || (self.is_source(path) && !overwrite) {
            self.export_inner(path, format, overwrite)
        } else {
            match self.admit_export_job() {
                Ok(job) => {
                    let result = self.export_inner(path, format, overwrite);
                    self.settle_export_text(job, result, "export")
                }
                Err(r) => Err(format!("export {}: {} {}", path.display(), r.code, r.detail)),
            }
        };
        match &result {
            Ok(report) => self.say(format!("exported {} ({} bytes, {})", path.display(), report["bytes"], format.name())),
            Err(e) => self.say(e.clone()),
        }
        result
    }

    fn export_inner(&mut self, path: &Path, format: ExportFormat, overwrite: bool) -> Result<Value, String> {
        if path.as_os_str().is_empty() {
            return Err("export: no output path".into());
        }
        if self.is_source(path) && !overwrite {
            return Err(format!("export {}: refused, it is the opened source (tick overwrite to replace it)", path.display()));
        }
        self.render_if_dirty();
        let Some(shown) = self.frame.as_ref() else {
            let why = self.render_error.as_ref().map_or_else(|| "nothing open".to_string(), ToString::to_string);
            return Err(format!("export {}: no rendered frame ({why})", path.display()));
        };
        // A frame that lives only in the display texture is rendered again on the read-back path.
        let read_back;
        let frame = if shown.rgba8.is_empty() {
            let live = self.run.snapshot().ok_or_else(|| format!("export {}: nothing open", path.display()))?;
            let framed = self.framed_snapshot().map_err(|e| format!("export {}: {e}", path.display()))?;
            let snap = framed.as_ref().unwrap_or(live);
            let text = self.prepared_text().map_err(|e| format!("export {}: {e}", path.display()))?;
            let vectors = self.prepared_vectors().map_err(|e| format!("export {}: {e}", path.display()))?;
            read_back = render::render_full_with_records(snap, &self.assets, Some(&text), vectors.as_ref(), self.records.as_ref(), Prefer::Cpu, None, None, self.cancel).map_err(|e| format!("export {}: {e}", path.display()))?;
            &read_back
        } else {
            shown
        };
        let exported = export::encode_frame(frame, format).map_err(|code| format!("export {}: {code}", path.display()))?;
        export::write_atomic(path, &exported.bytes).map_err(|code| format!("export {}: {code}", path.display()))?;
        let mut report = exported.report();
        report["path"] = json!(path.to_string_lossy());
        report["backend"] = json!(frame.backend);
        report["revision"] = json!(frame.revision);
        report["render_notes"] = json!(frame.notes);
        Ok(report)
    }

    /// Saves the working session as a native package. Refuses the opened source path unless
    /// `overwrite` is set (the same guard as the CLI's `--save`).
    pub fn save(&mut self, path: &Path, overwrite: bool) -> Result<(), String> {
        if self.source.is_some() {
            let same = self.is_source(path);
            if same && !overwrite {
                let e = format!("save {}: refused, it is the opened source (tick overwrite to replace it)", path.display());
                self.say(e.clone());
                return Err(e);
            }
        }
        // The active selection is saved with the document (removed when there is none).
        let selection = self.edit.selection.as_ref().map(selection_store::encode);
        if let Err(code) = self.run.set_document_entry("selection", selection) {
            let e = format!("save {}: selection {code}", path.display());
            self.say(e.clone());
            return Err(e);
        }
        // The develop edit of a camera raw is saved with the document (session entry `develop`).
        if let Err(r) = self.store_develop_entry() {
            let e = format!("save {}: develop {r}", path.display());
            self.say(e.clone());
            return Err(e);
        }
        // Vector layers are saved only with their path records (lane SMB-ILLUSTRATOR-PEN).
        if let Err(r) = self.vector_save_check() {
            let e = format!("save {}: {r}", path.display());
            self.say(e.clone());
            return Err(e);
        }
        if self.save_run(path) {
            self.say(format!("saved {}", path.display()));
            Ok(())
        } else {
            let e = format!("save {}: {}", path.display(), self.op_error());
            self.say(e.clone());
            Err(e)
        }
    }

    /// Renders now if the document changed since the last frame.
    pub fn render_if_dirty(&mut self) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        if self.run.snapshot().is_none() {
            return;
        }
        if self.prefer == Prefer::Gpu && self.gpu.is_none() && self.display.is_none() {
            // Preview only: render::render_full declares the display clip in the plan's output stage
            // (render::preview_extensions, lane SMB-RENDER-SCENE-DISPLAY); exports keep their own clamping.
            self.gpu = Some(hsk_studio_render_gpu::GpuBackend::new(self.gpu_options));
        }
        let result = match (self.prepared_text(), self.prepared_vectors()) {
            (Ok(text), Ok(vectors)) => {
                let Some(live) = self.run.snapshot() else {
                    return;
                };
                let framed = match self.framed_snapshot() {
                    Ok(framed) => framed,
                    Err(e) => {
                        self.say(format!("render failed: {e}"));
                        self.render_error = Some(e);
                        self.frame = None;
                        self.texture = None;
                        return;
                    }
                };
                let snap = framed.as_ref().unwrap_or(live);
                render::render_full_with_records(snap, &self.assets, Some(&text), vectors.as_ref(), self.records.as_ref(), self.prefer, self.gpu.as_ref(), self.display.as_mut().map(|d| &mut **d as &mut dyn GpuDisplay), self.cancel)
            }
            (Err(e), _) => Err(RenderFail { code: "text", detail: e }),
            (_, Err(e)) => Err(RenderFail { code: "vector", detail: e }),
        };
        let Some(result) = self.gate_preview(result) else { return };
        self.proof.frame_changed();
        self.info.frame_changed();
        match result {
            Ok(frame) => {
                let line = format!("rendered revision {} with render-{} ({}x{}){}", frame.revision, frame.backend, frame.width, frame.height, if frame.notes.is_empty() { String::new() } else { format!("; {}", frame.notes.join("; ")) });
                self.frame = Some(frame);
                self.render_error = None;
                self.texture = None;
                self.say(line);
                self.echo_live_text_changes();
            }
            Err(e) => {
                self.say(format!("render failed: {e}"));
                self.render_error = Some(e);
                self.frame = None;
                self.texture = None;
            }
        }
    }

    /// Says each live text whose placed / overset glyph counts changed since the last render (lane
    /// SMB-VIEW-POLISH-1: a path edit re-flows the text bound to it); a story seen for the first
    /// time is recorded without a line (binding and converting say their own).
    fn echo_live_text_changes(&mut self) {
        let now: Vec<(String, String)> = self.live_text_lines().into_iter().map(|(_, id, line)| (id, line)).collect();
        let changed: Vec<String> = now.iter().filter(|(id, line)| self.live_text_seen.iter().any(|(i, l)| i == id && l != line)).map(|(_, l)| l.clone()).collect();
        self.live_text_seen = now;
        for line in changed {
            self.say(line);
        }
    }

    pub fn frame(&self) -> Option<&Frame> {
        self.frame.as_ref()
    }

    pub fn render_error(&self) -> Option<&RenderFail> {
        self.render_error.as_ref()
    }

    pub fn receipt(&self) -> Option<&Value> {
        self.receipt.as_ref()
    }

    pub fn run(&self) -> &Run<'static> {
        &self.run
    }

    /// Widget names drawn by the last [`Viewer::ui`] call (see [`widget`]).
    pub fn drawn(&self) -> &[String] {
        &self.drawn
    }

    pub fn select(&mut self, layer_id: Option<String>) {
        self.selected = layer_id;
    }

    /// Structured projection of the viewer for agents and tests.
    pub fn state_json(&self) -> Value {
        let rows: Vec<Value> = self
            .layers()
            .iter()
            .map(|r| json!({"id": r.layer_id, "name": r.name, "kind": r.kind, "depth": r.depth, "visible": r.visible, "opacity": r.opacity}))
            .collect();
        #[allow(unused_mut)]
        let mut state = json!({
            "source": self.source.as_ref().map(|p| p.to_string_lossy().into_owned()),
            "revision": self.run.snapshot().map(|s| s.document().revision),
            "layers": rows,
            "selected": self.selected,
            "frame": self.frame.as_ref().map(|f| json!({"width": f.width, "height": f.height, "backend": f.backend, "display_texture": f.texture.is_some(), "revision": f.revision, "notes": f.notes})),
            "render_error": self.render_error.as_ref().map(|e| json!({"code": e.code, "detail": e.detail})),
            "receipt": self.receipt.as_ref().map(|r| json!({"source_format": r["source_format"], "layers": r["layers"], "loss_entries": r["loss"].as_array().map_or(0, Vec::len), "blending_space": r["blending_space"]})),
            "edit": self.edit_json(),
            "develop": self.develop_json(),
            "ops": self.run.ops(),
            "status": self.status,
            "shell": self.shell_json(),
            "timeline": self.timeline_json(),
            "proof": self.proof_json(),
            "design": self.design_json(),
            "info": self.info_json(),
            "containers": self.containers_json(),
            "project_bin": self.project_bin_json(),
            "export_settings": self.export_settings_json(),
            "placed": self.placed_json(),
        });
        #[cfg(feature = "media")]
        {
            state["audio"] = self.audio_json();
        }
        #[cfg(feature = "audio-batch")]
        {
            state["mixer"] = self.mixer_json();
            state["waveform"] = self.waveform_json();
            state["spectral"] = self.spectral_json();
        }
        #[cfg(all(feature = "audio-batch", feature = "audio-device"))]
        {
            state["audio_out"] = self.audio_out_json();
        }
        state
    }

    // ----- egui ---------------------------------------------------------------------------

    /// Draws one frame. Never opens a window: the host (eframe in `desktop`, a bare
    /// `egui::Context` in tests) owns the context.
    pub fn ui(&mut self, ctx: &egui::Context) {
        self.drawn.clear();
        // Menu bar first: the top-most panel (module shell).
        self.shell_menu_ui(ctx);
        let mut open_request = None;
        let mut save_request = None;
        let mut export_request = None;
        egui::TopBottomPanel::top(widget::id("toolbar")).show(ctx, |ui| {
            // A vertical separator in a wrapping row takes all the height below it; bounding each
            // row keeps the toolbar one line per row instead of the whole window (lane
            // SMB-TIMELINE-UI-1: the bottom panels were pushed off-screen).
            let row = ui.spacing().interact_size.y;
            ui.horizontal_wrapped(|ui| {
                ui.set_max_height(row);
                ui.label("File");
                ui.add(egui::TextEdit::singleline(&mut self.path_input).id(widget::id(widget::PATH_FIELD)).hint_text("path to .psd .psb .tif .dng .cr2 .png .jpg .pdf .handshake").desired_width(360.0));
                self.drawn.push(widget::PATH_FIELD.into());
                if ui.add(egui::Button::new("Open")).on_hover_text("Import or open the file named in the path field").clicked() {
                    open_request = Some(PathBuf::from(self.path_input.trim()));
                }
                self.drawn.push(widget::OPEN_BUTTON.into());
                ui.separator();
                ui.label("Save as");
                ui.add(egui::TextEdit::singleline(&mut self.save_input).id(widget::id(widget::SAVE_FIELD)).hint_text("out.handshake").desired_width(260.0));
                self.drawn.push(widget::SAVE_FIELD.into());
                ui.checkbox(&mut self.overwrite, "overwrite source");
                self.drawn.push(widget::SAVE_OVERWRITE.into());
                if ui.add_enabled(self.run.snapshot().is_some(), egui::Button::new("Save")).clicked() {
                    save_request = Some(PathBuf::from(self.save_input.trim()));
                }
                self.drawn.push(widget::SAVE_BUTTON.into());
                let exportable = self.frame.is_some();
                if ui.add_enabled(exportable, egui::Button::new("Export PNG")).on_hover_text("Composite as PNG at the save path with extension .png").clicked() {
                    export_request = Some(ExportFormat::Png);
                }
                self.drawn.push(widget::EXPORT_PNG_BUTTON.into());
                if ui.add_enabled(exportable, egui::Button::new("Export JPEG")).on_hover_text("Composite as JPEG (quality 90, transparency flattened on white) at the save path with extension .jpg").clicked() {
                    export_request = Some(ExportFormat::Jpeg { quality: export::DEFAULT_JPEG_QUALITY });
                }
                self.drawn.push(widget::EXPORT_JPEG_BUTTON.into());
                ui.separator();
                let mut gpu = self.prefer == Prefer::Gpu;
                if ui.checkbox(&mut gpu, "GPU").on_hover_text("render-gpu with render-cpu fallback; off = render-cpu only").changed() {
                    self.prefer = if gpu { Prefer::Gpu } else { Prefer::Cpu };
                    self.dirty = true;
                }
                self.drawn.push(widget::RENDER_BACKEND.into());
                if let Some(f) = &self.frame {
                    ui.label(format!("render-{} r{}", f.backend, f.revision));
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.set_max_height(row);
                self.tools_ui(ui)
            });
        });
        self.shell_shortcuts(ctx);
        self.shortcuts(ctx);
        if let Some(path) = open_request {
            let _ = self.open(&path);
        }
        if let Some(path) = save_request {
            let overwrite = self.overwrite;
            let _ = self.save(&path, overwrite);
        }
        if let Some(format) = export_request {
            let path = PathBuf::from(self.save_input.trim()).with_extension(if format == ExportFormat::Png { "png" } else { "jpg" });
            let overwrite = self.overwrite;
            let _ = self.export(&path, format, overwrite);
        }
        self.render_if_dirty();

        if self.shell.show_status() {
            egui::TopBottomPanel::bottom(widget::id(widget::STATUS_PANEL)).resizable(true).default_height(90.0).show(ctx, |ui| {
                egui::ScrollArea::vertical().stick_to_bottom(true).show(ui, |ui| {
                    for line in &self.status {
                        ui.label(line);
                    }
                });
            });
            self.drawn.push(widget::STATUS_PANEL.into());
        }

        let mut toggles = Vec::new();
        let mut layer_action: Option<&'static str> = None;
        if self.shell.visible(shell::Panel::Layers) {
            egui::SidePanel::left(widget::id(widget::LAYER_PANEL)).resizable(true).default_width(240.0).show(ctx, |ui| {
                // A SidePanel keeps the width its content used last frame; the wrapped button row
                // uses less than it is given, so without this the panel narrows every frame to its
                // widest button (lane SMB-SHELL-ROW-WRAP-1). The panel keeps its default or dragged width.
                ui.set_min_width(ui.available_width());
                ui.heading("Layers");
                let open = self.run.snapshot().is_some();
                let has_selection = self.selected.is_some();
                ui.horizontal_wrapped(|ui| {
                    for (name, label, hover, needs_selection) in [
                        (widget::LAYER_NEW, "New", "New empty raster layer above the selected layer", false),
                        (widget::LAYER_DUPLICATE, "Dup", "Duplicate the selected layer (a group with its contents)", true),
                        (widget::LAYER_DELETE, "Del", "Delete the selected layer (a group with its contents)", true),
                        (widget::LAYER_UP, "Up", "Move the selected layer one step up", true),
                        (widget::LAYER_DOWN, "Down", "Move the selected layer one step down", true),
                        (widget::LAYER_GROUP, "Group", "Put the selected layer into a new group", true),
                        (widget::LAYER_UNGROUP, "Ungroup", "Move the selected group's layers out and delete the group", true),
                    ] {
                        let enabled = open && (has_selection || !needs_selection);
                        if wrap::wrap_item(ui, widget::id(name), label, egui::TextStyle::Button, |ui| ui.add_enabled(enabled, egui::Button::new(label))).on_hover_text(hover).clicked() {
                            layer_action = Some(name);
                        }
                        self.drawn.push(name.into());
                    }
                });
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for row in self.layers() {
                        ui.horizontal(|ui| {
                            ui.add_space(12.0 * row.depth as f32);
                            let mut visible = row.visible;
                            let vis_id = widget::layer(&row.layer_id, "visible");
                            if ui.push_id(widget::id(&vis_id), |ui| ui.checkbox(&mut visible, "")).inner.on_hover_text("Visible").changed() {
                                toggles.push((row.layer_id.clone(), visible));
                            }
                            self.drawn.push(vis_id);
                            let sel_id = widget::layer(&row.layer_id, "select");
                            let selected = self.selected.as_deref() == Some(row.layer_id.as_str());
                            let label = format!("{}  {:.0}%{}", row.name, row.opacity, if row.kind == "group" { "  (group)" } else { "" });
                            if ui.push_id(widget::id(&sel_id), |ui| ui.selectable_label(selected, label)).inner.clicked() {
                                self.selected = Some(row.layer_id.clone());
                            }
                            self.drawn.push(sel_id);
                        });
                    }
                });
            });
            self.drawn.push(widget::LAYER_PANEL.into());
        }
        for (layer, visible) in toggles {
            let _ = self.set_visible(&layer, visible);
        }
        if let Some(action) = layer_action {
            self.layer_action(action);
        }

        let mut commits = Vec::new();
        let (mut develop_changes, mut develop_ops) = (Vec::new(), Vec::new());
        let show_develop = self.develop.is_some() && self.shell.visible(shell::Panel::Develop);
        let show_properties = self.shell.visible(shell::Panel::Properties);
        if show_develop || show_properties {
            egui::SidePanel::right(widget::id(widget::PROPERTIES_PANEL)).resizable(true).default_width(300.0).show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    if show_develop {
                        ui.heading("Develop");
                        (develop_changes, develop_ops) = self.develop_ui(ui);
                        self.drawn.push(widget::DEVELOP_PANEL.into());
                        ui.separator();
                    }
                    if show_properties {
                        ui.heading("Properties");
                        commits = self.properties_ui(ui);
                        ui.separator();
                        ui.heading("Import receipt");
                        self.receipt_ui(ui);
                    }
                });
            });
        }
        if show_properties {
            self.drawn.push(widget::PROPERTIES_PANEL.into());
            self.drawn.push(widget::RECEIPT_PANEL.into());
        }
        for (layer, control, text) in commits {
            let _ = self.commit(&layer, &control, &text);
        }
        if !develop_changes.is_empty() {
            let changes: Vec<(&str, f64)> = develop_changes.iter().map(|(id, v)| (id.as_str(), *v)).collect();
            let _ = self.set_develop_many(&changes);
        }
        for op in develop_ops {
            let _ = self.develop_op(op);
        }
        // Info panel (module info): its own right side panel, inside the Properties / Develop panel.
        if self.panel_visible(shell::Panel::Info) {
            self.render_if_dirty();
            self.info_ui(ctx);
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(if self.edit.selection.is_some() { 120 } else { 1000 }));
        self.render_if_dirty();

        // Hosted surfaces; WORKSPACE > Panels shows and hides them (module shell).
        if self.shell.visible(shell::Panel::Timeline) {
            self.timeline_ui(ctx);
        }
        if self.shell.visible(shell::Panel::ProgramMonitor) {
            self.monitor_ui(ctx);
        }
        if self.shell.visible(shell::Panel::SourceMonitor) {
            self.source_monitor_ui(ctx);
        }
        #[cfg(feature = "media")]
        self.audio_ui(ctx);
        #[cfg(feature = "audio-batch")]
        if self.shell.visible(shell::Panel::Mixer) {
            self.mixer_ui(ctx);
        }
        #[cfg(feature = "audio-batch")]
        if self.shell.visible(shell::Panel::WaveformEditor) {
            self.waveform_ui(ctx);
        }
        #[cfg(feature = "audio-batch")]
        if self.shell.visible(shell::Panel::SpectralDisplay) {
            self.spectral_ui(ctx);
        }
        self.shell_windows_ui(ctx);
        self.proof_ui(ctx);
        if let Some((play, last)) = &mut self.prototype
            && self.shell.visible(shell::Panel::PrototypePlayer)
        {
            let now = std::time::Instant::now();
            let ms = u64::try_from(now.duration_since(*last).as_millis()).unwrap_or(u64::MAX);
            *last = now;
            let drawn = play.ui(ctx, ms);
            self.drawn.extend(drawn.into_iter().map(String::from));
        }
        egui::CentralPanel::default().show(ctx, |ui| self.canvas_ui(ui));
    }

    /// Controls-descriptor panel of the selected layer; returns the routed commits to perform.
    fn properties_ui(&mut self, ui: &mut egui::Ui) -> Vec<(String, String, String)> {
        let mut commits = Vec::new();
        let Some(layer_id) = self.selected.clone() else {
            ui.label("Select a layer.");
            return commits;
        };
        let Some(layer) = self.run.snapshot().and_then(|s| s.document().layers.iter().find(|l| l.layer_id == layer_id).cloned()) else {
            ui.label("The selected layer is gone.");
            return commits;
        };
        let mut built = match panel::build(&PanelValues::of(&layer)) {
            Ok(p) => p,
            Err(e) => {
                ui.colored_label(egui::Color32::RED, format!("panel: {}", e.code()));
                return commits;
            }
        };
        ui.label(format!("{} ({})", layer.name, layer.layer_id));
        let outcome = hsk_studio_controls::egui_adapter::show_panel_and_apply(ui, &built.registry, &mut built.store, None);
        for change in outcome.changes.iter().filter(|c| c.is_undo_step()) {
            match built.routes.get(&change.control_id).copied() {
                Some(Route::ChronicleName | Route::ChronicleVisible | Route::ChronicleOpacity | Route::ChronicleBlendMode) => {
                    let text = match &change.new {
                        hsk_studio_controls::Value::Bool(b) => b.to_string(),
                        hsk_studio_controls::Value::Text(t) => t.clone(),
                        other => built.registry.get(&change.control_id).map_or_else(String::new, |s| s.format_value(other)),
                    };
                    commits.push((layer_id.clone(), change.control_id.clone(), text));
                }
                Some(Route::None(reason)) => self.say(format!("{} is read-only here: {reason}", change.control_id)),
                None => self.say(format!("{} has no commit route", change.control_id)),
            }
        }
        // The instance inspector, bound contextually to an instance layer (module design, STU-DS-160).
        self.design_section_ui(ui, &layer_id);
        // Auto layout of the selected frame or grid child (lane SMB-FIG-GRID-2, STU-DS-160).
        self.auto_layout_ui(ui);
        ui.small("Name, Visible, Opacity and Blend mode commit through the session (chronicle, undoable). Fill opacity, Clipped and Isolation are read-only: chronicle has no property for them.");
        commits
    }

    fn receipt_ui(&mut self, ui: &mut egui::Ui) {
        let Some(r) = &self.receipt else {
            ui.label("No import receipt (a native package without import entries, or nothing open).");
            return;
        };
        ui.label(format!("source format: {}", r["source_format"].as_str().unwrap_or("?")));
        ui.label(format!("layers: {}", r["layers"]));
        if let Some(colour) = r.get("colour") {
            ui.label(format!("colour: {}", colour["status"].as_str().unwrap_or("?")));
        }
        let loss = r["loss"].as_array().cloned().unwrap_or_default();
        // One wrapping label per entry (lane SMB-VIEW-POLISH-1, F-R41-3): the former three-column
        // Grid does not wrap, and its widest row (measured at 900 x 700: `document/layer_extras |
        // transformed | merged_image_oracle_unknown`, 411 px) opened Properties at 445 px instead
        // of its default; the panel now keeps its width and the entry wraps inside it.
        egui::CollapsingHeader::new(format!("Loss entries ({})", loss.len())).id_salt(widget::id("receipt.loss")).default_open(true).show(ui, |ui| {
            ui.push_id(widget::id("receipt.loss.rows"), |ui| {
                ui.add(egui::Label::new(egui::RichText::new("path / kind / code").strong()).wrap());
                for e in &loss {
                    let [path, kind, code] = ["path", "kind", "code"].map(|k| e[k].as_str().unwrap_or(""));
                    ui.add(egui::Label::new(format!("{path} / {kind} / {code}")).wrap());
                }
            });
        });
        if let Some(np) = r["not_proven"].as_array() {
            egui::CollapsingHeader::new(format!("Not proven ({})", np.len())).id_salt(widget::id("receipt.not_proven")).show(ui, |ui| {
                for v in np {
                    ui.label(v.as_str().unwrap_or(""));
                }
            });
        }
    }

    fn canvas_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if ui.push_id(widget::id(widget::FIT_BUTTON), |ui| ui.button("Fit")).inner.clicked() {
                self.fit = true;
                self.pan = egui::Vec2::ZERO;
            }
            self.drawn.push(widget::FIT_BUTTON.into());
            if ui.push_id(widget::id(widget::ACTUAL_SIZE_BUTTON), |ui| ui.button("1:1")).inner.clicked() {
                self.fit = false;
                self.zoom = 1.0;
                self.pan = egui::Vec2::ZERO;
            }
            self.drawn.push(widget::ACTUAL_SIZE_BUTTON.into());
            let mut zoom = self.zoom;
            if ui.push_id(widget::id(widget::ZOOM_SLIDER), |ui| ui.add(egui::Slider::new(&mut zoom, 0.05..=16.0).logarithmic(true).text("zoom"))).inner.changed() {
                self.zoom = zoom;
                self.fit = false;
            }
            self.drawn.push(widget::ZOOM_SLIDER.into());
        });
        if let Some(e) = &self.render_error {
            ui.colored_label(egui::Color32::RED, format!("render failed: {e}"));
        }
        // Proof view (module proof): the proof texture replaces the frame's on the canvas only.
        let proof_texture = if self.frame.is_some() { self.proof_canvas_texture(ui.ctx()) } else { None };
        if proof_texture.is_none() {
            self.proof_canvas_unproofed();
        }
        let Some(frame) = &self.frame else {
            if self.run.snapshot().is_none() {
                ui.label("Open a file: File > Open… (Ctrl+O), File > Open Recent, or type its path above and press Open (or pass it as the first argument).");
            }
            return;
        };
        let (w, h) = (frame.width, frame.height);
        let id = match (proof_texture, frame.texture) {
            (Some(id), _) => id,
            // Rendered on the host's device straight into this texture: nothing to upload.
            (None, Some(id)) => id,
            (None, None) => self
                .texture
                .get_or_insert_with(|| {
                    let image = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &frame.rgba8);
                    ui.ctx().load_texture("hsk-studio-ui.view.texture", image, egui::TextureOptions::NEAREST)
                })
                .id(),
        };
        let (fx, fy) = (frame.x as f32, frame.y as f32);
        let (rect, response) = ui.allocate_exact_size(ui.available_size(), egui::Sense::click_and_drag());
        self.drawn.push(widget::CANVAS.into());
        let size = egui::vec2(w as f32, h as f32);
        if self.fit {
            self.zoom = (rect.width() / size.x).min(rect.height() / size.y).clamp(0.05, 16.0);
        }
        let tool = self.edit.tool;
        if tool == Tool::View && response.dragged() {
            let d = response.drag_delta();
            self.pan = egui::vec2(self.pan.x + d.x, self.pan.y + d.y);
            self.fit = false;
        }
        if response.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll != 0.0 {
                self.zoom = (self.zoom * (1.0 + scroll * 0.002)).clamp(0.05, 16.0);
                self.fit = false;
            }
        }
        let centre = egui::pos2(rect.center().x + self.pan.x, rect.center().y + self.pan.y);
        let shown = egui::Rect::from_center_size(centre, egui::vec2(size.x * self.zoom, size.y * self.zoom));
        let zoom = self.zoom;
        // Screen <-> document pixels.
        let to_doc = |p: egui::Pos2| [f64::from(fx + (p.x - shown.min.x) / zoom), f64::from(fy + (p.y - shown.min.y) / zoom)];
        let to_screen = |d: [f32; 2]| egui::pos2(shown.min.x + (d[0] - fx) * zoom, shown.min.y + (d[1] - fy) * zoom);

        // Info panel (module info): the position under the pointer, the canvas mapping, and a
        // canvas click while it picks (sampler / eyedropper) instead of the tool.
        self.info.hover = response.hover_pos().map(to_doc);
        self.info.view = Some(([shown.min.x, shown.min.y], zoom, [fx, fy]));
        let info_pick = self.info_pick_active();
        if info_pick {
            if response.clicked()
                && let Some(p) = response.interact_pointer_pos()
            {
                let [x, y] = to_doc(p);
                self.info_canvas_click(x, y);
            }
        } else if tool.is_vector() {
            self.vector_gesture(ui, &response, &to_doc, zoom);
        } else if tool != Tool::View {
            if response.drag_started() {
                self.edit.gesture.clear();
            }
            if response.dragged()
                && let Some(p) = response.interact_pointer_pos()
            {
                // Tablet pressure when the platform reports a touch force; the mouse is pressure 1.
                let force = ui.input(|i| i.events.iter().rev().find_map(|e| if let egui::Event::Touch { force: Some(f), .. } = e { Some(*f) } else { None }));
                let [x, y] = to_doc(p);
                let sample = StrokeSample { x, y, pressure: Some(force.unwrap_or(1.0).clamp(0.0, 1.0)), time_ms: None };
                match tool {
                    Tool::RectSelect | Tool::EllipseSelect if self.edit.gesture.len() >= 2 => {
                        if let Some(last) = self.edit.gesture.last_mut() {
                            *last = sample;
                        }
                    }
                    _ => self.edit.gesture.push(sample),
                }
            }
            if response.drag_stopped() {
                let points: Vec<[f64; 2]> = self.edit.gesture.iter().map(|s| [s.x, s.y]).collect();
                let samples = std::mem::take(&mut self.edit.gesture);
                let corners = (points.first().copied(), points.last().copied());
                let _ = match (tool, corners) {
                    (Tool::QuickSelect | Tool::MagneticLasso | Tool::Liquify | Tool::RefineBrush, _) => self.ps_gesture(tool, &samples),
                    (Tool::RectSelect, (Some(a), Some(b))) => self.select_rect(a[0].min(b[0]), a[1].min(b[1]), (a[0] - b[0]).abs(), (a[1] - b[1]).abs()),
                    (Tool::EllipseSelect, (Some(a), Some(b))) => self.select_ellipse(a[0].min(b[0]), a[1].min(b[1]), (a[0] - b[0]).abs(), (a[1] - b[1]).abs()),
                    (Tool::Lasso, _) => self.select_lasso(&points),
                    (Tool::Gradient, (Some(a), Some(b))) => self.fill_drag(a, b).map(|_| ()),
                    (Tool::Brush, _) => match self.selected.clone() {
                        Some(layer) => self.paint(&layer, &samples).map(|_| ()),
                        None => {
                            self.say("brush: select a raster layer in the layer panel first".into());
                            Ok(())
                        }
                    },
                    _ => Ok(()),
                };
            }
            // On an open path: path text; inside a closed path: area text; else point text (lane
            // SMB-VIEW-POLISH-1, module vector `text_click`).
            if tool == Tool::Text && response.clicked()
                && let Some(p) = response.interact_pointer_pos()
            {
                let _ = self.text_click(to_doc(p), vector::HIT_RADIUS_SCREEN / f64::from(zoom.max(0.01)), "Text");
            }
            if tool == Tool::MagicWand && response.clicked()
                && let Some(p) = response.interact_pointer_pos()
            {
                let [x, y] = to_doc(p);
                let _ = self.ps_click(x, y);
            }
            if tool == Tool::FloodFill && response.clicked()
                && let Some(p) = response.interact_pointer_pos()
            {
                let [x, y] = to_doc(p);
                let _ = self.fill_click(x, y);
            }
        }

        let painter = ui.painter_at(rect);
        checker(&painter, shown.intersect(rect));
        painter.image(id, shown, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), egui::Color32::WHITE);

        // Gesture preview.
        let g: Vec<egui::Pos2> = self.edit.gesture.iter().map(|s| to_screen([s.x as f32, s.y as f32])).collect();
        let line = egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(40, 140, 255));
        match (tool, g.first(), g.last()) {
            (Tool::RectSelect, Some(a), Some(b)) => {
                painter.rect_stroke(egui::Rect::from_two_pos(*a, *b), 0.0, line, egui::StrokeKind::Middle);
            }
            (Tool::EllipseSelect, Some(a), Some(b)) => {
                let r = egui::Rect::from_two_pos(*a, *b);
                let pts: Vec<egui::Pos2> = (0..=64)
                    .map(|i| {
                        let t = i as f32 / 64.0 * std::f32::consts::TAU;
                        egui::pos2(r.center().x + r.width() / 2.0 * t.cos(), r.center().y + r.height() / 2.0 * t.sin())
                    })
                    .collect();
                painter.add(egui::Shape::line(pts, line));
            }
            (Tool::Lasso | Tool::Brush | Tool::QuickSelect | Tool::MagneticLasso | Tool::Liquify | Tool::RefineBrush, Some(_), Some(_)) => {
                let stroke = if tool == Tool::Brush {
                    let [r, gg, bb] = self.edit.brush.rgb8;
                    egui::Stroke::new((self.edit.brush.diameter_px as f32 * zoom).max(1.0), egui::Color32::from_rgba_unmultiplied(r, gg, bb, 120))
                } else {
                    line
                };
                painter.add(egui::Shape::line(g, stroke));
            }
            (Tool::Gradient, Some(a), Some(b)) => {
                painter.line_segment([*a, *b], line);
            }
            _ => {}
        }

        self.vector_overlay(&painter, &to_screen);

        // Marching ants: the 50 % outline of the selection, black under white dashes that move.
        if !self.edit.ants.is_empty() {
            let phase = (ui.input(|i| i.time) * 12.0 % 8.0) as f32;
            let mut shapes = Vec::with_capacity(self.edit.ants.len().saturating_mul(2));
            for seg in &self.edit.ants {
                let pts = [to_screen(seg[0]), to_screen(seg[1])];
                if !rect.intersects(egui::Rect::from_two_pos(pts[0], pts[1]).expand(1.0)) {
                    continue;
                }
                shapes.push(egui::Shape::line_segment(pts, egui::Stroke::new(1.0_f32, egui::Color32::BLACK)));
                shapes.extend(egui::Shape::dashed_line_with_offset(&pts, egui::Stroke::new(1.0_f32, egui::Color32::WHITE), &[4.0], &[4.0], phase));
            }
            painter.extend(shapes);
        }
    }

    /// Tool row: tools, selection combine mode, brush settings, undo/redo (all with stable ids).
    fn tools_ui(&mut self, ui: &mut egui::Ui) {
        ui.label("Tool");
        for tool in Tool::ALL {
            let name = widget::tool(tool.key());
            let hover = match tool {
                Tool::View => "Drag pans the view",
                Tool::RectSelect => "Drag a rectangular selection",
                Tool::EllipseSelect => "Drag an elliptical selection",
                Tool::Lasso => "Drag a freehand selection",
                Tool::Brush => "Paint on the selected raster layer (clipped to the selection)",
                Tool::Text => "Click an open vector path for text on the path, inside a closed vector path for area text, elsewhere for a point-text layer (size and colour from the text size and brush colour)",
                Tool::MagicWand | Tool::QuickSelect | Tool::MagneticLasso | Tool::Liquify | Tool::RefineBrush => select_liquify::tool_hover(tool),
                Tool::Gradient | Tool::FloodFill => fill_tools::tool_hover(tool),
                other => vector::tool_hover(other),
            };
            if wrap::wrap_item(ui, widget::id(&name), tool.label(), egui::TextStyle::Button, |ui| ui.selectable_label(self.edit.tool == tool, tool.label())).on_hover_text(hover).clicked() {
                self.set_tool(tool);
            }
            self.drawn.push(name);
        }
        let mut vector_drawn = Vec::new();
        self.vector_options_ui(ui, &mut vector_drawn);
        self.drawn.extend(vector_drawn);
        let mut ps_drawn = Vec::new();
        self.ps_options_ui(ui, &mut ps_drawn);
        self.drawn.extend(ps_drawn);
        let mut fill_drawn = Vec::new();
        self.fill_options_ui(ui, &mut fill_drawn);
        self.drawn.extend(fill_drawn);
        ui.separator();
        let mut combine = self.edit.combine;
        wrap::wrap_measured(ui, widget::id(widget::COMBINE), |ui| {
            egui::ComboBox::from_label("combine").selected_text(edit::combine_key(combine)).show_ui(ui, |ui| {
                for mode in [CombineMode::Replace, CombineMode::Extend, CombineMode::Diminish, CombineMode::Intersect] {
                    ui.selectable_value(&mut combine, mode, edit::combine_key(mode));
                }
            });
        });
        self.drawn.push(widget::COMBINE.into());
        if combine != self.edit.combine {
            self.set_combine(combine);
        }
        if wrap::wrap_item(ui, widget::id(widget::CLEAR_SELECTION), "Deselect", egui::TextStyle::Button, |ui| ui.add_enabled(self.edit.selection.is_some(), egui::Button::new("Deselect"))).clicked() {
            self.clear_selection();
        }
        self.drawn.push(widget::CLEAR_SELECTION.into());
        ui.separator();
        let mut brush = self.edit.brush;
        wrap::wrap_measured(ui, widget::id(widget::BRUSH_SIZE), |ui| ui.add(egui::Slider::new(&mut brush.diameter_px, 1.0..=500.0).logarithmic(true).text("size")));
        self.drawn.push(widget::BRUSH_SIZE.into());
        wrap::wrap_measured(ui, widget::id(widget::BRUSH_HARDNESS), |ui| ui.add(egui::Slider::new(&mut brush.hardness_pct, 0.0..=100.0).text("hard")));
        self.drawn.push(widget::BRUSH_HARDNESS.into());
        wrap::wrap_measured(ui, widget::id(widget::BRUSH_OPACITY), |ui| ui.add(egui::Slider::new(&mut brush.opacity_pct, 0.0..=100.0).text("opacity")));
        self.drawn.push(widget::BRUSH_OPACITY.into());
        wrap::wrap_measured(ui, widget::id(widget::BRUSH_COLOUR), |ui| ui.color_edit_button_srgb(&mut brush.rgb8));
        self.drawn.push(widget::BRUSH_COLOUR.into());
        if brush != self.edit.brush {
            self.set_brush(brush);
        }
        ui.separator();
        let history = self.run.history();
        let can = |k: &str| history[k].as_array().is_some_and(|a| !a.is_empty());
        if wrap::wrap_item(ui, widget::id(widget::UNDO_BUTTON), "Undo", egui::TextStyle::Button, |ui| ui.add_enabled(can("undo"), egui::Button::new("Undo"))).on_hover_text("Ctrl+Z").clicked() {
            let _ = self.undo();
        }
        self.drawn.push(widget::UNDO_BUTTON.into());
        if wrap::wrap_item(ui, widget::id(widget::REDO_BUTTON), "Redo", egui::TextStyle::Button, |ui| ui.add_enabled(can("redo"), egui::Button::new("Redo"))).on_hover_text("Ctrl+Shift+Z / Ctrl+Y").clicked() {
            let _ = self.redo();
        }
        self.drawn.push(widget::REDO_BUTTON.into());
    }

    /// Runs a layer-panel button (a widget name of [`widget`]) on the selected layer.
    pub fn layer_action(&mut self, action: &str) {
        let selected = self.selected.clone();
        let result = match (action, selected.as_deref()) {
            (widget::LAYER_NEW, _) => self.new_raster_layer("Layer").map(|_| ()),
            (widget::LAYER_DUPLICATE, Some(id)) => self.duplicate_layer(id).map(|_| ()),
            (widget::LAYER_DELETE, Some(id)) => self.delete_layer(id).map(|_| ()),
            (widget::LAYER_UP, Some(id)) => self.shift_layer(id, true).map(|_| ()),
            (widget::LAYER_DOWN, Some(id)) => self.shift_layer(id, false).map(|_| ()),
            (widget::LAYER_GROUP, Some(id)) => self.group_layers(&[id.to_string()], "Group").map(|_| ()),
            (widget::LAYER_UNGROUP, Some(id)) => self.ungroup(id).map(|_| ()),
            _ => Err(format!("{action}: select a layer first")),
        };
        if let Err(e) = result {
            self.say(e);
        }
    }

    /// Ctrl+Z / Ctrl+Shift+Z / Ctrl+Y when no text field has keyboard focus.
    fn shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.wants_keyboard_input() {
            return;
        }
        let redo_shift = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::Z);
        let redo_y = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::Y);
        let undo = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::Z);
        if ctx.input_mut(|i| i.consume_shortcut(&redo_shift) || i.consume_shortcut(&redo_y)) {
            let _ = self.redo();
        } else if ctx.input_mut(|i| i.consume_shortcut(&undo)) {
            let _ = self.undo();
        }
    }
}

/// Transparency checkerboard behind the image.
fn checker(painter: &egui::Painter, rect: egui::Rect) {
    if !rect.is_positive() {
        return;
    }
    painter.rect_filled(rect, 0.0, egui::Color32::from_gray(200));
    let step = 12.0;
    let mut y = rect.top();
    let mut row = 0u32;
    while y < rect.bottom() {
        let mut x = rect.left() + if row.is_multiple_of(2) { 0.0 } else { step };
        while x < rect.right() {
            let cell = egui::Rect::from_min_max(egui::pos2(x, y), egui::pos2((x + step).min(rect.right()), (y + step).min(rect.bottom())));
            painter.rect_filled(cell, 0.0, egui::Color32::from_gray(150));
            x += 2.0 * step;
        }
        y += step;
        row = row.wrapping_add(1);
    }
}
