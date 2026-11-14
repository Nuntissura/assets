//! Folio composition adapter (feature `motion`, lane SMB-COMPOSITE-COMPOSITION-ADAPTER): plays a
//! stored `StudioComposition` (Folio `hsk.studio.composition@1`). [`CompositionTemporalSource`]
//! reads the record set once (validated by Folio's `validate_composition_records`, so parent,
//! precomposition and matte references are acyclic), builds one motion `Property` per keyframe
//! stream (motion owns keyframe evaluation, STU-CMP-002) and evaluates a frame:
//!
//! - Timing windows: a layer exists for `in_point <= tick < out_point` (STU-MOT-006).
//! - Opacity: authored `LayerAppearance` opacity times the `opacity` stream (percent).
//! - Transform (STU-MOT-013, After Effects layer model): layer space has its origin at the top-left
//!   of the layer's content (raster tiles: the union of their placements); content point `x` lands
//!   at `position + R(rotation) S(scale) (x - anchor)` in composition pixels. Without streams the
//!   layer keeps its authored placement: the default anchor is the content centre and the default
//!   position is the content origin plus that anchor (identity).
//! - Anchor stream (STU-MOT-013a, layer space) and parent chain (STU-MOT-008): the content matrix is
//!   the layer's own transform followed by every parent's, so a parent's position, rotation and
//!   scale move the child (any affine, shear included); parenting never inherits opacity, blend
//!   mode or matte. Source time: [`CompositionTemporalSource::source_tick`] maps a composition
//!   tick through `start_time` and the rational `stretch`.
//! - The composition's resampling filter is DECLARED by the source ([`DEFAULT_COMPOSITION_FILTER`]
//!   = bilinear unless [`CompositionTemporalSource::with_filter`] picks another; STU-MOT-007 names
//!   `bilinear | bicubic` and no default; Folio stores no `resample_filter`, so this is the
//!   adapter's stated reading).
//!
//! - Track mattes (STU-CMP-030): a layer's matte names ANOTHER layer of the same composition (any
//!   stack position, one matte may serve several layers); the matte layer is evaluated at the tick
//!   (its window, opacity, transform, parent chain and own matte; its `visible` flag does not
//!   matter) and carried as [`SceneMatte`]; a matte source never renders on its own (STU-CMP-030:
//!   by default the matte layer does not render); outside its window the matte is absent.
//! - Precompositions (STU-MOT-005 `composition`): a layer whose record names a nested composition
//!   (its Folio layer is a content-less `group`) shows that composition evaluated at the layer's
//!   source tick ([`CompositionTemporalSource::source_tick`]: `start_time`, `stretch`, reverse);
//!   outside `[0, duration)` of the nested composition it shows nothing; the nested composition's
//!   background is not drawn (transparent, the After Effects nesting behaviour as Studio reads it,
//!   UNVERIFIED); nesting is bounded by [`MAX_PRECOMP_DEPTH`]. `collapse_transformations` joins
//!   the nested layers to this composition (2D: their matrices follow the layer's; 3D, lane
//!   SMB-AE-3D-3: they join the outer 3D run, `crate::three_d` module docs).
//! - 3D layers, cameras and lights (lanes SMB-AE-3D, -2, -3): `crate::three_d` module docs.
//!
//! [`CompositionTemporalSource::scene_at`] returns the folio-free [`SceneComposition`] that
//! `composition::lower_scene` / `render_scene` lower and render. The type also implements
//! [`TemporalSource`] for `lower_frame` over a document whose graph mirrors the composition stack.
//!
//! Refused typed (never ignored): records Folio refuses (`Document`), an unknown composition id
//! (`DanglingInput`), a stale revision, layer content other than raster tiles or a null layer
//! (`composition_layer_content`; a null layer is a Folio `group` layer with a `group` payload,
//! since Folio binds no `null` kind), clipped or masked layers (`composition_layer_clipped`,
//! `composition_layer_mask`), a pass-through blend on a content layer, sampled opacity outside
//! `0..=100` (`InvalidState`), a precomposition layer whose Folio payload is not a content-less
//! group (`composition_precomp_payload`), a precomposition, a matted layer or a matte source on
//! the document-graph path (`composition_precomp_on_document_graph`,
//! `composition_track_matte_on_document_graph`). Not modelled (Folio stores none of them, so
//! nothing is dropped): 3D layers and cameras/lights, motion blur, expressions, frame blending,
//! `preserve_source_visibility` of a matte (the spec default, not rendered, is applied).
//!
//! Time remap, frame blending and assisted roto (lane SMB-AE-ROTO-WIRING; STU-MOT-045,
//! STU-MOT-007a, STU-CMP-034): a layer's Folio `time_remap` record is lowered to a motion
//! `TimeRemap` over the source timing of its nested composition (duration, frame duration) when
//! the source is read; a remap attached by a caller with
//! [`CompositionTemporalSource::with_time_remap`] (lane SMB-AE-ROTO-TIMEREMAP) overrides it. Either
//! replaces `start_time` / `stretch` for that layer's source time. A precomposition layer with a
//! remap, a frame-blending method other than `off` or a roto record is FRAME SAMPLED: motion's
//! `frame_sample` over the nested composition's frames picks the frame pair (`off` = the frame
//! containing the source tick, held at the last frame); a non-zero weight under `frame_mix` /
//! `pixel_motion` yields [`crate::composition::SceneContent::FrameBlended`] of the two nested frames,
//! otherwise the nested composition plays at the frame's start tick. A precomposition without any
//! of the three keeps the exact-tick sampling of the stretch rule (unchanged). Refused typed: any
//! of the three on a layer that is not a precomposition, frame blending or roto on a collapsed
//! precomposition ([`COMPOSITION_TIME_SOURCE`]), roto together with frame blending
//! ([`COMPOSITION_ROTO_FRAME_BLENDING`]). Roto: module `roto`
//! ([`CompositionTemporalSource::propagate_roto`], [`CompositionTemporalSource::with_roto`]).
#![deny(clippy::arithmetic_side_effects)]

use super::motion::sample;
use super::{LayerFrameState, LayerTiming, TemporalError, TemporalSource};
use crate::composition::{
    OwnedMask, SceneComposition, SceneContent, SceneLayer, SceneMatte, SceneMatteMode, SceneTile,
    StaticContent, Surface,
};
use crate::lower_extensions::{REFUSE_ADJUSTMENT_RECORD, adjustment_for, is_adjustment_layer};
use super::{FrameLowering, FrameRequest, lower_frame_with_inputs};
use crate::composition::{SceneContext, render_scene};
use crate::{
    Limits, NodeAddr, RenderInputs, StepStatus, evaluate_with_inputs, lower, lower_with_inputs,
};
use hsk_studio_pigment::render_plan::{
    LayerExtension, MaskFormat, MaskInput, PlanNode, PlanNodeId, PlanSources, SourceKey, TilePlanes,
};
use std::collections::BTreeSet;
use hsk_studio_pigment::Mask;
use hsk_studio_pigment::adjust_math::AdjustmentOp;
use hsk_studio_pigment::effect_math::window::stack_support_px;
use hsk_studio_pigment::render_plan::{AlphaConvention, ColourTag, OutputTarget, PlanLimits, SampleFormat};
use crate::evaluate_static::tile_rects;
use crate::{CompositeError, TileInfoSource};
use hsk_studio_accord::{CancellationToken, Ticks};
use hsk_studio_folio::{
    Budget, Payload, ProfileBinding, validate_document, Resolver, Snapshot, StudioComposition,
    StudioCompositionRecords, StudioInterpolation, StudioLayerProperty, StudioLayerTiming,
    StudioMatteMode, StudioPropertyStream, StudioRgba, StudioTrackMatte, TileRef,
    validate_composition_records,
};
use hsk_studio_motion::{Interpolation, Keyframe, MotionError, Property, TemporalTangent};
use hsk_studio_pigment::Rect;
use hsk_studio_pigment::blend_math::{BlendSpace, StudioBlendMode};
use hsk_studio_pigment::transform_math::{Affine2, ResampleFilter};
use std::collections::BTreeMap;
use std::sync::Arc;

mod effects;
mod roto;
pub use effects::{COMPOSITION_EFFECT_CONTENT, COMPOSITION_EFFECT_KERNEL, COMPOSITION_EFFECT_OPTION, EffectColourProfiles};
pub use roto::{
    COMPOSITION_ROTO_NOT_PROPAGATED, ROTO_FRAME_LOST, ROTO_LEARNED_MODEL_LANE, ROTO_MODEL_UNAVAILABLE,
    RotoFrameReceipt, RotoFrameState, RotoLimits, RotoMatteFrame, RotoMattes, RotoReceipt, RotoRun, RotoSegmentation,
    RotoSegmentedFrame,
};

/// A time remap, frame blending or roto record on a layer whose source has no frames (not a
/// precomposition), or frame blending / roto on a collapsed precomposition (module docs).
pub const COMPOSITION_TIME_SOURCE: &str = "composition_time_source";
/// Roto and frame blending on one layer (the matte belongs to one source frame).
pub const COMPOSITION_ROTO_FRAME_BLENDING: &str = "composition_roto_frame_blending";

/// The resampling filter a composition declares unless the caller picks another (module docs).
pub const DEFAULT_COMPOSITION_FILTER: ResampleFilter = ResampleFilter::Bilinear;

/// Refusal keys (`TemporalError::Unsupported::feature`).
pub const COMPOSITION_LAYER_CONTENT: &str = "composition_layer_content";
pub const COMPOSITION_LAYER_CLIPPED: &str = "composition_layer_clipped";
pub const COMPOSITION_LAYER_MASK: &str = "composition_layer_mask";
pub const COMPOSITION_LAYER_PASS_THROUGH: &str = "composition_layer_pass_through";
pub const COMPOSITION_PRECOMP_COLLAPSE: &str = "composition_precomp_collapse_transformations";
/// A collapsed precomposition with a blend mode other than normal or with a track matte.
pub const COMPOSITION_COLLAPSE_BLEND: &str = "composition_collapse_blend_mode";
pub const COMPOSITION_COLLAPSE_MATTE: &str = "composition_collapse_matte";
pub const COMPOSITION_PRECOMP_PAYLOAD: &str = "composition_precomp_payload";
pub const COMPOSITION_PRECOMP_ON_DOCUMENT_GRAPH: &str = "composition_precomp_on_document_graph";
/// Precomposition nesting bound of [`CompositionTemporalSource::scene_at`] (Folio refuses cycles;
/// the record set holds at most 64 compositions).
pub const MAX_PRECOMP_DEPTH: usize = 16;
pub const COMPOSITION_TRACK_MATTE_ON_DOCUMENT_GRAPH: &str = "composition_track_matte_on_document_graph";
pub const COMPOSITION_LAYER_NOT_IN_GRAPH: &str = "composition_layer_not_in_graph";
pub const COMPOSITION_SPACE: &str = "composition_space";
pub const COMPOSITION_BACKGROUND_PROFILE: &str = "composition_background_profile";
pub const COMPOSITION_BACKGROUND_LINEAR_LIGHT: &str = "composition_background_linear_light";

/// Everything [`CompositionTemporalSource::new`] reads. `budget` and `resolver` are the ones the
/// snapshot was opened with (Folio validates the records against the document).
#[derive(Clone, Copy)]
pub struct CompositionInput<'a> {
    pub snapshot: &'a Snapshot,
    pub expected_revision: u64,
    pub records: &'a StudioCompositionRecords,
    pub composition_id: &'a str,
    pub budget: Budget,
    pub resolver: &'a dyn Resolver,
    pub blend_space: BlendSpace,
    /// Plane hashes and sample format of each raster tile (as `lower_frame`).
    pub info: &'a dyn TileInfoSource,
    /// Colour tag of the composition's plans (`blend_space` must equal `space.blend_space`);
    /// static subtrees are lowered for it.
    pub space: ColourTag,
    /// Raster records, prepared text and vectors for layers drawn through the static path
    /// (masks, effects, blur, adjustments, vector and text layers).
    pub inputs: RenderInputs<'a>,
}

#[derive(Clone, Debug)]
struct Streams {
    anchor: Option<Property>,
    position: Option<Property>,
    scale: Option<Property>,
    rotation: Option<Property>,
    opacity: Option<Property>,
}

#[derive(Clone, Debug)]
enum Content {
    None,
    Tiles { tiles: Vec<SceneTile>, bounds: Rect },
    /// A static subtree; `bounds` = the content extent (layer space), `content.rect` adds support.
    /// `unlinked`: the layer's unlinked vector mask as a composition-space alpha matte
    /// (`crate::composition::unlinked_mask_matte`, lane SMB-COMPOSITE-VECTOR-MASK-2).
    Static { content: Box<StaticContent>, bounds: Rect, unlinked: Option<Box<SceneMatte>> },
    /// An adjustment layer.
    Adjustment(AdjustmentOp),
    /// A composition adjustment layer with an effect stack (STU-CMP-015; lane
    /// SMB-MOTION-COMMANDS-2): kind `adjustment`, payload `group`; its stack runs over everything
    /// beneath it ([`crate::composition::SceneContent::AdjustmentEffects`]).
    AdjustmentStack,
    /// A nested composition; `bounds` = `(0, 0, width, height)` of it.
    Precomp {
        composition_id: String,
        /// STU-MOT-006 collapse transformations: the nested layers join this composition.
        collapse: bool,
        bounds: Rect,
    },
}

impl Content {
    fn bounds(&self) -> Option<Rect> {
        match self {
            Self::None | Self::Adjustment(_) | Self::AdjustmentStack => None,
            Self::Tiles { bounds, .. } | Self::Precomp { bounds, .. } | Self::Static { bounds, .. } => {
                Some(*bounds)
            }
        }
    }
    fn origin(&self) -> [f64; 2] {
        self.bounds().map_or([0.0, 0.0], |b| [b.x as f64, b.y as f64])
    }
}

#[derive(Clone, Debug)]
struct CompLayer {
    layer_id: String,
    timing: StudioLayerTiming,
    parent: Option<String>,
    matte: Option<StudioTrackMatte>,
    clipped: bool,
    visible: bool,
    mode: StudioBlendMode,
    opacity: f64,
    fill_opacity: f64,
    streams: Streams,
    content: Content,
    /// Corner pin (lane SMB-AE-KEY-TRACK-3): the layer-space quad `from` and the `to` stream.
    pin: Option<(Quad, Property)>,
    /// Mask paths (lane SMB-AE-KEY-TRACK-3), in order.
    masks: Option<LayerMasks>,
    /// 3D members (lane SMB-AE-3D; `crate::three_d`).
    three_d: Option<Box<Layer3d>>,
    /// Lane SMB-AE-ROTO-WIRING: frame blending, the nested source timing of a precomposition, the
    /// lowered Folio time remap and the roto record.
    blending: hsk_studio_folio::StudioFrameBlending,
    source: Option<hsk_studio_motion::SourceTiming>,
    remap: Option<hsk_studio_motion::TimeRemap>,
    roto: Option<Box<hsk_studio_folio::StudioAssistedRoto>>,
    /// The running effect-stack entries (lane SMB-AE-EFFECT-STACK-1; module `effects`).
    effects: Vec<effects::EffectStream>,
}

/// A layer's own 3D transform: anchor, position, X/Y scale, rotation (lane SMB-AE-3D-2).
type Own3d = ([f64; 3], [f64; 3], [f64; 2], crate::three_d::Mat3);
/// One plane of a pending 3D run: the plane, its material, and the colour tag and revision of the
/// run's rank mattes.
type RunPlane = (crate::three_d::Plane3d, crate::three_d::Material, ColourTag, u64);

/// The clip base of the next clipped layer while a scene is assembled (lane SMB-AE-3D-3).
enum ClipBase<'a> {
    /// An unclipped content layer and its evaluated scene layer.
    Layer { source: &'a CompLayer, layer: Box<SceneLayer> },
    Adjustment,
    /// A collapsed 3D precomposition (its layers joined the run; no single base alpha).
    Collapsed,
}

/// The 3D streams of a layer (STU-CMP-035, STU-MOT-013) and, for a camera layer, its zoom and
/// point of interest (STU-CMP-040/040a). A light layer (STU-CMP-045) renders nothing itself.
#[derive(Clone, Debug)]
struct Layer3d {
    position_z: Option<Property>,
    anchor_z: Option<Property>,
    rotation_x: Option<Property>,
    rotation_y: Option<Property>,
    orientation: Option<Property>,
    camera: Option<(Property, Option<Property>)>,
    /// The camera's `depth_of_field` switch and keyed members by name (STU-CMP-040).
    camera_dof: bool,
    camera_values: BTreeMap<String, Property>,
    light: Option<Box<LightStreams>>,
    /// Material switches (STU-CMP-045a) and the keyed material members by name.
    material: hsk_studio_folio::StudioMaterialOptions,
    material_values: BTreeMap<String, Property>,
    /// Colour tag and revision of the run's rank mattes.
    space: ColourTag,
    revision: u64,
}

/// A light layer's streams (STU-CMP-045).
#[derive(Clone, Debug)]
struct LightStreams {
    kind: hsk_studio_folio::StudioLightType,
    falloff: hsk_studio_folio::StudioLightFalloff,
    casts_shadows: bool,
    colour: Property,
    intensity: Property,
    point_of_interest: Option<Property>,
    values: BTreeMap<String, Property>,
}

fn keyed_map(layer_id: &str, m: &BTreeMap<String, hsk_studio_folio::StudioKeyedValue>) -> Result<BTreeMap<String, Property>, TemporalError> {
    m.iter().map(|(k, v)| Ok((k.clone(), keyed_property(layer_id, v)?))).collect()
}

/// A named member at `tick`, else its Folio default (`hsk_studio_folio::bound`).
fn named_at(layer_id: &str, values: &BTreeMap<String, Property>, name: &str, tick: i64, cancel: &CancellationToken) -> Result<Vec<f64>, TemporalError> {
    let n = hsk_studio_folio::bound(name).map_or(1, |b| b.components);
    match sample(layer_id, values.get(name), n, tick, cancel)? {
        Some(v) => Ok(v),
        None => Ok(hsk_studio_folio::bound(name).map(|b| b.default.to_vec()).unwrap_or_else(|| vec![0.0; n])),
    }
}

/// The motion `Property` of a Folio keyed value, through the same keyframe conversion as a
/// transform stream.
pub(crate) fn keyed_property(layer_id: &str, v: &hsk_studio_folio::StudioKeyedValue) -> Result<Property, TemporalError> {
    property(
        layer_id,
        &StudioPropertyStream {
            // Only the keyframe conversion of `property` is used; the component count is the value's.
            property: StudioLayerProperty::Position,
            static_value: v.static_value.clone(),
            keyframes: v.keyframes.clone(),
            static_implied: false,
        },
    )
}

/// One mask of a layer: the Folio mask's id, mode, inverted and closed flags, its path stream and
/// its optional feather, opacity and expansion streams (lane SMB-AE-MASK-FEATHER-1).
#[derive(Clone, Debug)]
struct LayerMask {
    mask_id: String,
    mode: hsk_studio_folio::StudioCompositionMaskMode,
    inverted: bool,
    closed: bool,
    path: Property,
    feather: Option<Property>,
    opacity: Option<Property>,
    expansion: Option<Property>,
}

/// Masks at a tick with their shapes, the input of `mask_paths::mask_coverage_shaped`.
type ShapedMasks = Vec<(crate::mask_paths::MaskAtTick, crate::mask_paths::MaskShape)>;

/// The masks of one layer, plus the colour tag and revision their matte plan is built with.
#[derive(Clone, Debug)]
struct LayerMasks {
    masks: Vec<LayerMask>,
    space: ColourTag,
    revision: u64,
}
impl LayerMasks {
    /// Every mask at `tick`: its path and its shape, each stream sampled like the path (absent
    /// streams take the identity shape: no feather, opacity 1, no expansion).
    fn at(&self, layer_id: &str, tick: i64, cancel: &CancellationToken) -> Result<ShapedMasks, TemporalError> {
        let mut at = Vec::with_capacity(self.masks.len());
        for m in &self.masks {
            let path = sample(layer_id, Some(&m.path), m.path.dimension(), tick, cancel)?.unwrap_or_default();
            let mut shape = crate::mask_paths::MaskShape::default();
            if let Some(v) = sample(layer_id, m.feather.as_ref(), hsk_studio_folio::StudioCompositionMask::FEATHER_COMPONENTS, tick, cancel)? {
                shape.feather_px = [v[0], v[1]];
            }
            if let Some(v) = sample(layer_id, m.opacity.as_ref(), 1, tick, cancel)? {
                shape.opacity = v[0];
            }
            if let Some(v) = sample(layer_id, m.expansion.as_ref(), 1, tick, cancel)? {
                shape.expansion_px = v[0];
            }
            at.push((crate::mask_paths::MaskAtTick { mode: m.mode, inverted: m.inverted, closed: m.closed, path }, shape));
        }
        Ok(at)
    }

    /// The combined shaped coverage of the masks at `tick` over `rect` (`mask_paths`
    /// `mask_coverage_shaped`; `max_pixels` bounds every plane, the feather-grown one included). A
    /// refusal names the mask: `Unsupported { layer_id: "<layer>/masks/<mask_id>", feature: code }`.
    fn coverage(
        &self,
        layer_id: &str,
        tick: i64,
        cancel: &CancellationToken,
        matrix: &Affine2,
        rect: Rect,
        max_pixels: u64,
    ) -> Result<Option<Vec<f32>>, TemporalError> {
        let at = self.at(layer_id, tick, cancel)?;
        crate::mask_paths::mask_coverage_shaped(&at, matrix, rect, max_pixels).map_err(|r| {
            let mask_id = self.masks.get(r.mask).map_or("", |m| m.mask_id.as_str());
            unsupported(&format!("{layer_id}/masks/{mask_id}"), r.code)
        })
    }
}

/// The plane bound of a layer's mask coverage: the rect itself, or the clip-plane maximum when that
/// is larger (room for a feather's support around the rect).
fn mask_plane_bound(rect_pixels: u64) -> u64 {
    rect_pixels.max(crate::vector::MAX_CLIP_PIXELS)
}

/// The motion `Property` of a mask's path stream (the vertex list), through the same keyframe
/// conversion as a transform stream.
fn mask_property(layer_id: &str, m: &hsk_studio_folio::StudioCompositionMask) -> Result<Property, TemporalError> {
    property(
        layer_id,
        &StudioPropertyStream {
            // Only the keyframe conversion of `property` is used; the component count is the path's.
            property: StudioLayerProperty::Position,
            static_value: m.static_value.clone(),
            keyframes: m.keyframes.clone(),
            static_implied: false,
        },
    )
}

type Quad = [[f64; 2]; 4];

/// The motion `Property` of a Folio corner pin's `to` stream (8 components), through the same
/// keyframe conversion as a transform stream.
fn pin_property(layer_id: &str, pin: &hsk_studio_folio::StudioCornerPin) -> Result<Property, TemporalError> {
    property(
        layer_id,
        &StudioPropertyStream {
            // Only the keyframe conversion of `property` is used; the component count is the pin's.
            property: StudioLayerProperty::Position,
            static_value: pin.static_value.clone(),
            keyframes: pin.keyframes.clone(),
            static_implied: false,
        },
    )
}

/// One layer's sampled transform group.
struct Parts {
    anchor: [f64; 2],
    position: [f64; 2],
    scale: [f64; 2],
    rotation: f64,
}

#[derive(Clone, Debug)]
struct Comp {
    composition_id: String,
    width: u32,
    height: u32,
    ticks_per_frame: u64,
    duration: u64,
    background: Option<[f32; 4]>,
    /// STU-CMP-055a immersive frame parameters (lane SMB-AE-3D-2).
    immersive: Option<hsk_studio_folio::StudioImmersiveSettings>,
    /// Topmost first, as stored (STU-MOT-009).
    layers: Vec<CompLayer>,
}

/// A stored composition ready to be evaluated at any tick (module docs).
#[derive(Clone, Debug)]
pub struct CompositionTemporalSource {
    /// Procedural layers from Folio motion records (lane SMB-AE-MOTION-RECORDS,
    /// `super::motion_records`); `None` = none.
    pub(super) motion: Option<Box<super::motion_records::MotionLayers>>,
    root: String,
    /// The root and every composition it reaches through precomposition layers.
    comps: BTreeMap<String, Comp>,
    filter: ResampleFilter,
    tiles: BTreeMap<String, TileRef>,
    /// Motion blur of 3D layers per composition id (lane SMB-AE-3D-3,
    /// [`CompositionTemporalSource::with_motion_blur`]).
    blur: BTreeMap<String, Blur>,
    /// Time remap per layer id (lane SMB-AE-ROTO-TIMEREMAP,
    /// [`CompositionTemporalSource::with_time_remap`]).
    remaps: BTreeMap<String, hsk_studio_motion::TimeRemap>,
    /// Roto mattes per layer id (lane SMB-AE-ROTO-WIRING, [`CompositionTemporalSource::with_roto`]).
    roto: BTreeMap<String, Arc<RotoMattes>>,
}

/// The shutter of one composition and its blurred layers (Folio
/// `StudioCompositionMotionSettings`, master switch on, shutter angle above 0).
#[derive(Clone, Debug)]
struct Blur {
    shutter_angle: f64,
    shutter_phase: f64,
    samples: u32,
    layers: BTreeSet<String>,
}

/// A motion-blur setting the adapter refuses: shutter angle outside `0..=720`, phase outside
/// `-360..=360`, samples outside `2..=64` or non-finite values (lane SMB-AE-3D-3).
pub const COMPOSITION_MOTION_BLUR_PARAMETERS: &str = "composition_motion_blur_parameters";
/// A blurred layer the planar renderer does not blur: a 2D layer, a light or a collapsed 3D
/// precomposition (only 3D planes and the camera are sampled across the shutter).
pub const COMPOSITION_MOTION_BLUR_LAYER: &str = "composition_motion_blur_layer";
/// A motion-blurred 3D run with a plane whose blend mode is not normal (the run is averaged as one
/// unit and composited normally).
pub const COMPOSITION_MOTION_BLUR_BLEND: &str = "composition_motion_blur_blend_mode";

/// A layer that needs the static path: a vector, text or live boolean group layer, an enabled mask,
/// a vector clip or vector mask record (lanes SMB-COMPOSITE-CLIP-RECORDS, -VECTOR-MASK),
/// or a raster-records entry (effects, blur, mask parameters, Blend-If, knockout).
fn needs_static(input: &CompositionInput<'_>, dl: &hsk_studio_folio::StudioLayer) -> bool {
    match &dl.payload {
        Payload::Vector { .. } | Payload::Text { .. } => true,
        Payload::Group => input.inputs.vectors.is_some_and(|v| v.knows(&dl.layer_id)),
        _ => {
            dl.appearance
                .as_ref()
                .and_then(|a| a.mask.as_ref())
                .is_some_and(|m| m.enabled)
                || input.inputs.records.is_some_and(|r| r.layer(&dl.layer_id).is_some())
                || input
                    .inputs
                    .vectors
                    .is_some_and(|v| v.clip(&dl.layer_id).is_some() || v.mask(&dl.layer_id).is_some())
        }
    }
}

/// The static subtree of one document layer for a composition (`SceneContent::Static`): the
/// document's own lowering (`lower_with_inputs`, raster records, prepared text and vectors) rooted at
/// the layer's graph operation, with the layer's opacity at 100 % and its blend mode normal (both
/// are applied by the composition after the transform, STU-CMP-010 steps 6 and 8), its fill
/// opacity, masks, effects and blur kept (steps 2-4). The surface is the layer's content extent
/// grown by the effect and blur support of its envelope. `None` = the layer draws nothing.
fn static_content(
    input: &CompositionInput<'_>,
    layer_id: &str,
    composition: Rect,
    cancel: &CancellationToken,
) -> Result<Option<(StaticContent, Rect, Option<SceneMatte>)>, TemporalError> {
    let doc = input.snapshot.document();
    // An unlinked vector mask stays in composition space: it leaves the static subtree and becomes
    // an alpha matte of its plane (lane SMB-COMPOSITE-VECTOR-MASK-2).
    let unlinked = input.inputs.vectors.and_then(|v| match v.mask(layer_id) {
        Some(Ok(m)) if !m.linked => Some(m.clone()),
        _ => None,
    });
    let stripped = match (&unlinked, input.inputs.vectors) {
        (Some(_), Some(v)) => Some(v.without_mask(layer_id)),
        _ => None,
    };
    let inputs = RenderInputs {
        records: input.inputs.records,
        text: input.inputs.text,
        vectors: stripped.as_ref().or(input.inputs.vectors),
    };
    let unlinked = match unlinked {
        Some(m) => Some(
            crate::composition::unlinked_mask_matte_in(&m, layer_id, input.space, doc.revision, composition)
                .map_err(TemporalError::from)?,
        ),
        None => None,
    };
    let op = doc
        .graph
        .operations
        .iter()
        .find(|o| o.layer_id == layer_id)
        .ok_or_else(|| unsupported(layer_id, COMPOSITION_LAYER_NOT_IN_GRAPH))?;
    let port = op
        .outputs
        .first()
        .ok_or_else(|| unsupported(layer_id, COMPOSITION_LAYER_NOT_IN_GRAPH))?;
    let root = NodeAddr {
        layer_id: layer_id.to_owned(),
        operation_key: op.operation_key.clone(),
        port_key: port.port_key.clone(),
    };
    let mut frame = doc.clone();
    let layer = frame
        .layers
        .iter_mut()
        .find(|l| l.layer_id == layer_id)
        .ok_or_else(|| CompositeError::DanglingInput(layer_id.to_owned()))?;
    layer.visible = true;
    if let Some(a) = layer.appearance.as_mut() {
        a.opacity = 100.0;
        a.blend_mode = hsk_studio_folio::BLEND_NORMAL;
        // Clipping applies in the composition stack (SceneLayer::clipped), not in the subtree.
        a.clipped = false;
    }
    let snap = validate_document(frame, input.budget, cancel, input.resolver)
        .map_err(|e| TemporalError::Document(format!("{:?}:{}", e.code, e.target)))?;
    let plan = lower(&snap, doc.revision, input.space.blend_space, &Limits::default(), cancel)?;
    let report = evaluate_with_inputs(&plan, &snap, &inputs, cancel)?;
    let step = report
        .step(&root)
        .ok_or_else(|| CompositeError::DanglingInput(layer_id.to_owned()))?;
    if let StepStatus::Unavailable(code) = &step.status {
        return Err(CompositeError::Unavailable(format!("{layer_id}:{code}")).into());
    }
    let Some(bounds) = step.extent else {
        return Ok(None);
    };
    let target = OutputTarget {
        extent: bounds,
        format: SampleFormat::RgbF32Le,
        alpha: AlphaConvention::Straight,
        space: input.space,
    };
    let low = lower_with_inputs(&plan, &report, &snap, &inputs, &root, target, input.info)?;
    // Effect and blur support around the content (the static extent is the content's own).
    let mut margin = 0u32;
    for e in &low.extensions.layers {
        let fx = if e.effects.is_empty() {
            0
        } else {
            stack_support_px(&e.effects).map_err(|_| CompositeError::Overflow)?
        };
        let blur = match &e.blur {
            Some(b) => b.support_px().map_err(|_| CompositeError::Overflow)?,
            None => 0,
        };
        margin = margin
            .checked_add(fx)
            .and_then(|m| m.checked_add(blur))
            .ok_or(CompositeError::Overflow)?;
    }
    let grow = |v: u32| v.checked_add(margin.checked_mul(2)?);
    let rect = Rect {
        x: bounds.x.checked_sub(i64::from(margin)).ok_or(CompositeError::Overflow)?,
        y: bounds.y.checked_sub(i64::from(margin)).ok_or(CompositeError::Overflow)?,
        width: grow(bounds.width).ok_or(CompositeError::Overflow)?,
        height: grow(bounds.height).ok_or(CompositeError::Overflow)?,
    };
    let mut plan = low.plan.clone();
    plan.target.extent = rect;
    plan.validate(&PlanLimits::default()).map_err(CompositeError::Plan)?;
    let mut content = StaticContent {
        plan,
        extensions: low.extensions.clone(),
        rect,
        tiles: BTreeMap::new(),
        masks: BTreeMap::new(),
        owned_masks: BTreeMap::new(),
        owned_tiles: BTreeMap::new(),
    };
    for (key, t) in &low.sources {
        content.tiles.insert(*key, format!("{}/{}", t.layer_id, t.object_key));
    }
    for (key, tiles) in &low.mask_sources {
        let id: Vec<String> = tiles.iter().map(|t| format!("{}/{}", t.layer_id, t.object_key)).collect();
        content.masks.insert(*key, id.join("|"));
    }
    for (key, source) in &low.image_sources {
        content.tiles.insert(*key, source.clone());
    }
    let own = |m: Mask<'_>| OwnedMask {
        bounds: m.bounds,
        sample_format: m.sample_format.to_owned(),
        bytes: m.bytes.to_vec(),
        stride_bytes: m.stride_bytes,
        sha256: m.sha256,
    };
    for (key, layer) in &low.text_masks {
        let m = input
            .inputs
            .text
            .and_then(|t| t.plane(layer))
            .and_then(|p| p.mask())
            .ok_or_else(|| CompositeError::Unavailable(format!("{layer}:text_layer_not_prepared")))?;
        content.owned_masks.insert(*key, own(m));
    }
    if let Some(vectors) = inputs.vectors {
        let keys = low
            .vector_masks
            .iter()
            .map(|(k, _)| *k)
            .chain(low.vector_rows.iter().map(|(k, _, _)| *k))
            // Vector clip and vector mask planes (lanes SMB-COMPOSITE-CLIP-RECORDS, -VECTOR-MASK):
            // the static subtree carries them, so they move with the layer (linked).
            .chain(low.clip_planes.iter().map(|(k, _)| *k));
        for key in keys {
            if let Some(m) = low.vector_mask(key, vectors) {
                content.owned_masks.insert(key, own(m));
            } else if let Some(t) = low.vector_paint(key, vectors, input.space) {
                content.owned_tiles.insert(
                    key,
                    Surface {
                        width: t.width,
                        height: t.height,
                        colour: t.colour.to_vec(),
                        alpha: t.alpha.to_vec(),
                        colour_sha256: t.colour_sha256,
                        alpha_sha256: t.alpha_sha256,
                    },
                );
            }
        }
    }
    Ok(Some((content, bounds, unlinked)))
}

fn unsupported(layer_id: &str, feature: &'static str) -> TemporalError {
    TemporalError::Unsupported {
        layer_id: layer_id.to_owned(),
        feature,
    }
}

fn interpolation(i: StudioInterpolation) -> Interpolation {
    match i {
        StudioInterpolation::Linear => Interpolation::Linear,
        StudioInterpolation::Bezier => Interpolation::Bezier,
        StudioInterpolation::ContinuousBezier => Interpolation::ContinuousBezier,
        StudioInterpolation::AutoBezier => Interpolation::AutoBezier,
        StudioInterpolation::Hold => Interpolation::Hold,
    }
}

/// Motion `Property` of one Folio stream (the mapping SMB-FOLIO-COMPOSITION documents).
pub(crate) fn property(layer_id: &str, s: &StudioPropertyStream) -> Result<Property, TemporalError> {
    let tangents = |t: &[hsk_studio_folio::StudioTemporalTangent]| -> Vec<TemporalTangent> {
        t.iter()
            .map(|t| TemporalTangent {
                speed: t.speed,
                influence: t.influence,
            })
            .collect()
    };
    let keys = s
        .keyframes
        .iter()
        .map(|k| Keyframe {
            time: Ticks::new(k.time),
            value: k.value.clone(),
            in_interp: interpolation(k.in_interp),
            out_interp: interpolation(k.out_interp),
            in_tangent: tangents(&k.in_tangent),
            out_tangent: tangents(&k.out_tangent),
        })
        .collect();
    Property::new(s.property.wire(), s.static_value.clone(), keys).map_err(|e: MotionError| {
        TemporalError::Source {
            layer_id: layer_id.to_owned(),
            code: e.code().to_owned(),
        }
    })
}

/// A background colour in plan units (no conversion: the vector-paint rule).
fn background(
    c: &StudioRgba,
    blending: &ProfileBinding,
    space: BlendSpace,
    composition_id: &str,
) -> Result<[f32; 4], TemporalError> {
    if let ProfileBinding::Assigned(p) = &c.colour_profile_id
        && !matches!(blending, ProfileBinding::Assigned(b) if b == p)
    {
        return Err(unsupported(composition_id, COMPOSITION_BACKGROUND_PROFILE));
    }
    // Folio validates the components `0..=1`.
    #[allow(clippy::cast_possible_truncation)]
    let rgba = [c.r as f32, c.g as f32, c.b as f32, c.a as f32];
    if space == BlendSpace::LinearLight && rgba[..3].iter().any(|v| *v != 0.0 && *v != 1.0) {
        return Err(unsupported(composition_id, COMPOSITION_BACKGROUND_LINEAR_LIGHT));
    }
    Ok(rgba)
}

fn bounds_of(rects: &[Rect]) -> Result<Option<Rect>, TemporalError> {
    let mut acc: Option<(i64, i64, i64, i64)> = None;
    for r in rects {
        let (x1, y1) = r.end().map_err(|_| CompositeError::Overflow)?;
        acc = Some(match acc {
            None => (r.x, r.y, x1, y1),
            Some((a, b, c, d)) => (a.min(r.x), b.min(r.y), c.max(x1), d.max(y1)),
        });
    }
    let Some((x0, y0, x1, y1)) = acc else {
        return Ok(None);
    };
    let w = x1.checked_sub(x0).and_then(|v| u32::try_from(v).ok());
    let h = y1.checked_sub(y0).and_then(|v| u32::try_from(v).ok());
    match (w, h) {
        (Some(width), Some(height)) => Ok(Some(Rect {
            x: x0,
            y: y0,
            width,
            height,
        })),
        _ => Err(CompositeError::Overflow.into()),
    }
}

/// A nested layer of a collapsed precomposition re-expressed in the outer composition: its matrix
/// (and its matte layer's) followed by `outer`, its opacity times `opacity`.
fn collapse_into(mut l: SceneLayer, outer: &Affine2, opacity: f64) -> SceneLayer {
    place_after(&mut l, outer);
    l.opacity *= opacity;
    l
}

/// `outer` after the matrix of `l` and of every matte layer in its chain (mattes keep their own
/// opacity; only their placement follows the collapse).
fn place_after(l: &mut SceneLayer, outer: &Affine2) {
    l.matrix = l.matrix.then(*outer);
    if let Some(src) = l.matte.as_mut().and_then(|m| m.layer.as_mut()) {
        place_after(src, outer);
    }
}

/// `floor((tick - start_time) * denominator / numerator)` in `i128` (see
/// [`CompositionTemporalSource::source_tick`]); `None` for a zero stretch or a result outside `i64`.
fn map_source(t: &StudioLayerTiming, tick: i64) -> Option<i64> {
    let offset = i128::from(tick).checked_sub(i128::from(t.start_time))?;
    let scaled = offset.checked_mul(i128::from(t.stretch.denominator))?;
    let divisor = i128::from(t.stretch.numerator);
    let mut q = scaled.checked_div(divisor)?;
    let r = scaled.checked_rem(divisor)?;
    if r != 0 && ((r < 0) != (divisor < 0)) {
        q = q.checked_sub(1)?;
    }
    i64::try_from(q).ok()
}

impl CompositionTemporalSource {
    /// Read and validate the records (module docs). Every refusal is typed; nothing is dropped.
    pub fn new(input: &CompositionInput<'_>, cancel: &CancellationToken) -> Result<Self, TemporalError> {
        cancel.check().map_err(|_| TemporalError::Composite(CompositeError::Canceled))?;
        let doc = input.snapshot.document();
        if doc.revision != input.expected_revision {
            return Err(CompositeError::StaleRevision {
                expected: input.expected_revision,
                actual: doc.revision,
            }
            .into());
        }
        if input.space.blend_space != input.blend_space {
            return Err(unsupported(input.composition_id, COMPOSITION_SPACE));
        }
        validate_composition_records(input.records, doc, input.budget, cancel, input.resolver)
            .map_err(|e| TemporalError::Document(format!("{:?}:{}", e.code, e.target)))?;
        let mut tiles = BTreeMap::new();
        let mut comps = BTreeMap::new();
        let mut pending = vec![input.composition_id.to_owned()];
        while let Some(id) = pending.pop() {
            if comps.contains_key(&id) {
                continue;
            }
            let comp = input
                .records
                .composition(&id)
                .ok_or_else(|| CompositeError::DanglingInput(id.clone()))?;
            let read = Self::read(comp, input, &mut tiles, cancel)?;
            for l in &read.layers {
                if let Content::Precomp { composition_id, .. } = &l.content {
                    pending.push(composition_id.clone());
                }
            }
            comps.insert(id, read);
        }
        Ok(Self {
            motion: None,
            root: input.composition_id.to_owned(),
            comps,
            filter: DEFAULT_COMPOSITION_FILTER,
            tiles,
            blur: BTreeMap::new(),
            remaps: BTreeMap::new(),
            roto: BTreeMap::new(),
        })
    }

    /// Motion blur of 3D layers (lane SMB-AE-3D-3; STU-MOT-004 `shutter_angle`, `shutter_phase`,
    /// `samples_per_frame` "Motion-blur samples for 3D layers", STU-MOT-005 per-layer opt-in under
    /// the composition's master switch; Folio `StudioCompositionMotionSettings`). For a composition
    /// with the master switch on and a shutter angle above 0, a frame at tick `t` samples the
    /// shutter at `t + tpf (phase + angle (k + 0.5) / n) / 360`, `k = 0..n` (centred stratified
    /// samples, rounded to the nearest tick; Studio reading, After Effects UNVERIFIED, D5): every
    /// listed 3D plane (and the active camera when its layer is listed) is evaluated at each sample
    /// tick, unlisted planes, lights and materials at `t`; each sample's run is expanded and the
    /// run renders as the average of its samples (`crate::composition::SceneContent::Accumulated`).
    /// Refused: unknown composition or layer (`DanglingInput`), [`COMPOSITION_MOTION_BLUR_PARAMETERS`],
    /// [`COMPOSITION_MOTION_BLUR_LAYER`]; at evaluation, [`COMPOSITION_MOTION_BLUR_BLEND`].
    pub fn with_motion_blur(mut self, settings: &[hsk_studio_folio::StudioCompositionMotionSettings]) -> Result<Self, TemporalError> {
        for s in settings {
            let comp = self.comps.get(&s.composition_id).ok_or_else(|| CompositeError::DanglingInput(s.composition_id.clone()))?;
            let ok = s.shutter_angle.is_finite()
                && s.shutter_phase.is_finite()
                && (0.0..=720.0).contains(&s.shutter_angle)
                && (-360.0..=360.0).contains(&s.shutter_phase)
                && (2..=64).contains(&s.samples_per_frame);
            if !ok {
                return Err(unsupported(&s.composition_id, COMPOSITION_MOTION_BLUR_PARAMETERS));
            }
            for id in &s.motion_blur_layers {
                let l = comp.layers.iter().find(|l| &l.layer_id == id).ok_or_else(|| CompositeError::DanglingInput(id.clone()))?;
                let planar = l.three_d.as_deref().is_some_and(|d| d.light.is_none()) && !matches!(l.content, Content::Precomp { collapse: true, .. });
                if !planar {
                    return Err(unsupported(id, COMPOSITION_MOTION_BLUR_LAYER));
                }
            }
            if s.motion_blur && s.shutter_angle > 0.0 {
                self.blur.insert(
                    s.composition_id.clone(),
                    Blur { shutter_angle: s.shutter_angle, shutter_phase: s.shutter_phase, samples: s.samples_per_frame, layers: s.motion_blur_layers.iter().cloned().collect() },
                );
            } else {
                self.blur.remove(&s.composition_id);
            }
        }
        Ok(self)
    }

    /// The shutter sample ticks of composition `comp` at `tick` (see [`Self::with_motion_blur`]);
    /// `None` without motion blur.
    fn blur_ticks(&self, comp: &Comp, tick: i64) -> Result<Option<(&Blur, Vec<i64>)>, TemporalError> {
        let Some(b) = self.blur.get(&comp.composition_id) else { return Ok(None) };
        #[allow(clippy::cast_precision_loss)]
        let tpf = comp.ticks_per_frame as f64;
        let n = f64::from(b.samples);
        let mut ticks = Vec::with_capacity(usize::try_from(b.samples).map_err(|_| CompositeError::Overflow)?);
        for k in 0..b.samples {
            let off = (tpf * (b.shutter_phase + b.shutter_angle * (f64::from(k) + 0.5) / n) / 360.0).round();
            if !(off.is_finite() && off.abs() < 9.0e18) {
                return Err(CompositeError::Overflow.into());
            }
            #[allow(clippy::cast_possible_truncation)]
            ticks.push(tick.checked_add(off as i64).ok_or(CompositeError::Overflow)?);
        }
        Ok(Some((b, ticks)))
    }

    fn read(
        comp: &StudioComposition,
        input: &CompositionInput<'_>,
        tiles_out: &mut BTreeMap<String, TileRef>,
        cancel: &CancellationToken,
    ) -> Result<Comp, TemporalError> {
        let doc = input.snapshot.document();
        let ticks_per_frame = comp
            .frame_rate
            .ticks_per_frame()
            .ok_or_else(|| TemporalError::Document(format!("InvalidField:{}/frame_rate", comp.composition_id)))?;
        let background = comp
            .background
            .as_ref()
            .map(|c| background(c, &doc.blending_space, input.blend_space, &comp.composition_id))
            .transpose()?;
        let mut layers = Vec::with_capacity(comp.layers.len());
        for l in &comp.layers {
            cancel.check().map_err(|_| TemporalError::Composite(CompositeError::Canceled))?;
            let id = l.layer_id.as_str();
            let dl = doc
                .layers
                .iter()
                .find(|d| d.layer_id == l.layer_id)
                .ok_or_else(|| CompositeError::DanglingInput(l.layer_id.clone()))?;
            // Lane SMB-MOTION-COMMANDS-2: a composition adjustment layer, and an empty raster
            // layer that a motion record may make procedural (a solid carries an effect stack;
            // the stack waits for `with_motion_records`, module `effects`).
            let group_adjustment = l.precomp.is_none() && dl.kind == "adjustment" && matches!(dl.payload, Payload::Group);
            let procedural_host = l.precomp.is_none() && matches!(&dl.payload, Payload::Raster { tiles } if tiles.is_empty());
            let content = match (&l.precomp, &dl.payload) {
                (Some(p), Payload::Group) => {
                    let nested = input
                        .records
                        .composition(&p.composition_id)
                        .ok_or_else(|| CompositeError::DanglingInput(p.composition_id.clone()))?;
                    Content::Precomp {
                        composition_id: p.composition_id.clone(),
                        collapse: p.collapse_transformations,
                        bounds: Rect {
                            x: 0,
                            y: 0,
                            width: nested.width,
                            height: nested.height,
                        },
                    }
                }
                (Some(_), _) => return Err(unsupported(id, COMPOSITION_PRECOMP_PAYLOAD)),
                // The composition adjustment layer (STU-CMP-015): no content of its own; its
                // effect stack, if any, makes it `AdjustmentStack` below.
                (None, Payload::Group) if group_adjustment => Content::None,
                // Masks, raster records (effects, blur, mask parameters, Blend-If), vector and text
                // layers and live boolean groups: the static subtree.
                (None, Payload::Raster { .. } | Payload::Vector { .. } | Payload::Text { .. } | Payload::Group)
                    if needs_static(input, dl) =>
                {
                    let composition = Rect { x: 0, y: 0, width: comp.width, height: comp.height };
                    match static_content(input, id, composition, cancel)? {
                        Some((content, bounds, unlinked)) => Content::Static {
                            content: Box::new(content),
                            bounds,
                            unlinked: unlinked.map(Box::new),
                        },
                        None => Content::None,
                    }
                }
                (None, Payload::PrimitiveReference { .. }) if is_adjustment_layer(dl) => {
                    let records = input
                        .inputs
                        .records
                        .ok_or_else(|| unsupported(id, REFUSE_ADJUSTMENT_RECORD))?;
                    let converted = adjustment_for(records, id, input.blend_space)
                        .map_err(|code| unsupported(id, code))?;
                    Content::Adjustment(converted.op)
                }
                (None, Payload::Group) => Content::None,
                (None, Payload::Raster { tiles }) if tiles.is_empty() => Content::None,
                (None, Payload::Raster { tiles }) => {
                    let rects = tile_rects(tiles)?;
                    let mut scene_tiles = Vec::with_capacity(tiles.len());
                    for (t, rect) in tiles.iter().zip(&rects) {
                        let found = input.info.tile_info(t).ok_or_else(|| {
                            CompositeError::Unavailable(format!("{}/tile/{}:tile_info", t.layer_id, t.object_key))
                        })?;
                        let tile_id = format!("{}/{}", t.layer_id, t.object_key);
                        tiles_out.insert(tile_id.clone(), t.clone());
                        scene_tiles.push(SceneTile {
                            tile_id,
                            placement: *rect,
                            format: found.format,
                            alpha: found.alpha,
                            colour_sha256: found.colour_sha256,
                            alpha_sha256: found.alpha_sha256,
                        });
                    }
                    let bounds = bounds_of(&rects)?.ok_or(CompositeError::Overflow)?;
                    Content::Tiles {
                        tiles: scene_tiles,
                        bounds,
                    }
                }
                _ => return Err(unsupported(id, COMPOSITION_LAYER_CONTENT)),
            };
            let a = dl.effective_appearance();
            // A precomposition layer is a Folio `group`, whose identity appearance is pass-through;
            // its rendered surface composites like any layer, so an UNAUTHORED appearance means
            // normal. An authored pass-through stays refused below.
            let mode = if dl.appearance.is_none() && matches!(content, Content::Precomp { .. }) {
                StudioBlendMode::Normal
            } else {
                StudioBlendMode::try_from(a.blend_mode).map_err(CompositeError::from)?
            };
            if mode == StudioBlendMode::PassThrough && !matches!(content, Content::None) {
                return Err(unsupported(id, COMPOSITION_LAYER_PASS_THROUGH));
            }
            let stream = |p: StudioLayerProperty| -> Result<Option<Property>, TemporalError> {
                l.stream(p).map(|s| property(id, s)).transpose()
            };
            let (source, remap) = Self::read_time(l, &content, input)?;
            let effects = effects::read_effects(id, &l.effects, &content, input, group_adjustment || procedural_host)?;
            if group_adjustment {
                // Only the normal reading of the mix is established (STU-CMP-015 is silent on
                // blend modes); a matte or a 3D switch has no surface of the layer's own to act on.
                if mode != StudioBlendMode::Normal {
                    return Err(unsupported(id, crate::composition::ADJUSTMENT_BLEND));
                }
                if l.track_matte.is_some() {
                    return Err(unsupported(id, crate::composition::ADJUSTMENT_MATTE));
                }
                if l.three_d.is_some() {
                    return Err(unsupported(id, crate::three_d::COMPOSITION_3D_CONTENT));
                }
            }
            let content = if group_adjustment && !effects.is_empty() { Content::AdjustmentStack } else { content };
            layers.push(CompLayer {
                layer_id: l.layer_id.clone(),
                timing: l.timing,
                parent: l.parent.clone(),
                matte: l.track_matte.clone(),
                clipped: a.clipped,
                visible: dl.visible,
                mode,
                opacity: a.opacity_fraction(),
                fill_opacity: a.fill_opacity_fraction(),
                streams: Streams {
                    anchor: stream(StudioLayerProperty::Anchor)?,
                    position: stream(StudioLayerProperty::Position)?,
                    scale: stream(StudioLayerProperty::Scale)?,
                    rotation: stream(StudioLayerProperty::Rotation)?,
                    opacity: stream(StudioLayerProperty::Opacity)?,
                },
                pin: match &l.corner_pin {
                    None => None,
                    Some(p) => {
                        // A pin on content that has no pixels of its own, or on a collapsed
                        // precomposition (whose layers join this composition), is refused typed.
                        if !matches!(content, Content::Tiles { .. } | Content::Static { .. } | Content::Precomp { collapse: false, .. }) {
                            return Err(unsupported(id, crate::track_apply::COMPOSITION_CORNER_PIN_CONTENT));
                        }
                        Some((p.from, pin_property(id, p)?))
                    }
                },
                masks: if l.masks.is_empty() {
                    None
                } else {
                    // A composition adjustment layer's masks scope where its stack applies
                    // (STU-CMP-015), as composition-space coverage.
                    if !group_adjustment && !matches!(content, Content::Tiles { .. } | Content::Static { .. } | Content::Precomp { collapse: false, .. }) {
                        return Err(unsupported(id, crate::mask_paths::COMPOSITION_MASK_PATH_CONTENT));
                    }
                    let shape = |v: &Option<hsk_studio_folio::StudioKeyedValue>| v.as_ref().map(|v| keyed_property(id, v)).transpose();
                    let mut masks = Vec::with_capacity(l.masks.len());
                    for m in &l.masks {
                        masks.push(LayerMask {
                            mask_id: m.mask_id.clone(),
                            mode: m.mode,
                            inverted: m.inverted,
                            closed: m.closed,
                            path: mask_property(id, m)?,
                            feather: shape(&m.feather)?,
                            opacity: shape(&m.opacity)?,
                            expansion: shape(&m.expansion)?,
                        });
                    }
                    Some(LayerMasks { masks, space: input.space, revision: doc.revision })
                },
                three_d: match &l.three_d {
                    None => None,
                    Some(d) => {
                        // Planar-renderer refusals (lane SMB-AE-3D slice 1; masks and track mattes
                        // render since lane SMB-AE-3D-2; corner pins, clipping and collapsed 3D
                        // precompositions since lane SMB-AE-3D-3).
                        let collapsed = matches!(content, Content::Precomp { collapse: true, .. });
                        if matches!(content, Content::Static { unlinked: Some(_), .. }) || (collapsed && a.clipped) {
                            return Err(unsupported(id, crate::three_d::COMPOSITION_3D_LAYER_OPTION));
                        }
                        if matches!(content, Content::Adjustment(_) | Content::AdjustmentStack) {
                            return Err(unsupported(id, crate::three_d::COMPOSITION_3D_CONTENT));
                        }
                        let opt = |v: &Option<hsk_studio_folio::StudioKeyedValue>| v.as_ref().map(|v| keyed_property(id, v)).transpose();
                        Some(Box::new(Layer3d {
                            position_z: opt(&d.position_z)?,
                            anchor_z: opt(&d.anchor_z)?,
                            rotation_x: opt(&d.rotation_x)?,
                            rotation_y: opt(&d.rotation_y)?,
                            orientation: opt(&d.orientation)?,
                            camera: match &l.camera {
                                None => None,
                                Some(c) => Some((keyed_property(id, &c.zoom)?, opt(&c.point_of_interest)?)),
                            },
                            camera_dof: l.camera.as_ref().is_some_and(|c| c.depth_of_field),
                            camera_values: match &l.camera {
                                None => BTreeMap::new(),
                                Some(c) => keyed_map(id, &c.values)?,
                            },
                            light: match &l.light {
                                None => None,
                                Some(li) => Some(Box::new(LightStreams {
                                    kind: li.light_type,
                                    falloff: li.falloff_type,
                                    casts_shadows: li.casts_shadows,
                                    colour: keyed_property(id, &li.colour)?,
                                    intensity: keyed_property(id, &li.intensity)?,
                                    point_of_interest: opt(&li.point_of_interest)?,
                                    values: keyed_map(id, &li.values)?,
                                })),
                            },
                            material: d.material.clone(),
                            material_values: keyed_map(id, &d.material.values)?,
                            space: input.space,
                            revision: doc.revision,
                        }))
                    }
                },
                content,
                blending: l.frame_blending,
                source,
                remap,
                roto: l.roto.clone(),
                effects,
            });
        }
        // Lane SMB-AE-3D-2: 2D and 3D layers parent each other (`crate::three_d` module docs); a
        // camera or light as a parent is refused.
        for l in &layers {
            let camera_or_light = l.parent.as_deref().is_some_and(|p| {
                layers.iter().any(|o| o.layer_id == p && o.three_d.as_deref().is_some_and(|d| d.camera.is_some() || d.light.is_some()))
            });
            if camera_or_light {
                return Err(unsupported(&l.layer_id, crate::three_d::COMPOSITION_3D_PARENT));
            }
        }
        Ok(Comp {
            composition_id: comp.composition_id.clone(),
            width: comp.width,
            height: comp.height,
            ticks_per_frame,
            duration: comp.duration,
            background,
            immersive: comp.immersive.clone(),
            layers,
        })
    }

    /// The nested source timing and the lowered Folio time remap of layer `l` (module docs).
    #[allow(clippy::type_complexity)]
    fn read_time(
        l: &hsk_studio_folio::StudioCompositionLayer,
        content: &Content,
        input: &CompositionInput<'_>,
    ) -> Result<(Option<hsk_studio_motion::SourceTiming>, Option<hsk_studio_motion::TimeRemap>), TemporalError> {
        let id = l.layer_id.as_str();
        let timed = l.time_remap.is_some() || !l.frame_blending.is_off() || l.roto.is_some();
        let Content::Precomp { composition_id, collapse, .. } = content else {
            return if timed { Err(unsupported(id, COMPOSITION_TIME_SOURCE)) } else { Ok((None, None)) };
        };
        if *collapse && (!l.frame_blending.is_off() || l.roto.is_some()) {
            return Err(unsupported(id, COMPOSITION_TIME_SOURCE));
        }
        if l.roto.is_some() && !l.frame_blending.is_off() {
            return Err(unsupported(id, COMPOSITION_ROTO_FRAME_BLENDING));
        }
        let nested = input
            .records
            .composition(composition_id)
            .ok_or_else(|| CompositeError::DanglingInput(composition_id.clone()))?;
        let source_err = |e: MotionError| TemporalError::Source { layer_id: id.to_owned(), code: e.code().to_owned() };
        let tpf = nested
            .frame_rate
            .ticks_per_frame()
            .ok_or_else(|| TemporalError::Document(format!("InvalidField:{}/frame_rate", nested.composition_id)))?;
        let source = hsk_studio_motion::SourceTiming::new(nested.duration, tpf).map_err(source_err)?;
        let remap = match &l.time_remap {
            None => None,
            Some(v) => {
                let p = keyed_property(id, v)?;
                let p = Property::new(hsk_studio_motion::TIME_REMAP_KEY, v.static_value.clone(), p.keyframes().to_vec()).map_err(source_err)?;
                Some(hsk_studio_motion::TimeRemap::from_property(p, source).map_err(source_err)?)
            }
        };
        Ok((Some(source), remap))
    }

    fn root(&self) -> Result<&Comp, TemporalError> {
        self.comps
            .get(&self.root)
            .ok_or_else(|| CompositeError::DanglingInput(self.root.clone()).into())
    }

    /// Lane SMB-MOTION-COMMANDS-2: an effect stack on an empty raster layer waits for the motion
    /// record that makes the layer content (module `effects`); one that no solid record makes
    /// content is refused [`COMPOSITION_EFFECT_CONTENT`] when the records are attached.
    pub(super) fn deferred_stacks_have_content(&self) -> Result<(), TemporalError> {
        for c in self.comps.values() {
            for l in &c.layers {
                let solid = self.motion.as_deref().is_some_and(|m| m.solid_rect(&l.layer_id).is_some());
                if !l.effects.is_empty() && matches!(l.content, Content::None) && !solid {
                    return Err(unsupported(&l.layer_id, COMPOSITION_EFFECT_CONTENT));
                }
            }
        }
        Ok(())
    }

    /// Declare another resampling filter for the composition's transformed layers.
    pub fn with_filter(mut self, filter: ResampleFilter) -> Self {
        self.filter = filter;
        self
    }

    pub fn filter(&self) -> ResampleFilter {
        self.filter
    }

    /// The composition tick of frame `frame` (`frame * ticks_per_frame`, checked).
    pub fn frame_tick(&self, frame: u64) -> Result<i64, TemporalError> {
        frame
            .checked_mul(self.root()?.ticks_per_frame)
            .and_then(|t| i64::try_from(t).ok())
            .ok_or_else(|| CompositeError::Overflow.into())
    }

    /// The layer windows of the composition, for `FrameRequest::timings` (`lower_frame`).
    pub fn timings(&self) -> Vec<LayerTiming> {
        self.comps
            .get(&self.root)
            .map_or(&[][..], |c| &c.layers[..])
            .iter()
            .map(|l| LayerTiming {
                layer_id: l.layer_id.clone(),
                // Folio limits ticks to `0..=i64::MAX`.
                in_tick: i64::try_from(l.timing.in_point).unwrap_or(i64::MAX),
                out_tick: i64::try_from(l.timing.out_point).unwrap_or(i64::MAX),
            })
            .collect()
    }

    /// The authored tile record behind a [`SceneTile::tile_id`] (the caller resolves its pixels).
    pub fn tile_ref(&self, tile_id: &str) -> Option<&TileRef> {
        self.tiles.get(tile_id)
    }

    /// A layer of the root composition.
    fn find(&self, layer_id: &str) -> Option<&CompLayer> {
        self.comps
            .get(&self.root)?
            .layers
            .iter()
            .find(|l| l.layer_id == layer_id)
    }

    /// A root-composition layer for the document-graph path, which cannot render a
    /// precomposition (the graph has no surface for it): refused, never drawn as an empty group.
    fn graph_layer(&self, layer_id: &str) -> Result<Option<&CompLayer>, TemporalError> {
        match self.find(layer_id) {
            Some(l) if matches!(l.content, Content::Precomp { .. }) => {
                Err(unsupported(layer_id, COMPOSITION_PRECOMP_ON_DOCUMENT_GRAPH))
            }
            Some(l) if l.pin.is_some() => {
                Err(unsupported(layer_id, crate::track_apply::COMPOSITION_CORNER_PIN_ON_DOCUMENT_GRAPH))
            }
            Some(l) if l.three_d.is_some() => Err(unsupported(layer_id, crate::three_d::COMPOSITION_3D_ON_DOCUMENT_GRAPH)),
            Some(l) if l.masks.is_some() => {
                Err(unsupported(layer_id, crate::mask_paths::COMPOSITION_MASK_PATH_ON_DOCUMENT_GRAPH))
            }
            // The document graph has no surface for a layer's effect stack (lane SMB-AE-EFFECT-STACK-1).
            Some(l) if !l.effects.is_empty() => Err(unsupported(layer_id, COMPOSITION_EFFECT_CONTENT)),
            Some(l)
                if l.matte.is_some()
                    || self.root().is_ok_and(|c| {
                        c.layers.iter().any(|o| {
                            o.matte
                                .as_ref()
                                .is_some_and(|m| m.source_layer_id == layer_id)
                        })
                    }) =>
            {
                Err(unsupported(layer_id, COMPOSITION_TRACK_MATTE_ON_DOCUMENT_GRAPH))
            }
            other => Ok(other),
        }
    }

    /// Sampled opacity stream as a fraction (absent = 1).
    fn opacity_scale(l: &CompLayer, tick: i64, cancel: &CancellationToken) -> Result<f64, TemporalError> {
        let Some(v) = sample(&l.layer_id, l.streams.opacity.as_ref(), 1, tick, cancel)? else {
            return Ok(1.0);
        };
        let pct = v.first().copied().unwrap_or(f64::NAN);
        if !pct.is_finite() || !(0.0..=100.0).contains(&pct) {
            return Err(TemporalError::InvalidState {
                layer_id: l.layer_id.clone(),
                field: "opacity",
            });
        }
        Ok(pct / 100.0)
    }

    /// Anchor (layer space), position (composition pixels), scale factor and rotation (degrees).
    fn transform_parts(
        l: &CompLayer,
        tick: i64,
        cancel: &CancellationToken,
    ) -> Result<Parts, TemporalError> {
        let origin = l.content.origin();
        let mut anchor = l.content.bounds().map_or([0.0, 0.0], |b| {
            [f64::from(b.width) / 2.0, f64::from(b.height) / 2.0]
        });
        if let Some(v) = sample(&l.layer_id, l.streams.anchor.as_ref(), 2, tick, cancel)? {
            anchor = [v[0], v[1]];
        }
        let position = match sample(&l.layer_id, l.streams.position.as_ref(), 2, tick, cancel)? {
            Some(v) => [v[0], v[1]],
            None => [origin[0] + anchor[0], origin[1] + anchor[1]],
        };
        let scale = match sample(&l.layer_id, l.streams.scale.as_ref(), 2, tick, cancel)? {
            Some(v) => [v[0] / 100.0, v[1] / 100.0],
            None => [1.0, 1.0],
        };
        let rotation = match sample(&l.layer_id, l.streams.rotation.as_ref(), 1, tick, cancel)? {
            Some(v) => v[0],
            None => 0.0,
        };
        Ok(Parts {
            anchor,
            position,
            scale,
            rotation,
        })
    }

    /// Layer space -> the parent's layer space (composition pixels without a parent) at `tick`:
    /// `position + R(rotation) S(scale) (x - anchor)`.
    fn local(l: &CompLayer, tick: i64, cancel: &CancellationToken) -> Result<Affine2, TemporalError> {
        let Parts {
            anchor,
            position,
            scale,
            rotation,
        } = Self::transform_parts(l, tick, cancel)?;
        Ok(Affine2::from_parts(
            anchor[0],
            anchor[1],
            scale[0],
            scale[1],
            rotation,
            position[0] - anchor[0],
            position[1] - anchor[1],
        ))
    }

    /// Content plan coordinates -> composition pixels of one layer at `tick`: the layer's own
    /// transform, then every parent's (STU-MOT-008: the child's transform is evaluated in the
    /// parent's space; parenting affects the transform group only). Parents act at every tick,
    /// inside or outside their own window and whether or not they are visible (After Effects
    /// behaviour, UNVERIFIED). Folio refuses parent loops; the walk is bounded by the layer count
    /// anyway (`Cycle`).
    fn matrix(
        comp: &Comp,
        l: &CompLayer,
        tick: i64,
        cancel: &CancellationToken,
    ) -> Result<Affine2, TemporalError> {
        let origin = l.content.origin();
        let mut m = Affine2::translate(-origin[0], -origin[1]).then(Self::local(l, tick, cancel)?);
        let mut next = l.parent.as_deref();
        let mut steps = 0usize;
        while let Some(pid) = next {
            steps = steps.checked_add(1).ok_or(CompositeError::Overflow)?;
            if steps > comp.layers.len() {
                return Err(CompositeError::Cycle(l.layer_id.clone()).into());
            }
            let parent = comp
                .layers
                .iter()
                .find(|p| p.layer_id == pid)
                .ok_or_else(|| CompositeError::DanglingInput(pid.to_owned()))?;
            m = m.then(Self::local(parent, tick, cancel)?);
            next = parent.parent.as_deref();
        }
        Ok(m)
    }

    /// Source time of layer `layer_id` at composition tick `tick` (STU-MOT-006 `start_time` and
    /// rational `stretch`, negative reverses): `floor((tick - start_time) / stretch)`, the same
    /// rule as Folio's `StudioLayerTiming::source_tick` (floor rounding is a Studio reading, After
    /// Effects UNVERIFIED), extended to negative ticks; a result outside `i64` is `Overflow`. A
    /// precomposition layer samples its nested composition at this tick; a still raster layer's
    /// pixels do not depend on it.
    pub fn source_tick(&self, layer_id: &str, tick: i64) -> Result<i64, TemporalError> {
        let l = self
            .find(layer_id)
            .ok_or_else(|| CompositeError::DanglingInput(layer_id.to_owned()))?;
        self.layer_source(l, tick, &CancellationToken::default())
    }

    /// The sampled anchor (layer space) and position (the parent's space, composition pixels without a parent)
    /// of root-composition layer `layer_id` at `tick`: the transform group every frame of this source draws the
    /// layer with, an absent stream at its implied value (the anchor at the content centre, the position at the
    /// content origin plus the anchor; module docs). Read only, for a host that keys the current evaluated value
    /// (lane SMB-MOTION-IMPLIED-VALUES-1, STU-MOT-038). Not the drawn value of a camera or light layer: the active
    /// camera and the lights take an absent position at the composition centre and read no anchor (`camera_at`,
    /// `lights_at`), so a host must not key this value for one. Unknown layer: `DanglingInput`.
    pub fn layer_anchor_position(&self, layer_id: &str, tick: i64, cancel: &CancellationToken) -> Result<([f64; 2], [f64; 2]), TemporalError> {
        let l = self
            .find(layer_id)
            .ok_or_else(|| CompositeError::DanglingInput(layer_id.to_owned()))?;
        let Parts { anchor, position, .. } = Self::transform_parts(l, tick, cancel)?;
        Ok((anchor, position))
    }

    /// Attaches a time remap to layer `layer_id` of any reached composition (STU-MOT-045: the
    /// `time_remap` property's value at a composition tick is the source time; out-of-range values
    /// clamp to the first or last frame). With a remap the layer's source tick is the remap's
    /// clamped source tick instead of the `start_time` / `stretch` mapping; a precomposition layer
    /// samples its nested composition there. Unknown layer: `DanglingInput`.
    pub fn with_time_remap(mut self, layer_id: &str, remap: hsk_studio_motion::TimeRemap) -> Result<Self, TemporalError> {
        if !self.comps.values().any(|c| c.layers.iter().any(|l| l.layer_id == layer_id)) {
            return Err(CompositeError::DanglingInput(layer_id.to_owned()).into());
        }
        self.remaps.insert(layer_id.to_owned(), remap);
        Ok(self)
    }

    /// Source tick of `l` at `tick`: the remap when one is attached, else `start_time` / `stretch`.
    fn layer_source(&self, l: &CompLayer, tick: i64, cancel: &CancellationToken) -> Result<i64, TemporalError> {
        if let Some(r) = self.remaps.get(&l.layer_id).or(l.remap.as_ref()) {
            let s = r.sample(hsk_studio_motion::EvalTick::new(tick), cancel).map_err(|e| TemporalError::Source {
                layer_id: l.layer_id.clone(),
                code: e.code().to_owned(),
            })?;
            return i64::try_from(s.source_tick).map_err(|_| CompositeError::Overflow.into());
        }
        map_source(&l.timing, tick).ok_or_else(|| CompositeError::Overflow.into())
    }

    /// The frame pair of a frame-sampled precomposition layer at source tick `source` (module
    /// docs): `None` = exact-tick sampling; `Some((sample, Some(method)))` = blend two frames;
    /// `Some((sample, None))` = show `sample.frame_a` (a remapped tick is already clamped to the
    /// source range; the caller shows nothing for a stretch-rule tick outside it).
    #[allow(clippy::type_complexity)]
    fn frame_pick(
        &self,
        l: &CompLayer,
        source: i64,
    ) -> Result<Option<(hsk_studio_motion::FrameSample, Option<crate::composition::FrameBlendMethod>)>, TemporalError> {
        let timed = l.remap.is_some() || self.remaps.contains_key(&l.layer_id);
        if !timed && l.blending.is_off() && l.roto.is_none() {
            return Ok(None);
        }
        let st = l.source.ok_or_else(|| unsupported(&l.layer_id, COMPOSITION_TIME_SOURCE))?;
        let blending = match l.blending {
            hsk_studio_folio::StudioFrameBlending::Off => hsk_studio_motion::FrameBlending::Off,
            hsk_studio_folio::StudioFrameBlending::FrameMix => hsk_studio_motion::FrameBlending::FrameMix,
            hsk_studio_folio::StudioFrameBlending::PixelMotion => hsk_studio_motion::FrameBlending::PixelMotion,
        };
        let fs = hsk_studio_motion::frame_sample(u64::try_from(source).unwrap_or(0), st, blending);
        let method = match blending {
            _ if fs.weight_b == 0.0 => None,
            hsk_studio_motion::FrameBlending::Off => None,
            hsk_studio_motion::FrameBlending::FrameMix => Some(crate::composition::FrameBlendMethod::FrameMix),
            hsk_studio_motion::FrameBlending::PixelMotion => Some(crate::composition::FrameBlendMethod::PixelMotion),
        };
        Ok(Some((fs, method)))
    }

    /// The composition evaluated at composition tick `tick` (module docs).
    pub fn scene_at(&self, tick: i64, cancel: &CancellationToken) -> Result<SceneComposition, TemporalError> {
        self.scene_of(self.root()?, tick, 0, cancel)
    }

    fn scene_of(
        &self,
        comp: &Comp,
        tick: i64,
        depth: usize,
        cancel: &CancellationToken,
    ) -> Result<SceneComposition, TemporalError> {
        // Matte sources do not render on their own (STU-CMP-030 default).
        let matte_sources: std::collections::BTreeSet<&str> = comp
            .layers
            .iter()
            .filter_map(|l| l.matte.as_ref().map(|m| m.source_layer_id.as_str()))
            .collect();
        let mut layers = Vec::new();
        // Contiguous 3D layers form one run (STU-CMP-035a), expanded when a 2D layer breaks it.
        let mut run: Vec<RunPlane> = Vec::new();
        let mut camera: Option<(crate::three_d::Camera, Vec<crate::three_d::Light>)> = None;
        // The clip base so far (lane SMB-AE-3D-3; `crate::three_d` module docs) and whether a 3D
        // plane entered the stack after it (then a later clipped 2D layer cannot use pigment's
        // clip-to-base route, whose base would be the last depth piece).
        let mut base: Option<ClipBase<'_>> = None;
        let mut three_d_since_base = false;
        // Motion blur (lane SMB-AE-3D-3): per blurred plane of the pending run, its index in the run
        // and its plane at every shutter sample (`None` where the layer does not exist).
        let blur = self.blur_ticks(comp, tick)?;
        let mut blurred: Vec<(usize, Vec<Option<crate::three_d::Plane3d>>)> = Vec::new();
        let filter = self.filter;
        for l in comp.layers.iter().rev() {
            cancel.check().map_err(|_| TemporalError::Composite(CompositeError::Canceled))?;
            if !l.visible || matte_sources.contains(l.layer_id.as_str()) {
                continue;
            }
            if let Some(d) = &l.three_d {
                if d.camera.is_some() || d.light.is_some() || matches!(l.content, Content::None) {
                    continue;
                }
                if matches!(l.content, Content::Precomp { collapse: true, .. }) {
                    let before = run.len();
                    self.collapse_3d(comp, l, d, tick, depth, &crate::three_d::Affine3::IDENTITY, 1.0, cancel, &mut run)?;
                    if run.len() != before || u64::try_from(tick).is_ok_and(|t| l.timing.contains(t)) {
                        base = Some(ClipBase::Collapsed);
                        three_d_since_base = true;
                    }
                    continue;
                }
                let Some(mut layer) = self.layer_at(comp, l, tick, depth, 0, cancel)? else {
                    continue;
                };
                if l.clipped {
                    let Some(m) = self.clip_matte(comp, base.as_ref(), l, &layer, tick, cancel)? else { continue };
                    layer.matte = Some(m);
                    layer.clipped = false;
                } else {
                    base = Some(ClipBase::Layer { source: l, layer: Box::new(layer.clone()) });
                }
                three_d_since_base = true;
                if let Some((_, ticks)) = blur.as_ref().filter(|(b, _)| b.layers.contains(&l.layer_id)) {
                    let mut samples = Vec::with_capacity(ticks.len());
                    for t in ticks {
                        samples.push(match self.layer_at(comp, l, *t, depth, 0, cancel)? {
                            None => None,
                            Some(mut sl) => {
                                // A clipped layer keeps the frame's clip matte at every sample.
                                if l.clipped {
                                    sl.matte.clone_from(&layer.matte);
                                    sl.clipped = false;
                                }
                                Some(Self::plane(comp, l, sl, *t, cancel)?)
                            }
                        });
                    }
                    blurred.push((run.len(), samples));
                }
                run.push((Self::plane(comp, l, layer, tick, cancel)?,Self::material_at(l, d, tick, cancel)?, d.space, d.revision));
                continue;
            }
            Self::flush_run(comp, &mut run, &mut camera, tick, cancel, &mut layers, blur.as_ref(), &mut blurred, filter)?;
            let Some(mut layer) = self.layer_at(comp, l, tick, depth, 0, cancel)? else {
                continue;
            };
            if l.clipped {
                // A 2D layer clipped to a 3D base (or to a base below 3D depth pieces): the base's
                // alpha as a screen-space matte; a 2D base with only 2D layers above it keeps
                // pigment's clip-to-base route.
                let three_d_base = matches!(&base, Some(ClipBase::Layer { source, .. }) if source.three_d.is_some()) || matches!(base, Some(ClipBase::Collapsed));
                if three_d_base || (three_d_since_base && base.is_some()) {
                    let Some(m) = self.clip_matte(comp, base.as_ref(), l, &layer, tick, cancel)? else { continue };
                    layer.matte = Some(m);
                    layer.clipped = false;
                }
            } else if !matches!(l.content, Content::None) {
                base = Some(match l.content {
                    Content::Adjustment(_) | Content::AdjustmentStack => ClipBase::Adjustment,
                    _ => ClipBase::Layer { source: l, layer: Box::new(layer.clone()) },
                });
                three_d_since_base = false;
            }
            let collapsed = matches!(l.content, Content::Precomp { collapse: true, .. });
            match (collapsed, layer.content) {
                (true, SceneContent::Precomp(nested)) => {
                    // Collapse transformations: the nested layers render directly in this
                    // composition, each with its own matrix followed by the precomposition
                    // layer's, its opacity times the layer's; no nested surface, no clip to the
                    // nested rect (After Effects behaviour as Studio reads it, UNVERIFIED).
                    if layer.mode != StudioBlendMode::Normal {
                        return Err(unsupported(&layer.layer_id, COMPOSITION_COLLAPSE_BLEND));
                    }
                    if layer.matte.is_some() {
                        return Err(unsupported(&layer.layer_id, COMPOSITION_COLLAPSE_MATTE));
                    }
                    for nl in nested.layers {
                        // An adjustment stack's beneath is its own composition's stack: collapsed
                        // into this one it would adjust layers it does not hold (lane
                        // SMB-MOTION-COMMANDS-2).
                        if matches!(nl.content, SceneContent::AdjustmentEffects(_)) {
                            return Err(unsupported(&nl.layer_id, crate::composition::ADJUSTMENT_COLLAPSED));
                        }
                        layers.push(collapse_into(nl, &layer.matrix, layer.opacity));
                    }
                }
                (_, content) => layers.push(SceneLayer { content, ..layer }),
            }
        }
        Self::flush_run(comp, &mut run, &mut camera, tick, cancel, &mut layers, blur.as_ref(), &mut blurred, filter)?;
        Ok(SceneComposition {
            composition_id: comp.composition_id.clone(),
            width: comp.width,
            height: comp.height,
            background: comp.background,
            filter: self.filter,
            layers,
        })
    }

    /// A layer's own 3D transform at `tick` (anchor, position, scale, rotation): a 3D layer with
    /// its Z members, orientation and X/Y rotations; a 2D layer at Z 0 turned about Z only
    /// (`crate::three_d` module docs).
    fn own_3d(l: &CompLayer, tick: i64, cancel: &CancellationToken) -> Result<Own3d, TemporalError> {
        let Parts { anchor, position, scale, rotation } = Self::transform_parts(l, tick, cancel)?;
        let Some(d) = l.three_d.as_deref() else {
            return Ok(([anchor[0], anchor[1], 0.0], [position[0], position[1], 0.0], scale, crate::three_d::rot_z(rotation)));
        };
        let one = |p: &Option<Property>| -> Result<f64, TemporalError> {
            Ok(sample(&l.layer_id, p.as_ref(), 1, tick, cancel)?.and_then(|v| v.first().copied()).unwrap_or(0.0))
        };
        let orientation = match sample(&l.layer_id, d.orientation.as_ref(), 3, tick, cancel)? {
            Some(v) => [v[0], v[1], v[2]],
            None => [0.0; 3],
        };
        Ok((
            [anchor[0], anchor[1], one(&d.anchor_z)?],
            [position[0], position[1], one(&d.position_z)?],
            scale,
            crate::three_d::layer_rotation(orientation, one(&d.rotation_x)?, one(&d.rotation_y)?, rotation),
        ))
    }

    /// The 3D parent chain of `l` at `tick` (STU-MOT-008; `crate::three_d::Affine3::layer` of every
    /// ancestor, innermost first; identity without a parent). The walk is bounded by the layer
    /// count (`Cycle`), like [`Self::matrix`].
    fn parent_3d(comp: &Comp, l: &CompLayer, tick: i64, cancel: &CancellationToken) -> Result<crate::three_d::Affine3, TemporalError> {
        let mut chain = crate::three_d::Affine3::IDENTITY;
        let mut next = l.parent.as_deref();
        let mut steps = 0usize;
        while let Some(pid) = next {
            steps = steps.checked_add(1).ok_or(CompositeError::Overflow)?;
            if steps > comp.layers.len() {
                return Err(CompositeError::Cycle(l.layer_id.clone()).into());
            }
            let parent = comp.layers.iter().find(|p| p.layer_id == pid).ok_or_else(|| CompositeError::DanglingInput(pid.to_owned()))?;
            let (anchor, position, scale, rotation) = Self::own_3d(parent, tick, cancel)?;
            chain = chain.then(&crate::three_d::Affine3::layer(anchor, position, scale, &rotation));
            next = parent.parent.as_deref();
        }
        if chain != crate::three_d::Affine3::IDENTITY && chain.inverse().is_none() {
            return Err(unsupported(&l.layer_id, crate::three_d::COMPOSITION_3D_PARENT_DEGENERATE));
        }
        Ok(chain)
    }

    /// A 3D layer's plane at `tick` (`crate::three_d` module docs).
    fn plane(
        comp: &Comp,
        l: &CompLayer,
        layer: SceneLayer,
        tick: i64,
        cancel: &CancellationToken,
    ) -> Result<crate::three_d::Plane3d, TemporalError> {
        let (anchor, position, scale, rotation) = Self::own_3d(l, tick, cancel)?;
        let transform = crate::three_d::Transform3d { anchor, position, scale, rotation, parent: Self::parent_3d(comp, l, tick, cancel)? };
        let mut bounds = l.content.bounds().ok_or_else(|| unsupported(&l.layer_id, crate::three_d::COMPOSITION_3D_CONTENT))?;
        // A corner pin (lane SMB-AE-3D-3): the plane's texture is the pinned content over the pinned
        // rectangle (`crate::three_d::pinned_bounds`); a mask path with a corner pin is refused as on
        // a 2D layer.
        let mut layer = layer;
        if let SceneContent::Pinned(p) = &mut layer.content {
            if l.masks.is_some() {
                return Err(unsupported(&l.layer_id, crate::mask_paths::COMPOSITION_MASK_PATH_WITH_CORNER_PIN));
            }
            let (pin, pinned) = crate::three_d::pinned_bounds(&p.pin, bounds).map_err(|code| unsupported(&l.layer_id, code))?;
            p.pin = pin;
            bounds = pinned;
        }
        // Masks in layer space over the content rectangle (lane SMB-AE-3D-2; STU-CMP-010 step 2).
        // With an effect stack the masks are already folded into the content (`effects` module).
        let layer_mask = match &l.masks {
            None => None,
            Some(_) if !l.effects.is_empty() => None,
            Some(lm) => {
                let o = l.content.origin();
                let px = u64::from(bounds.width).checked_mul(u64::from(bounds.height)).ok_or(CompositeError::Overflow)?;
                lm.coverage(&l.layer_id, tick, cancel, &Affine2::translate(o[0], o[1]), bounds, mask_plane_bound(px))?
            }
        };
        let track_matte = layer.matte;
        Ok(crate::three_d::Plane3d {
            layer_id: layer.layer_id,
            content: layer.content,
            bounds,
            origin: l.content.origin(),
            transform,
            mode: layer.mode,
            opacity: layer.opacity,
            fill_opacity: layer.fill_opacity,
            layer_mask,
            track_matte,
        })
    }

    /// The active camera at `tick`: the topmost visible camera layer whose window holds `tick`
    /// (Studio reading of STU-CMP-040, UNVERIFIED), else `crate::three_d::default_camera`. A camera
    /// without a position stream stands at the composition centre; without `position_z` at `-zoom`.
    fn camera_at(comp: &Comp, tick: i64, cancel: &CancellationToken) -> Result<crate::three_d::Camera, TemporalError> {
        for l in &comp.layers {
            let Some(d) = l.three_d.as_deref() else {
                continue;
            };
            let Some((zoom, poi)) = d.camera.as_ref() else {
                continue;
            };
            if !l.visible || !u64::try_from(tick).is_ok_and(|t| l.timing.contains(t)) {
                continue;
            }
            let id = l.layer_id.as_str();
            let one = |p: Option<&Property>| -> Result<Option<f64>, TemporalError> {
                Ok(sample(id, p, 1, tick, cancel)?.and_then(|v| v.first().copied()))
            };
            let zoom = one(Some(zoom))?.unwrap_or(f64::NAN);
            let xy = sample(id, l.streams.position.as_ref(), 2, tick, cancel)?
                .map_or([f64::from(comp.width) / 2.0, f64::from(comp.height) / 2.0], |v| [v[0], v[1]]);
            let position = [xy[0], xy[1], one(d.position_z.as_ref())?.unwrap_or(-zoom)];
            let orientation = match sample(id, d.orientation.as_ref(), 3, tick, cancel)? {
                Some(v) => [v[0], v[1], v[2]],
                None => [0.0; 3],
            };
            let poi = sample(id, poi.as_ref(), 3, tick, cancel)?.map(|v| [v[0], v[1], v[2]]);
            let rx = one(d.rotation_x.as_ref())?.unwrap_or(0.0);
            let ry = one(d.rotation_y.as_ref())?.unwrap_or(0.0);
            let rz = one(l.streams.rotation.as_ref())?.unwrap_or(0.0);
            let parent = Self::parent_3d(comp, l, tick, cancel)?;
            let mut cam = crate::three_d::camera_in(&parent, position, orientation, rx, ry, rz, poi, zoom, comp.width, comp.height)
                .ok_or_else(|| unsupported(id, crate::three_d::COMPOSITION_3D_CAMERA_DEGENERATE))?;
            if d.camera_dof {
                let named = |name: &str| -> Result<f64, TemporalError> {
                    Ok(named_at(id, &d.camera_values, name, tick, cancel)?.first().copied().unwrap_or(0.0))
                };
                cam.dof = Some(crate::three_d::DepthOfField {
                    focus_distance: named("focus_distance")?,
                    aperture: named("aperture")?,
                    blur_level: named("blur_level")? / 100.0,
                });
            }
            return Ok(cam);
        }
        Ok(crate::three_d::default_camera(comp.width, comp.height))
    }

    /// The screen-space clip matte of clipped layer `l` (lane SMB-AE-3D-3; `crate::three_d` module
    /// docs): the base's rendered alpha, the base drawn alone (normal mode, opacity and fill 1; a 3D
    /// base projected through the active camera). `None` = the base is skipped (opacity 0 or an
    /// absent non-inverted matte), so the clipped layer drops with it, as on pigment's
    /// clip-to-base route. Refused as there: a clipped layer that also carries a matte
    /// (`composition_clipped_matte`), no base (`composition_clip_without_base`), an adjustment
    /// base (`composition_clip_base_adjustment`); a collapsed 3D precomposition as the base is
    /// refused `composition_3d_layer_option` (its layers have no single alpha).
    fn clip_matte(
        &self,
        comp: &Comp,
        base: Option<&ClipBase<'_>>,
        l: &CompLayer,
        layer: &SceneLayer,
        tick: i64,
        cancel: &CancellationToken,
    ) -> Result<Option<SceneMatte>, TemporalError> {
        if layer.matte.is_some() {
            return Err(unsupported(&l.layer_id, crate::composition::CLIPPED_MATTE));
        }
        let (source, base_layer) = match base {
            None => return Err(unsupported(&l.layer_id, crate::composition::CLIP_WITHOUT_BASE)),
            Some(ClipBase::Adjustment) => return Err(unsupported(&l.layer_id, crate::composition::CLIP_BASE_ADJUSTMENT)),
            Some(ClipBase::Collapsed) => return Err(unsupported(&l.layer_id, crate::three_d::COMPOSITION_3D_LAYER_OPTION)),
            Some(ClipBase::Layer { source, layer }) => (*source, layer),
        };
        if base_layer.opacity == 0.0 || base_layer.matte.as_ref().is_some_and(|m| m.layer.is_none() && !m.inverted) {
            return Ok(None);
        }
        let alone = SceneLayer { mode: StudioBlendMode::Normal, opacity: 1.0, fill_opacity: 1.0, clipped: false, ..(**base_layer).clone() };
        let drawn = match source.three_d.as_deref() {
            Some(d) => {
                let plane = Self::plane(comp, source, alone, tick, cancel)?;
                let cam = Self::camera_at(comp, tick, cancel)?;
                crate::three_d::expand_run(&[plane], &cam, comp.width, comp.height, d.space, d.revision)?.into_iter().next()
            }
            None => Some(alone),
        };
        Ok(Some(SceneMatte { layer: drawn.map(Box::new), mode: SceneMatteMode::Alpha, inverted: false }))
    }

    /// The planes a collapsed 3D precomposition layer `l` adds to the run at `tick` (lane
    /// SMB-AE-3D-3; `crate::three_d` module docs): every visible content layer of the nested
    /// composition at the layer's source tick, its parent chain followed by `l`'s own 3D transform,
    /// `l`'s parent chain and `outer`, its opacity times `l`'s and `opacity`. Nested collapsed 3D
    /// precompositions recurse (bounded by [`MAX_PRECOMP_DEPTH`]).
    #[allow(clippy::too_many_arguments)]
    fn collapse_3d(
        &self,
        comp: &Comp,
        l: &CompLayer,
        d: &Layer3d,
        tick: i64,
        depth: usize,
        outer: &crate::three_d::Affine3,
        opacity: f64,
        cancel: &CancellationToken,
        out: &mut Vec<RunPlane>,
    ) -> Result<(), TemporalError> {
        if !u64::try_from(tick).is_ok_and(|t| l.timing.contains(t)) {
            return Ok(());
        }
        if l.mode != StudioBlendMode::Normal {
            return Err(unsupported(&l.layer_id, COMPOSITION_COLLAPSE_BLEND));
        }
        if l.matte.is_some() {
            return Err(unsupported(&l.layer_id, COMPOSITION_COLLAPSE_MATTE));
        }
        if depth >= MAX_PRECOMP_DEPTH {
            return Err(CompositeError::BudgetExceeded.into());
        }
        let Content::Precomp { composition_id, .. } = &l.content else {
            return Err(unsupported(&l.layer_id, crate::three_d::COMPOSITION_3D_CONTENT));
        };
        let nested = self.comps.get(composition_id).ok_or_else(|| CompositeError::DanglingInput(composition_id.clone()))?;
        let opacity = opacity * l.opacity * Self::opacity_scale(l, tick, cancel)?;
        let (anchor, position, scale, rotation) = Self::own_3d(l, tick, cancel)?;
        let chain = crate::three_d::Affine3::layer(anchor, position, scale, &rotation).then(&Self::parent_3d(comp, l, tick, cancel)?).then(outer);
        let source = self.layer_source(l, tick, cancel)?;
        if !u64::try_from(source).is_ok_and(|t| t < nested.duration) {
            return Ok(());
        }
        let depth = depth.checked_add(1).ok_or(CompositeError::Overflow)?;
        let sources = Self::matte_sources(nested);
        let refuse = |n: &CompLayer| unsupported(&n.layer_id, crate::three_d::COMPOSITION_3D_COLLAPSE_NESTED);
        for n in nested.layers.iter().rev() {
            cancel.check().map_err(|_| TemporalError::Composite(CompositeError::Canceled))?;
            if !n.visible {
                continue;
            }
            // A light has no content of its own: refused before the content-less skip.
            if n.three_d.as_deref().is_some_and(|nd| nd.light.is_some()) {
                return Err(refuse(n));
            }
            if matches!(n.content, Content::None) {
                continue;
            }
            if sources.contains(n.layer_id.as_str())
                || n.matte.is_some()
                || n.clipped
                || matches!(n.content, Content::Adjustment(_) | Content::AdjustmentStack | Content::Static { unlinked: Some(_), .. })
            {
                return Err(refuse(n));
            }
            let nd = n.three_d.as_deref();
            if nd.is_some_and(|nd| nd.camera.is_some()) {
                continue;
            }
            if let Some(nd) = nd.filter(|_| matches!(n.content, Content::Precomp { collapse: true, .. })) {
                self.collapse_3d(nested, n, nd, source, depth, &chain, opacity, cancel, out)?;
                continue;
            }
            let Some(mut layer) = self.layer_at(nested, n, source, depth, 0, cancel)? else { continue };
            // A 2D nested layer's mask paths become a nested-space matte in `layer_at`; here they
            // are the plane's layer-space mask (`Self::plane`) instead.
            layer.matte = None;
            let mut plane = Self::plane(nested, n, layer, source, cancel)?;
            plane.transform.parent = plane.transform.parent.then(&chain);
            if plane.transform.parent.inverse().is_none() {
                return Err(unsupported(&n.layer_id, crate::three_d::COMPOSITION_3D_PARENT_DEGENERATE));
            }
            plane.opacity *= opacity;
            let material = match nd {
                Some(nd) => Self::material_at(n, nd, source, cancel)?,
                None => crate::three_d::Material::TWO_D,
            };
            out.push((plane, material, d.space, d.revision));
        }
        Ok(())
    }

    /// Expands a pending 3D run into `layers` (`crate::three_d::expand_run`); with motion blur
    /// (lane SMB-AE-3D-3, [`Self::with_motion_blur`]) the run is one layer averaging the run
    /// expanded at every shutter sample.
    #[allow(clippy::too_many_arguments)]
    fn flush_run(
        comp: &Comp,
        run: &mut Vec<RunPlane>,
        camera: &mut Option<(crate::three_d::Camera, Vec<crate::three_d::Light>)>,
        tick: i64,
        cancel: &CancellationToken,
        layers: &mut Vec<SceneLayer>,
        blur: Option<&(&Blur, Vec<i64>)>,
        blurred: &mut Vec<(usize, Vec<Option<crate::three_d::Plane3d>>)>,
        filter: ResampleFilter,
    ) -> Result<(), TemporalError> {
        let Some((space, revision)) = run.first().map(|r| (r.2, r.3)) else {
            return Ok(());
        };
        if camera.is_none() {
            let cam = Self::camera_at(comp, tick, cancel)?;
            let lights = Self::lights_at(comp, tick, cancel)?;
            *camera = Some((cam, lights));
        }
        let Some((cam, lights)) = camera.as_ref() else {
            return Ok(());
        };
        let (planes, materials): (Vec<crate::three_d::Plane3d>, Vec<crate::three_d::Material>) = run.drain(..).map(|r| (r.0, r.1)).unzip();
        let camera_blurred = blur.is_some_and(|(b, _)| comp.layers.iter().any(|l| l.three_d.as_deref().is_some_and(|d| d.camera.is_some()) && b.layers.contains(&l.layer_id)));
        let (Some((_, ticks)), true) = (blur, camera_blurred || !blurred.is_empty()) else {
            blurred.clear();
            layers.extend(crate::three_d::expand_run_lit(&planes, &materials, lights, cam, comp.width, comp.height, space, revision)?);
            return Ok(());
        };
        if let Some(p) = planes.iter().find(|p| p.mode != StudioBlendMode::Normal) {
            return Err(unsupported(&p.layer_id, COMPOSITION_MOTION_BLUR_BLEND));
        }
        let mut samples = Vec::with_capacity(ticks.len());
        for (k, t) in ticks.iter().enumerate() {
            cancel.check().map_err(|_| TemporalError::Composite(CompositeError::Canceled))?;
            let cam_k = if camera_blurred { Self::camera_at(comp, *t, cancel)? } else { *cam };
            let (mut ps, mut ms) = (Vec::with_capacity(planes.len()), Vec::with_capacity(planes.len()));
            for (i, (p, m)) in planes.iter().zip(&materials).enumerate() {
                let sampled = match blurred.iter().find(|(j, _)| *j == i) {
                    Some((_, s)) => s.get(k).cloned().flatten(),
                    None => Some(p.clone()),
                };
                if let Some(sp) = sampled {
                    ps.push(sp);
                    ms.push(*m);
                }
            }
            samples.push(SceneComposition {
                composition_id: format!("{}/motion_blur/{k}", comp.composition_id),
                width: comp.width,
                height: comp.height,
                background: None,
                filter,
                layers: crate::three_d::expand_run_lit(&ps, &ms, lights, &cam_k, comp.width, comp.height, space, revision)?,
            });
        }
        blurred.clear();
        layers.push(SceneLayer {
            layer_id: format!("{}/motion_blur", planes.first().map_or("", |p| p.layer_id.as_str())),
            content: SceneContent::Accumulated(Box::new(crate::composition::AccumulatedContent { samples })),
            mode: StudioBlendMode::Normal,
            opacity: 1.0,
            fill_opacity: 1.0,
            matrix: Affine2::IDENTITY,
            matte: None,
            clipped: false,
        });
        Ok(())
    }

    /// A 3D layer's material at `tick` (STU-MOT-014; members as fractions, shininess in percent).
    fn material_at(l: &CompLayer, d: &Layer3d, tick: i64, cancel: &CancellationToken) -> Result<crate::three_d::Material, TemporalError> {
        let v = |name: &str| -> Result<f64, TemporalError> {
            Ok(named_at(&l.layer_id, &d.material_values, name, tick, cancel)?.first().copied().unwrap_or(0.0))
        };
        Ok(crate::three_d::Material {
            accepts_lights: d.material.accepts_lights,
            accepts_shadows: d.material.accepts_shadows,
            casts_shadows: d.material.casts_shadows,
            ambient: v("ambient")? / 100.0,
            diffuse: v("diffuse")? / 100.0,
            specular_intensity: v("specular_intensity")? / 100.0,
            specular_shininess: v("specular_shininess")?,
            metal: v("metal")? / 100.0,
            light_transmission: v("light_transmission")? / 100.0,
        })
    }

    /// Every visible light layer whose window holds `tick`, topmost first (STU-CMP-045). Position
    /// defaults to the composition centre at the default camera's depth; the light points at its
    /// point of interest, else along its own rotation's +Z (Studio readings, UNVERIFIED).
    fn lights_at(comp: &Comp, tick: i64, cancel: &CancellationToken) -> Result<Vec<crate::three_d::Light>, TemporalError> {
        use hsk_studio_folio::{StudioLightFalloff as F, StudioLightType as T};
        let mut out = Vec::new();
        for l in &comp.layers {
            let Some(d) = l.three_d.as_deref() else { continue };
            let Some(ls) = d.light.as_deref() else { continue };
            if !l.visible || !u64::try_from(tick).is_ok_and(|t| l.timing.contains(t)) {
                continue;
            }
            let id = l.layer_id.as_str();
            let one = |p: Option<&Property>| -> Result<Option<f64>, TemporalError> {
                Ok(sample(id, p, 1, tick, cancel)?.and_then(|v| v.first().copied()))
            };
            let named = |name: &str| -> Result<f64, TemporalError> { Ok(named_at(id, &ls.values, name, tick, cancel)?.first().copied().unwrap_or(0.0)) };
            let default_z = crate::three_d::default_camera(comp.width, comp.height).position[2];
            let xy = sample(id, l.streams.position.as_ref(), 2, tick, cancel)?
                .map_or([f64::from(comp.width) / 2.0, f64::from(comp.height) / 2.0], |v| [v[0], v[1]]);
            let position = [xy[0], xy[1], one(d.position_z.as_ref())?.unwrap_or(default_z)];
            let orientation = match sample(id, d.orientation.as_ref(), 3, tick, cancel)? {
                Some(v) => [v[0], v[1], v[2]],
                None => [0.0; 3],
            };
            let own = crate::three_d::layer_rotation(
                orientation,
                one(d.rotation_x.as_ref())?.unwrap_or(0.0),
                one(d.rotation_y.as_ref())?.unwrap_or(0.0),
                one(l.streams.rotation.as_ref())?.unwrap_or(0.0),
            );
            // Lane SMB-AE-3D-2: a parented light moves with the chain and turns by its rotation
            // part; its point of interest is mapped by the chain (Studio reading, UNVERIFIED).
            let parent = Self::parent_3d(comp, l, tick, cancel)?;
            let identity = parent == crate::three_d::Affine3::IDENTITY;
            let own = if identity {
                own
            } else {
                let turn = crate::three_d::rotation_part(&parent.m).ok_or_else(|| unsupported(id, crate::three_d::COMPOSITION_3D_PARENT_DEGENERATE))?;
                crate::three_d::mat_mul(&turn, &own)
            };
            let position = if identity { position } else { parent.apply(position) };
            let forward = crate::three_d::mat_vec(&own, [0.0, 0.0, 1.0]);
            let poi = sample(id, ls.point_of_interest.as_ref(), 3, tick, cancel)?.map(|t| if identity { t } else { parent.apply([t[0], t[1], t[2]]).to_vec() });
            let direction = match poi {
                Some(t) => {
                    let v = [t[0] - position[0], t[1] - position[1], t[2] - position[2]];
                    let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
                    if n > 1e-12 { [v[0] / n, v[1] / n, v[2] / n] } else { forward }
                }
                None => forward,
            };
            let colour = sample(id, Some(&ls.colour), 3, tick, cancel)?.unwrap_or_else(|| vec![1.0; 3]);
            out.push(crate::three_d::Light {
                layer_id: l.layer_id.clone(),
                kind: match ls.kind {
                    T::Parallel => crate::three_d::LightKind::Parallel,
                    T::Spot => crate::three_d::LightKind::Spot,
                    T::Point => crate::three_d::LightKind::Point,
                    T::Ambient => crate::three_d::LightKind::Ambient,
                },
                colour: [colour[0], colour[1], colour[2]],
                intensity: one(Some(&ls.intensity))?.unwrap_or(100.0) / 100.0,
                position,
                direction,
                cone_angle: named("cone_angle")?,
                cone_feather: named("cone_feather")? / 100.0,
                falloff: match ls.falloff {
                    F::None => crate::three_d::Falloff::None,
                    F::Smooth => crate::three_d::Falloff::Smooth,
                    F::InverseSquareClamped => crate::three_d::Falloff::InverseSquareClamped,
                },
                falloff_start: named("falloff_start")?,
                falloff_distance: named("falloff_distance")?,
                casts_shadows: ls.casts_shadows,
                shadow_darkness: named("shadow_darkness")? / 100.0,
            });
        }
        Ok(out)
    }

    /// The 3D planes of the root composition at `tick` (bottom first: every visible 3D content layer
    /// in its window that is not a matte source), their object ids (the layer's 1-based stack
    /// index, STU-MOT-009: 1 = topmost) and the active camera (lane SMB-AE-3D-2; STU-CMP-050).
    pub fn three_d_planes_at(&self, tick: i64, cancel: &CancellationToken) -> Result<(Vec<crate::three_d::Plane3d>, Vec<u32>, crate::three_d::Camera), TemporalError> {
        let (run, ids, cam) = self.three_d_run_at(tick, cancel)?;
        Ok((run.into_iter().map(|r| r.0).collect(), ids, cam))
    }

    /// [`Self::three_d_planes_at`] with every plane's material, colour tag and revision. The layers
    /// of a collapsed 3D precomposition (lane SMB-AE-3D-3) are planes here too, with the object id
    /// of the precomposition layer; a clipped 3D layer is its own plane (its clip matte, like a
    /// track matte, does not enter the auxiliary channels).
    fn three_d_run_at(&self, tick: i64, cancel: &CancellationToken) -> Result<(Vec<RunPlane>, Vec<u32>, crate::three_d::Camera), TemporalError> {
        let comp = self.root()?;
        let sources = Self::matte_sources(comp);
        let (mut planes, mut ids) = (Vec::new(), Vec::new());
        for (k, l) in comp.layers.iter().enumerate().rev() {
            cancel.check().map_err(|_| TemporalError::Composite(CompositeError::Canceled))?;
            let Some(d) = l.three_d.as_deref() else { continue };
            if !l.visible || sources.contains(l.layer_id.as_str()) || d.camera.is_some() || d.light.is_some() || matches!(l.content, Content::None) {
                continue;
            }
            let id = u32::try_from(k.checked_add(1).ok_or(CompositeError::Overflow)?).map_err(|_| CompositeError::Overflow)?;
            if matches!(l.content, Content::Precomp { collapse: true, .. }) {
                let before = planes.len();
                self.collapse_3d(comp, l, d, tick, 0, &crate::three_d::Affine3::IDENTITY, 1.0, cancel, &mut planes)?;
                ids.resize(ids.len().saturating_add(planes.len().saturating_sub(before)), id);
                continue;
            }
            let Some(mut layer) = self.layer_at(comp, l, tick, 0, 0, cancel)? else { continue };
            layer.clipped = false;
            planes.push((Self::plane(comp, l, layer, tick, cancel)?, Self::material_at(l, d, tick, cancel)?, d.space, d.revision));
            ids.push(id);
        }
        Ok((planes, ids, Self::camera_at(comp, tick, cancel)?))
    }

    /// STU-CMP-050 auxiliary channels of the root composition at `tick` (`crate::three_d`
    /// [`crate::three_d::AuxChannels`]): every 3D plane of [`Self::three_d_planes_at`], across run
    /// breaks (2D layers write no auxiliary values and do not occlude them; Studio reading).
    pub fn three_d_aux_channels(&self, tick: i64, ctx: &SceneContext<'_>, cancel: &CancellationToken) -> Result<crate::three_d::AuxChannels, TemporalError> {
        let comp = self.root()?;
        let (planes, ids, cam) = self.three_d_planes_at(tick, cancel)?;
        crate::composition::three_d_aux_channels(&planes, &ids, &cam, comp.width, comp.height, self.filter, ctx, cancel)
    }

    /// Anti-aliased STU-CMP-050 auxiliary channels of the root composition at `tick` (lane
    /// SMB-AE-3D-3; `crate::three_d::coverage` module docs), `samples x samples` per pixel, over
    /// the planes of [`Self::three_d_planes_at`].
    pub fn three_d_aux_channels_aa(&self, tick: i64, samples: u32, ctx: &SceneContext<'_>, cancel: &CancellationToken) -> Result<crate::three_d::coverage::AuxChannelsAa, TemporalError> {
        let comp = self.root()?;
        let (planes, ids, cam) = self.three_d_planes_at(tick, cancel)?;
        crate::composition::three_d_aux_channels_aa(&planes, &ids, &cam, comp.width, comp.height, samples, self.filter, ctx, cancel)
    }

    /// The Cryptomatte names of the root composition's 3D planes at `tick` (lane SMB-AE-3D-3): the
    /// planes of [`Self::three_d_planes_at`], per plane its object name (the layer id; a layer of a
    /// collapsed 3D precomposition keeps its own id) and its material name
    /// (`crate::three_d::Material::name` of its evaluated material options), and the camera.
    #[allow(clippy::type_complexity)]
    pub fn three_d_cryptomatte_names(&self, tick: i64, cancel: &CancellationToken) -> Result<(Vec<crate::three_d::Plane3d>, Vec<String>, Vec<String>, crate::three_d::Camera), TemporalError> {
        let (run, _, cam) = self.three_d_run_at(tick, cancel)?;
        let objects = run.iter().map(|r| r.0.layer_id.clone()).collect();
        let materials = run.iter().map(|r| r.1.name()).collect();
        Ok((run.into_iter().map(|r| r.0).collect(), objects, materials, cam))
    }

    /// STU-CMP-050 Cryptomatte of the root composition at `tick` (lane SMB-AE-3D-3): the types
    /// `CryptoObject` (layer ids) and `CryptoMaterial` (material names) of
    /// [`Self::three_d_cryptomatte_names`], `samples x samples` per pixel, `levels` ranks
    /// (`crate::three_d::cryptomatte` module docs).
    pub fn three_d_cryptomatte(&self, tick: i64, samples: u32, levels: usize, ctx: &SceneContext<'_>, cancel: &CancellationToken) -> Result<Vec<crate::three_d::cryptomatte::Cryptomatte>, TemporalError> {
        let comp = self.root()?;
        let (planes, objects, materials, cam) = self.three_d_cryptomatte_names(tick, cancel)?;
        let types: [(&str, &[String]); 2] = [("CryptoObject", &objects), ("CryptoMaterial", &materials)];
        crate::composition::three_d_cryptomatte(&planes, &types, &cam, comp.width, comp.height, samples, levels, self.filter, ctx, cancel)
    }

    /// The immersive frame of the root composition at `tick` (lane SMB-AE-3D-2; STU-CMP-055 /
    /// 055a; `crate::three_d::immersive` module docs), rendered by
    /// `crate::composition::render_equirect` at the composition size. Refused typed
    /// (`IMMERSIVE_PARAMETERS`): no immersive settings, a projection other than equirectangular,
    /// stereoscopic output, captured views other than 360 x 180; (`IMMERSIVE_LAYER`): a visible 2D
    /// content layer (it has no place on the sphere), a track matte, a camera with depth of field.
    pub fn immersive_scene_at(&self, tick: i64, cancel: &CancellationToken) -> Result<crate::three_d::immersive::ImmersiveScene, TemporalError> {
        use crate::three_d::immersive::{IMMERSIVE_LAYER, IMMERSIVE_PARAMETERS};
        let comp = self.root()?;
        let settings = comp.immersive.as_ref().ok_or_else(|| unsupported(&comp.composition_id, IMMERSIVE_PARAMETERS))?;
        let full = settings.captured_horizontal_view == 360.0 && settings.captured_vertical_view == 180.0;
        if settings.projection_type != hsk_studio_folio::IMMERSIVE_PROJECTION_EQUIRECTANGULAR
            || settings.stereoscopic_type != hsk_studio_folio::IMMERSIVE_STEREO_MONOSCOPIC
            || !full
        {
            return Err(unsupported(&comp.composition_id, IMMERSIVE_PARAMETERS));
        }
        let sources = Self::matte_sources(comp);
        for l in &comp.layers {
            let exists = u64::try_from(tick).is_ok_and(|t| l.timing.contains(t));
            if !l.visible || !exists || matches!(l.content, Content::None) {
                continue;
            }
            if l.matte.is_some() || (l.three_d.is_none() && !sources.contains(l.layer_id.as_str())) {
                return Err(unsupported(&l.layer_id, IMMERSIVE_LAYER));
            }
        }
        let (run, _, camera) = self.three_d_run_at(tick, cancel)?;
        if camera.dof.is_some() {
            return Err(unsupported("camera", IMMERSIVE_LAYER));
        }
        if comp.layers.iter().any(|l| l.clipped && l.visible && l.three_d.is_some()) {
            // A clip matte is screen-space (no place on the sphere), like a track matte.
            let l = comp.layers.iter().find(|l| l.clipped && l.visible && l.three_d.is_some()).map_or("", |l| l.layer_id.as_str());
            return Err(unsupported(l, IMMERSIVE_LAYER));
        }
        let (planes, materials): (Vec<crate::three_d::Plane3d>, Vec<crate::three_d::Material>) = run.into_iter().map(|r| (r.0, r.1)).unzip();
        Ok(crate::three_d::immersive::ImmersiveScene {
            width: comp.width,
            height: comp.height,
            background: comp.background,
            planes,
            materials,
            lights: Self::lights_at(comp, tick, cancel)?,
            camera,
        })
    }

    /// The layers some layer uses as its track matte (they do not render on their own).
    fn matte_sources(comp: &Comp) -> std::collections::BTreeSet<&str> {
        comp.layers.iter().filter_map(|l| l.matte.as_ref().map(|m| m.source_layer_id.as_str())).collect()
    }

    /// STU-CMP-045a diagnostics of the root composition: every (light, caster, receiver) triple
    /// of 3D planes in one run with some but not all of the three shadow switches on, naming the
    /// switches that are off (`crate::three_d::shadow_switches_off`). At most 65536 triples are
    /// examined (`BudgetExceeded` beyond, checked before any work).
    pub fn three_d_shadow_diagnostics(&self) -> Result<Vec<crate::three_d::ShadowDiagnostic>, TemporalError> {
        let comp = self.root()?;
        let lights: Vec<&CompLayer> = comp.layers.iter().filter(|l| l.three_d.as_deref().is_some_and(|d| d.light.is_some())).collect();
        // Runs, bottom first: consecutive visible 3D planes; a 2D or adjustment layer ends a run.
        let mut runs: Vec<Vec<&CompLayer>> = vec![Vec::new()];
        let sources = Self::matte_sources(comp);
        for l in comp.layers.iter().rev() {
            // A matte source never renders, so it neither breaks a run nor joins one.
            if !l.visible || matches!(l.content, Content::None) || sources.contains(l.layer_id.as_str()) {
                continue;
            }
            match l.three_d.as_deref() {
                Some(d) if d.camera.is_none() && d.light.is_none() => {
                    if let Some(r) = runs.last_mut() {
                        r.push(l);
                    }
                }
                Some(_) => {}
                None => runs.push(Vec::new()),
            }
        }
        let triples = runs.iter().try_fold(0u64, |acc, r| {
            let n = u64::try_from(r.len()).ok()?;
            acc.checked_add(n.checked_mul(n)?.checked_mul(u64::try_from(lights.len()).ok()?)?)
        });
        if triples.is_none_or(|t| t > 65_536) {
            return Err(CompositeError::BudgetExceeded.into());
        }
        let mut out = Vec::new();
        for light in &lights {
            let lc = light.three_d.as_deref().and_then(|d| d.light.as_deref()).is_some_and(|ls| ls.casts_shadows);
            for run in &runs {
                for caster in run {
                    for receiver in run {
                        if caster.layer_id == receiver.layer_id {
                            continue;
                        }
                        let cc = caster.three_d.as_deref().is_some_and(|d| d.material.casts_shadows);
                        let ra = receiver.three_d.as_deref().is_some_and(|d| d.material.accepts_shadows);
                        let off = crate::three_d::shadow_switches_off(lc, cc, ra);
                        if !off.is_empty() && off.len() < 3 {
                            out.push(crate::three_d::ShadowDiagnostic {
                                light: light.layer_id.clone(),
                                caster: caster.layer_id.clone(),
                                receiver: receiver.layer_id.clone(),
                                off,
                            });
                        }
                    }
                }
            }
        }
        Ok(out)
    }

    /// The STU-CMP-035a run breaks of the root composition: every visible 2D or adjustment layer
    /// with 3D plane layers both below and above it, bottom first (Studio surfaces them; layers on
    /// either side cannot intersect).
    pub fn three_d_run_breaks(&self) -> Result<Vec<crate::three_d::RunBreak>, TemporalError> {
        let comp = self.root()?;
        let sources = Self::matte_sources(comp);
        let is_plane = |l: &CompLayer| {
            l.visible && !matches!(l.content, Content::None) && l.three_d.as_deref().is_some_and(|d| d.camera.is_none() && d.light.is_none())
        };
        // A matte source never renders (STU-CMP-030 default), so it does not break a run (lane
        // SMB-AE-3D-2: as `scene_at` composites it).
        let order: Vec<&CompLayer> = comp.layers.iter().rev().filter(|l| !sources.contains(l.layer_id.as_str())).collect();
        let (Some(first), Some(last)) = (order.iter().position(|l| is_plane(l)), order.iter().rposition(|l| is_plane(l))) else {
            return Ok(Vec::new());
        };
        Ok(order
            .iter()
            .enumerate()
            .filter(|(i, l)| *i > first && *i < last && l.visible && l.three_d.is_none() && !matches!(l.content, Content::None))
            .map(|(_, l)| crate::three_d::RunBreak {
                layer_id: l.layer_id.clone(),
                reason: if matches!(l.content, Content::Adjustment(_) | Content::AdjustmentStack) {
                    crate::three_d::RUN_BREAK_ADJUSTMENT
                } else {
                    crate::three_d::RUN_BREAK_2D_LAYER
                },
            })
            .collect())
    }

    /// One layer at `tick` (`None` outside its window), with its precomposition and matte chain.
    fn layer_at(
        &self,
        comp: &Comp,
        l: &CompLayer,
        tick: i64,
        depth: usize,
        matte_depth: usize,
        cancel: &CancellationToken,
    ) -> Result<Option<SceneLayer>, TemporalError> {
        let exists = u64::try_from(tick).is_ok_and(|t| l.timing.contains(t));
        if !exists {
            return Ok(None);
        }
        let opacity_scale = Self::opacity_scale(l, tick, cancel)?;
        let opacity = l.opacity * opacity_scale;
        let content = match &l.content {
            Content::None => SceneContent::None,
            Content::Tiles { tiles, .. } => SceneContent::Tiles(tiles.clone()),
            Content::Static { content, .. } => SceneContent::Static(content.clone()),
            Content::Adjustment(op) => SceneContent::Adjustment(op.clone()),
            Content::AdjustmentStack => SceneContent::None,
            Content::Precomp { composition_id, .. } => {
                let nested = self
                    .comps
                    .get(composition_id)
                    .ok_or_else(|| CompositeError::DanglingInput(composition_id.clone()))?;
                if depth >= MAX_PRECOMP_DEPTH {
                    return Err(CompositeError::BudgetExceeded.into());
                }
                let source = self.layer_source(l, tick, cancel)?;
                let inside = u64::try_from(source).is_ok_and(|t| t < nested.duration);
                let empty = || SceneComposition {
                    composition_id: nested.composition_id.clone(),
                    width: nested.width,
                    height: nested.height,
                    background: None,
                    filter: self.filter,
                    layers: Vec::new(),
                };
                let depth = depth.checked_add(1).ok_or(CompositeError::Overflow)?;
                let remapped = l.remap.is_some() || self.remaps.contains_key(&l.layer_id);
                match self.frame_pick(l, source)? {
                    // Exact-tick sampling (no remap, no blending, no roto): unchanged.
                    None => {
                        let mut scene = if inside { self.scene_of(nested, source, depth, cancel)? } else { empty() };
                        scene.background = None;
                        SceneContent::Precomp(Box::new(scene))
                    }
                    // The stretch rule outside the nested duration shows nothing (as exact-tick
                    // sampling); a remap is clamped instead (STU-MOT-045 contract 5).
                    Some(_) if !inside && !remapped => SceneContent::Precomp(Box::new(empty())),
                    Some((fs, method)) => {
                        let frame_tick = |f: u64| -> Result<i64, TemporalError> {
                            let t = f.checked_mul(nested.ticks_per_frame).ok_or(CompositeError::Overflow)?;
                            i64::try_from(t).map_err(|_| CompositeError::Overflow.into())
                        };
                        let mut a = self.scene_of(nested, frame_tick(fs.frame_a)?, depth, cancel)?;
                        a.background = None;
                        match method {
                            Some(method) => {
                                let mut b = self.scene_of(nested, frame_tick(fs.frame_b)?, depth, cancel)?;
                                b.background = None;
                                SceneContent::FrameBlended(Box::new(crate::composition::FrameBlendedContent {
                                    a,
                                    b,
                                    weight_b: fs.weight_b,
                                    method,
                                    flow: hsk_studio_pigment::frame_blend::FlowParams::DEFAULT,
                                }))
                            }
                            None => self.rotoscope(l, fs.frame_a, SceneContent::Precomp(Box::new(a)))?,
                        }
                    }
                }
            }
        };
        let content = match self.motion.as_deref() {
            Some(m) => m.content(&l.layer_id, tick, cancel)?.unwrap_or(content),
            None => content,
        };
        // Effect stack (lane SMB-AE-EFFECT-STACK-1; STU-CMP-010 steps 2-3): masks then effects in
        // layer space, before the corner pin and the transform. A composition adjustment layer's
        // stack runs over the composite beneath it; its masks fold into its coverage (STU-CMP-015).
        let (content, masks_folded) = if matches!(l.content, Content::AdjustmentStack) {
            (Self::adjustment_effects(comp, l, tick, cancel)?, true)
        } else {
            let solid = self.motion.as_deref().and_then(|m| m.solid_rect(&l.layer_id));
            Self::effected(l, content, tick, cancel, solid)?
        };
        let unlinked = match &l.content {
            Content::Static { unlinked: Some(u), .. } => Some(u),
            _ => None,
        };
        if unlinked.is_some() && l.matte.is_some() {
            return Err(unsupported(&l.layer_id, crate::vector_mask::REFUSE_MASK_UNLINKED_MATTE));
        }
        let matte = match &l.matte {
            None => unlinked.map(|u| (**u).clone()),
            Some(m) => {
                // Folio refuses matte loops; the chain is bounded by the layer count anyway.
                if matte_depth >= comp.layers.len() {
                    return Err(CompositeError::Cycle(l.layer_id.clone()).into());
                }
                let source = comp
                    .layers
                    .iter()
                    .find(|o| o.layer_id == m.source_layer_id)
                    .ok_or_else(|| CompositeError::DanglingInput(m.source_layer_id.clone()))?;
                let next = matte_depth.checked_add(1).ok_or(CompositeError::Overflow)?;
                let layer = self.layer_at(comp, source, tick, depth, next, cancel)?;
                // A 3D matte source is projected through the active camera, unlit and alone (lane
                // SMB-AE-3D-2; `crate::three_d` module docs).
                let layer = match (layer, source.three_d.as_deref()) {
                    (Some(layer), Some(d)) if d.camera.is_none() && d.light.is_none() && !matches!(source.content, Content::None) => {
                        let plane = Self::plane(comp, source, layer, tick, cancel)?;
                        let cam = Self::camera_at(comp, tick, cancel)?;
                        crate::three_d::expand_run(&[plane], &cam, comp.width, comp.height, d.space, d.revision)?.into_iter().next()
                    }
                    (layer, _) => layer,
                }
                .map(Box::new);
                Some(SceneMatte {
                    layer,
                    mode: match m.mode {
                        StudioMatteMode::Alpha => SceneMatteMode::Alpha,
                        StudioMatteMode::Luma => SceneMatteMode::Luma,
                    },
                    inverted: m.inverted,
                })
            }
        };
        // Mask paths (lane SMB-AE-KEY-TRACK-3): sampled at `tick`, mapped from layer space by the
        // layer's matrix (content origin first) and combined into a composition-space alpha matte.
        // A 3D layer's masks are layer-space coverage of its plane (`Self::plane`), never a
        // composition-space matte.
        let matte = match &l.masks {
            Some(_) if l.three_d.is_some() || masks_folded => matte,
            None => matte,
            Some(lm) => {
                if matte.is_some() {
                    return Err(unsupported(&l.layer_id, crate::mask_paths::COMPOSITION_MASK_PATH_WITH_MATTE));
                }
                if l.pin.is_some() {
                    return Err(unsupported(&l.layer_id, crate::mask_paths::COMPOSITION_MASK_PATH_WITH_CORNER_PIN));
                }
                let o = l.content.origin();
                let to_comp = Affine2::translate(o[0], o[1]).then(Self::matrix(comp, l, tick, cancel)?);
                let rect = Rect { x: 0, y: 0, width: comp.width, height: comp.height };
                let px = u64::from(comp.width).checked_mul(u64::from(comp.height)).ok_or(CompositeError::Overflow)?;
                match lm.coverage(&l.layer_id, tick, cancel, &to_comp, rect, mask_plane_bound(px))? {
                    None => None,
                    Some(cov) => Some(crate::mask_paths::coverage_matte(&cov, rect, &l.layer_id, lm.space, lm.revision)?),
                }
            }
        };
        // Corner pin (lane SMB-AE-KEY-TRACK-3): the pinned quad at `tick` (motion samples the
        // stream), as a projective map in content plan coordinates (layer space is the content
        // plan shifted by the content origin).
        let content = match &l.pin {
            None => content,
            Some((from, to)) => {
                let v = sample(&l.layer_id, Some(to), 8, tick, cancel)?.unwrap_or_default();
                let quad: Quad = [[v[0], v[1]], [v[2], v[3]], [v[4], v[5]], [v[6], v[7]]];
                let invalid = || TemporalError::InvalidState { layer_id: l.layer_id.clone(), field: "corner_pin" };
                let pin = hsk_studio_pigment::transform_math::Projective2::from_quads(*from, quad).map_err(|_| invalid())?;
                let o = l.content.origin();
                let to_layer = hsk_studio_pigment::transform_math::Projective2::from_affine(&Affine2::translate(-o[0], -o[1]));
                let to_plan = hsk_studio_pigment::transform_math::Projective2::from_affine(&Affine2::translate(o[0], o[1]));
                SceneContent::Pinned(Box::new(crate::composition::PinnedContent {
                    content,
                    pin: to_layer.then(&pin).then(&to_plan),
                }))
            }
        };
        Ok(Some(SceneLayer {
            layer_id: l.layer_id.clone(),
            content,
            mode: l.mode,
            opacity,
            fill_opacity: l.fill_opacity,
            matrix: Self::matrix(comp, l, tick, cancel)?,
            matte,
            clipped: l.clipped,
        }))
    }
}

impl TemporalSource for CompositionTemporalSource {
    /// The layer's state for `lower_frame` (the document graph supplies the stack): opacity stream
    /// and `translate_px = position - (content origin + anchor)` with [`Self::layer_anchor`] as the
    /// pivot, which is the same matrix as [`CompositionTemporalSource::scene_at`].
    fn layer_state(
        &self,
        layer_id: &str,
        tick: i64,
        cancel: &CancellationToken,
    ) -> Result<Option<LayerFrameState>, TemporalError> {
        let Some(l) = self.graph_layer(layer_id)? else {
            return Ok(None);
        };
        let Parts {
            anchor,
            position,
            scale,
            rotation: rotation_deg,
        } = Self::transform_parts(l, tick, cancel)?;
        let origin = l.content.origin();
        let translate_px = [
            position[0] - (origin[0] + anchor[0]),
            position[1] - (origin[1] + anchor[1]),
        ];
        Ok(Some(LayerFrameState {
            visible: true,
            opacity_scale: Self::opacity_scale(l, tick, cancel)?,
            translate_px,
            scale,
            rotation_deg,
        }))
    }

    fn resample_filter(&self, layer_id: &str) -> Option<ResampleFilter> {
        self.find(layer_id).map(|_| self.filter)
    }

    /// The scene matrix (own transform and parent chain), so `lower_frame` places the layer
    /// exactly as [`CompositionTemporalSource::scene_at`] does.
    fn layer_matrix(
        &self,
        layer_id: &str,
        tick: i64,
        cancel: &CancellationToken,
    ) -> Result<Option<Affine2>, TemporalError> {
        let Some(l) = self.graph_layer(layer_id)? else {
            return Ok(None);
        };
        Self::matrix(self.root()?, l, tick, cancel).map(Some)
    }

    fn layer_anchor(
        &self,
        layer_id: &str,
        tick: i64,
        cancel: &CancellationToken,
    ) -> Result<Option<[f64; 2]>, TemporalError> {
        let Some(l) = self.find(layer_id) else {
            return Ok(None);
        };
        let anchor = Self::transform_parts(l, tick, cancel)?.anchor;
        let origin = l.content.origin();
        Ok(Some([origin[0] + anchor[0], origin[1] + anchor[1]]))
    }
}

// ---- Document-graph path with precompositions and mattes (SMB-COMPOSITE-COMPOSITION-2 slice 4) ----

/// Object key of the synthetic tile that stands for a rendered precomposition in a frame document.
pub const PRECOMP_TILE_KEY: &str = "composite-precomp";
/// Sample-format token of that synthetic tile (resolved only by composite's own wrappers).
pub const PRECOMP_TILE_FORMAT: &str = "composite-surface-rgb_f32le";
/// Refusal key: a collapsed precomposition the document graph cannot splice (lane
/// SMB-COMPOSITE-DOCGRAPH-2 splices the rest): a precomposition inside it, a nested layer the graph
/// already composites or that two collapsed layers share, or a nested non-raster layer without a
/// graph operation.
pub const COMPOSITION_COLLAPSE_ON_DOCUMENT_GRAPH: &str = "composition_collapse_on_document_graph";
pub const COMPOSITION_MATTE_WITH_MASK: &str = "composition_matte_with_mask";
pub const COMPOSITION_MATTE_TARGET: &str = "composition_matte_target_not_found";
pub const COMPOSITION_PRECOMP_GRAPH: &str = "composition_precomp_graph_operation";

/// A document-graph frame with the surfaces and matte planes composite rendered for it.
#[derive(Clone, Debug, PartialEq)]
pub struct DocumentFrame {
    pub frame: FrameLowering,
    /// Plan keys of the synthetic precomposition tiles -> the rendered nested compositions.
    pub surfaces: BTreeMap<SourceKey, Surface>,
    /// Plan keys of the track-matte masks -> their coverage planes.
    pub mattes: BTreeMap<SourceKey, crate::composition::MattePlane>,
    /// Plan keys of the coverage planes composite owns for this frame (vector clips, vector
    /// masks, vector and stroke coverage, text coverage; lane SMB-COMPOSITE-DOCGRAPH-MASKS), at
    /// their plan placement.
    pub owned_masks: BTreeMap<SourceKey, OwnedMask>,
    /// Plan keys of the painted vector row tiles composite owns for this frame.
    pub owned_tiles: BTreeMap<SourceKey, Surface>,
}

impl DocumentFrame {
    /// `PlanSources` serving the owned surfaces, mattes and planes first, then the caller's
    /// sources (raster tiles and raster masks by Folio record, image paint tiles by the source id
    /// in `frame.tables.image_sources`).
    pub fn sources<'a>(&'a self, caller: &'a dyn PlanSources) -> DocumentSources<'a> {
        DocumentSources { frame: self, caller }
    }
}

/// See [`DocumentFrame::sources`].
pub struct DocumentSources<'a> {
    frame: &'a DocumentFrame,
    caller: &'a dyn PlanSources,
}

impl PlanSources for DocumentSources<'_> {
    fn tile(&self, key: SourceKey) -> Option<TilePlanes<'_>> {
        if let Some(s) = self.frame.surfaces.get(&key).or_else(|| self.frame.owned_tiles.get(&key)) {
            return Some(TilePlanes {
                width: s.width,
                height: s.height,
                colour: &s.colour,
                colour_stride_bytes: u64::from(s.width).checked_mul(12)?,
                alpha: &s.alpha,
                alpha_stride_bytes: u64::from(s.width).checked_mul(4)?,
                colour_sha256: s.colour_sha256,
                alpha_sha256: s.alpha_sha256,
                format: SampleFormat::RgbF32Le,
                alpha_convention: AlphaConvention::Straight,
                space: self.frame.frame.lowering.plan.target.space,
            });
        }
        self.caller.tile(key)
    }
    fn mask(&self, key: SourceKey) -> Option<Mask<'_>> {
        if let Some(m) = self.frame.mattes.get(&key) {
            return Some(Mask {
                bounds: Rect { x: 0, y: 0, width: m.width, height: m.height },
                sample_format: "coverage_u16le",
                bytes: &m.bytes,
                stride_bytes: u64::from(m.width).checked_mul(2)?,
                sha256: m.sha256,
            });
        }
        if let Some(m) = self.frame.owned_masks.get(&key) {
            return Some(Mask {
                bounds: m.bounds,
                sample_format: &m.sample_format,
                bytes: &m.bytes,
                stride_bytes: m.stride_bytes,
                sha256: m.sha256,
            });
        }
        self.caller.mask(key)
    }
}

/// Resolver of a frame document: the synthetic precomposition tiles are available.
struct FrameResolver<'a> {
    inner: &'a dyn Resolver,
}
impl Resolver for FrameResolver<'_> {
    fn primitive(&self, schema: &str, id: &str) -> hsk_studio_folio::Resolution {
        self.inner.primitive(schema, id)
    }
    fn profile(&self, id: &str) -> hsk_studio_folio::Resolution {
        self.inner.profile(id)
    }
    fn tile(&self, t: &TileRef) -> hsk_studio_folio::Resolution {
        if t.object_key == PRECOMP_TILE_KEY && t.format == PRECOMP_TILE_FORMAT {
            return hsk_studio_folio::Resolution::Available;
        }
        self.inner.tile(t)
    }
    fn format_supported(&self, format: &str) -> bool {
        format == PRECOMP_TILE_FORMAT || self.inner.format_supported(format)
    }
    fn primitive_layer_binding(&self, kind: &str, schema: &str) -> bool {
        self.inner.primitive_layer_binding(kind, schema)
    }
}

/// Tile info of a frame document: the rendered surfaces for the synthetic tiles.
struct FrameInfo<'a> {
    inner: &'a dyn TileInfoSource,
    surfaces: &'a BTreeMap<String, Surface>,
}
impl TileInfoSource for FrameInfo<'_> {
    fn tile_info(&self, t: &TileRef) -> Option<crate::TileInfo> {
        if t.object_key == PRECOMP_TILE_KEY && t.format == PRECOMP_TILE_FORMAT {
            let s = self.surfaces.get(&t.layer_id)?;
            return Some(crate::TileInfo {
                format: SampleFormat::RgbF32Le,
                alpha: AlphaConvention::Straight,
                colour_sha256: s.colour_sha256,
                alpha_sha256: s.alpha_sha256,
            });
        }
        self.inner.tile_info(t)
    }
    fn mask_sha256(&self, tiles: &[TileRef]) -> Option<[u8; 32]> {
        self.inner.mask_sha256(tiles)
    }
}

/// The temporal source of the document-graph path with precompositions and mattes rendered by
/// composite: precomposition and matted layers are allowed, matte sources never render.
struct DocumentGraphSource<'a> {
    inner: &'a CompositionTemporalSource,
    /// Collapsed precompositions (lane SMB-COMPOSITE-DOCGRAPH-2): nested layer and precomposition
    /// layer ids -> (precomposition layer id, nested composition id).
    collapsed: &'a BTreeMap<String, (String, String)>,
}
impl DocumentGraphSource<'_> {
    /// `(precomposition layer, nested composition, nested layer, source tick)` of a nested layer of
    /// a collapsed precomposition; `None` for any other layer (the precomposition layer included).
    #[allow(clippy::type_complexity)]
    fn nested(
        &self,
        layer_id: &str,
        tick: i64,
    ) -> Result<Option<(&CompLayer, &Comp, &CompLayer, i64)>, TemporalError> {
        let Some((p_id, comp_id)) = self.collapsed.get(layer_id) else {
            return Ok(None);
        };
        if p_id == layer_id {
            return Ok(None);
        }
        let dangling = |id: &str| TemporalError::from(CompositeError::DanglingInput(id.to_owned()));
        let p = self.inner.find(p_id).ok_or_else(|| dangling(p_id))?;
        let nested = self.inner.comps.get(comp_id).ok_or_else(|| dangling(comp_id))?;
        let n = nested
            .layers
            .iter()
            .find(|l| l.layer_id == layer_id)
            .ok_or_else(|| dangling(layer_id))?;
        let source = map_source(&p.timing, tick).ok_or(CompositeError::Overflow)?;
        Ok(Some((p, nested, n, source)))
    }
    /// The state of a layer of a collapsed precomposition (`None` for any other layer): the
    /// precomposition layer is hidden (its nested layers stand in for it); a nested layer shows in
    /// both windows when neither is a matte source, with its opacity stream at the source tick
    /// times the precomposition layer's opacity, as `scene_of` collapses it.
    fn collapsed_state(
        &self,
        layer_id: &str,
        tick: i64,
        cancel: &CancellationToken,
    ) -> Result<Option<LayerFrameState>, TemporalError> {
        let hidden = LayerFrameState {
            visible: false,
            ..LayerFrameState::IDENTITY
        };
        if self.collapsed.get(layer_id).is_some_and(|(p, _)| p == layer_id) {
            return Ok(Some(hidden));
        }
        let Some((p, nested, n, source)) = self.nested(layer_id, tick)? else {
            return Ok(None);
        };
        let matte_source = |c: &Comp, id: &str| {
            c.layers
                .iter()
                .any(|o| o.matte.as_ref().is_some_and(|m| m.source_layer_id == id))
        };
        let p_shown = p.visible
            && u64::try_from(tick).is_ok_and(|t| p.timing.contains(t))
            && !matte_source(self.inner.root()?, &p.layer_id);
        let n_shown = n.visible
            && u64::try_from(source).is_ok_and(|t| t < nested.duration && n.timing.contains(t))
            && !matte_source(nested, layer_id);
        if !(p_shown && n_shown) {
            return Ok(Some(hidden));
        }
        let outer = p.opacity * CompositionTemporalSource::opacity_scale(p, tick, cancel)?;
        Ok(Some(LayerFrameState {
            visible: true,
            opacity_scale: CompositionTemporalSource::opacity_scale(n, source, cancel)? * outer,
            ..LayerFrameState::IDENTITY
        }))
    }
    /// The matrix of a nested layer of a collapsed precomposition: its nested matrix at the source
    /// tick followed by the precomposition layer's (`collapse_into`).
    fn collapsed_matrix(
        &self,
        layer_id: &str,
        tick: i64,
        cancel: &CancellationToken,
    ) -> Result<Option<Affine2>, TemporalError> {
        let Some((p, nested, n, source)) = self.nested(layer_id, tick)? else {
            return Ok(None);
        };
        let inner = CompositionTemporalSource::matrix(nested, n, source, cancel)?;
        let outer = CompositionTemporalSource::matrix(self.inner.root()?, p, tick, cancel)?;
        Ok(Some(inner.then(outer)))
    }
}

/// Splices collapsed precomposition layer `p` (nested composition `nested`) into the frame
/// document's graph (`lower_document_frame`): the edge that reads `p` is replaced by one edge per
/// nested layer, bottom first, at its ordinal (the later ordinals of the same target shift); a
/// raster nested layer without a graph operation gets a source operation with port `out`.
/// [`COMPOSITION_COLLAPSE_ON_DOCUMENT_GRAPH`]: a nested precomposition, a nested layer some edge
/// already reads, a nested non-raster layer without an operation; [`COMPOSITION_PRECOMP_GRAPH`]:
/// no edge reads `p`.
fn splice_collapsed(
    doc: &mut hsk_studio_folio::StudioDocument,
    p: &CompLayer,
    nested: &Comp,
) -> Result<(), TemporalError> {
    use hsk_studio_folio::{Cardinality, Edge, Operation, OperationKind, Port, PortAddress, Semantic, ValueType};
    let mut sources: Vec<PortAddress> = Vec::new();
    for n in nested.layers.iter().rev() {
        let refuse = || unsupported(&n.layer_id, COMPOSITION_COLLAPSE_ON_DOCUMENT_GRAPH);
        if matches!(n.content, Content::Precomp { .. })
            || doc.graph.edges.iter().any(|e| e.source.layer_id == n.layer_id)
        {
            return Err(refuse());
        }
        let address = match doc.graph.operations.iter().find(|o| o.layer_id == n.layer_id) {
            Some(op) => PortAddress {
                layer_id: n.layer_id.clone(),
                operation_key: op.operation_key.clone(),
                port_key: op.outputs.first().ok_or_else(refuse)?.port_key.clone(),
            },
            None => {
                let raster = doc
                    .layers
                    .iter()
                    .any(|d| d.layer_id == n.layer_id && matches!(d.payload, Payload::Raster { .. }));
                if !raster {
                    return Err(refuse());
                }
                doc.graph.operations.push(Operation {
                    layer_id: n.layer_id.clone(),
                    operation_key: "source".to_owned(),
                    operation_kind: OperationKind::Source,
                    inputs: Vec::new(),
                    outputs: vec![Port {
                        port_key: "out".to_owned(),
                        value_type: ValueType::Image,
                        cardinality: Cardinality::One,
                        semantic: Semantic::Source,
                    }],
                });
                PortAddress {
                    layer_id: n.layer_id.clone(),
                    operation_key: "source".to_owned(),
                    port_key: "out".to_owned(),
                }
            }
        };
        sources.push(address);
    }
    let at = doc
        .graph
        .edges
        .iter()
        .position(|e| e.source.layer_id == p.layer_id)
        .ok_or_else(|| unsupported(&p.layer_id, COMPOSITION_PRECOMP_GRAPH))?;
    let edge = doc.graph.edges.remove(at);
    if doc.graph.edges.iter().any(|e| e.source.layer_id == p.layer_id) {
        return Err(unsupported(&p.layer_id, COMPOSITION_PRECOMP_GRAPH));
    }
    let count = u64::try_from(sources.len()).map_err(|_| CompositeError::Overflow)?;
    for e in &mut doc.graph.edges {
        if e.target == edge.target && e.input_ordinal > edge.input_ordinal {
            e.input_ordinal = e
                .input_ordinal
                .checked_add(count)
                .and_then(|o| o.checked_sub(1))
                .ok_or(CompositeError::Overflow)?;
        }
    }
    for (i, source) in sources.into_iter().enumerate() {
        let offset = u64::try_from(i).map_err(|_| CompositeError::Overflow)?;
        doc.graph.edges.push(Edge {
            source,
            target: edge.target.clone(),
            dependency_kind: edge.dependency_kind,
            input_ordinal: edge.input_ordinal.checked_add(offset).ok_or(CompositeError::Overflow)?,
        });
    }
    Ok(())
}
impl TemporalSource for DocumentGraphSource<'_> {
    fn layer_state(
        &self,
        layer_id: &str,
        tick: i64,
        cancel: &CancellationToken,
    ) -> Result<Option<LayerFrameState>, TemporalError> {
        if let Some(state) = self.collapsed_state(layer_id, tick, cancel)? {
            return Ok(Some(state));
        }
        let Some(l) = self.inner.find(layer_id) else {
            return Ok(None);
        };
        let matte_source = self.inner.root()?.layers.iter().any(|o| {
            o.matte
                .as_ref()
                .is_some_and(|m| m.source_layer_id == layer_id)
        });
        Ok(Some(LayerFrameState {
            visible: !matte_source,
            opacity_scale: CompositionTemporalSource::opacity_scale(l, tick, cancel)?,
            ..LayerFrameState::IDENTITY
        }))
    }
    fn resample_filter(&self, layer_id: &str) -> Option<ResampleFilter> {
        (self.inner.find(layer_id).is_some() || self.collapsed.contains_key(layer_id))
            .then_some(self.inner.filter)
    }
    fn layer_matrix(
        &self,
        layer_id: &str,
        tick: i64,
        cancel: &CancellationToken,
    ) -> Result<Option<Affine2>, TemporalError> {
        if let Some(m) = self.collapsed_matrix(layer_id, tick, cancel)? {
            return Ok(Some(m));
        }
        let Some(l) = self.inner.find(layer_id) else {
            return Ok(None);
        };
        if l.pin.is_some() {
            return Err(unsupported(layer_id, crate::track_apply::COMPOSITION_CORNER_PIN_ON_DOCUMENT_GRAPH));
        }
        if l.masks.is_some() {
            return Err(unsupported(layer_id, crate::mask_paths::COMPOSITION_MASK_PATH_ON_DOCUMENT_GRAPH));
        }
        CompositionTemporalSource::matrix(self.inner.root()?, l, tick, cancel).map(Some)
    }
}

impl CompositionTemporalSource {
    /// Frame `tick` over the DOCUMENT graph (`lower_frame`) with this composition's
    /// precompositions and track mattes, which the graph alone cannot express:
    ///
    /// - A precomposition layer (a content-less Folio `group` layer whose graph operation is a
    ///   composite with no inputs, or a source) is rendered by `ctx` from its nested composition at
    ///   its source tick ([`CompositionTemporalSource::scene_at`]) into a surface; the frame document
    ///   gives the layer one synthetic raster tile ([`PRECOMP_TILE_KEY`], format
    ///   [`PRECOMP_TILE_FORMAT`], the nested size at `(0, 0)`) and a source operation with the same
    ///   output port, so the static path places it with the layer's matrix, opacity and appearance.
    /// - A collapsed precomposition (STU-MOT-006 collapse transformations; lane
    ///   SMB-COMPOSITE-DOCGRAPH-2) is spliced into the frame graph as the scene path expands it: its
    ///   edge into the parent composite is replaced by edges from the nested layers (bottom first,
    ///   the later ordinals shifted), a raster nested layer without an operation gets a source
    ///   operation, the precomposition layer is hidden, and each nested layer is placed by its
    ///   nested matrix at the source tick followed by the precomposition layer's matrix, shown in
    ///   both windows, with its opacity times the layer's ([`splice_collapsed`],
    ///   `DocumentGraphSource`). No nested surface and no clip to the nested rect, as on the scene
    ///   path; the scene path's refusals (a blend mode other than normal, a matte on the layer)
    ///   apply to both. [`COMPOSITION_COLLAPSE_ON_DOCUMENT_GRAPH`] names what cannot be spliced.
    /// - A track matte: the matte layer is rendered alone by `ctx` (as the scene path does) into a
    ///   `coverage_u16le` plane over the composition rect, set as the mask of the plan layer that
    ///   carries the matted layer's tiles (plan space; [`COMPOSITION_MATTE_WITH_MASK`] when that
    ///   layer already has a mask, [`COMPOSITION_MATTE_TARGET`] when it lowers to no tile entry).
    ///   Matte sources never render on their own.
    ///
    /// - Vector clips, vector masks, clipped layers, vector and text layers (lane
    ///   SMB-COMPOSITE-DOCGRAPH-MASKS): the frame is lowered with `inputs`
    ///   (`super::lower_frame_with_inputs`), the same static machinery the scene path's static
    ///   subtrees use, so a clip or linked mask moves with its layer and an unlinked mask stays in
    ///   composition (plan) space; the planes are owned by the [`DocumentFrame`].
    ///
    /// The plan is validated again by pigment; execute it with `execute_extended`, the frame's
    /// envelope and [`DocumentFrame::sources`] over the caller's sources. `req.snapshot` and
    /// `inputs` must be the snapshot and inputs the source was read with
    /// ([`CompositionInput::inputs`]).
    pub fn lower_document_frame(
        &self,
        req: &FrameRequest<'_>,
        inputs: &RenderInputs<'_>,
        tick: i64,
        ctx: &SceneContext<'_>,
        cancel: &CancellationToken,
    ) -> Result<DocumentFrame, TemporalError> {
        let root = self.root()?;
        let scene = self.scene_at(tick, cancel)?;
        let doc = req.snapshot.document();
        let mut frame_doc = doc.clone();
        let mut surfaces: BTreeMap<String, Surface> = BTreeMap::new();
        let mut changed = false;
        // Collapsed precompositions: nested layer (and precomposition layer) id ->
        // (precomposition layer id, nested composition id).
        let mut collapsed: BTreeMap<String, (String, String)> = BTreeMap::new();
        for l in &root.layers {
            let Content::Precomp { collapse, bounds, composition_id } = &l.content else {
                continue;
            };
            if *collapse {
                let nested = self
                    .comps
                    .get(composition_id)
                    .ok_or_else(|| CompositeError::DanglingInput(composition_id.clone()))?;
                splice_collapsed(&mut frame_doc, l, nested)?;
                let owner = (l.layer_id.clone(), composition_id.clone());
                for id in std::iter::once(&l.layer_id).chain(nested.layers.iter().map(|n| &n.layer_id)) {
                    if collapsed.insert(id.clone(), owner.clone()).is_some() {
                        return Err(unsupported(id, COMPOSITION_COLLAPSE_ON_DOCUMENT_GRAPH));
                    }
                }
                changed = true;
                continue;
            }
            if let Some(SceneContent::Precomp(nested)) = scene
                .layers
                .iter()
                .find(|s| s.layer_id == l.layer_id)
                .map(|s| &s.content)
            {
                let r = render_scene(nested, ctx, cancel)?;
                surfaces.insert(
                    l.layer_id.clone(),
                    Surface {
                        colour_sha256: hsk_studio_prism::profile_hash(&r.colour),
                        alpha_sha256: hsk_studio_prism::profile_hash(&r.alpha),
                        width: r.width,
                        height: r.height,
                        colour: r.colour,
                        alpha: r.alpha,
                    },
                );
            }
            let profile = match &doc.blending_space {
                ProfileBinding::Assigned(p) => p.clone(),
                ProfileBinding::Unassigned(()) => {
                    return Err(unsupported(&l.layer_id, COMPOSITION_PRECOMP_GRAPH));
                }
            };
            let layer = frame_doc
                .layers
                .iter_mut()
                .find(|d| d.layer_id == l.layer_id)
                .ok_or_else(|| CompositeError::DanglingInput(l.layer_id.clone()))?;
            let digest = surfaces
                .get(&l.layer_id)
                .map_or_else(|| "0".repeat(64), |s| hsk_studio_prism::hash_hex(&s.colour_sha256));
            layer.kind = "raster".to_owned();
            layer.payload = Payload::Raster {
                tiles: vec![TileRef {
                    object_key: PRECOMP_TILE_KEY.to_owned(),
                    layer_id: l.layer_id.clone(),
                    column: 0,
                    row: 0,
                    width: hsk_studio_folio::Length {
                        value: f64::from(bounds.width),
                        unit: hsk_studio_folio::GeometryUnit::Px,
                    },
                    height: hsk_studio_folio::Length {
                        value: f64::from(bounds.height),
                        unit: hsk_studio_folio::GeometryUnit::Px,
                    },
                    format: PRECOMP_TILE_FORMAT.to_owned(),
                    colour_profile_id: profile,
                    schema_id: hsk_studio_folio::TileSchema::V1,
                    content_digest: hsk_studio_folio::ContentDigest {
                        algorithm: "sha256".to_owned(),
                        digest,
                    },
                    artifact_manifest_id: "composite.precomp".to_owned(),
                }],
            };
            let op = frame_doc
                .graph
                .operations
                .iter_mut()
                .find(|o| o.layer_id == l.layer_id)
                .ok_or_else(|| unsupported(&l.layer_id, COMPOSITION_PRECOMP_GRAPH))?;
            let has_inputs = frame_doc
                .graph
                .edges
                .iter()
                .any(|e| e.target.layer_id == l.layer_id);
            if has_inputs || !matches!(op.outputs.as_slice(), [p] if p.port_key == "out") {
                return Err(unsupported(&l.layer_id, COMPOSITION_PRECOMP_GRAPH));
            }
            // The one source port Folio admits for a raster layer (same `out` key, so the edges
            // that read it stay valid).
            op.operation_kind = hsk_studio_folio::OperationKind::Source;
            op.inputs = Vec::new();
            op.outputs = vec![hsk_studio_folio::Port {
                port_key: "out".to_owned(),
                value_type: hsk_studio_folio::ValueType::Image,
                cardinality: hsk_studio_folio::Cardinality::One,
                semantic: hsk_studio_folio::Semantic::Source,
            }];
            changed = true;
        }
        let resolver = FrameResolver {
            inner: req.resolver,
        };
        let owned;
        let snapshot = if changed {
            owned = validate_document(frame_doc, req.budget, cancel, &resolver)
                .map_err(|e| TemporalError::Document(format!("{:?}:{}", e.code, e.target)))?;
            &owned
        } else {
            req.snapshot
        };
        let info = FrameInfo {
            inner: req.info,
            surfaces: &surfaces,
        };
        let frame_req = FrameRequest {
            snapshot,
            resolver: &resolver,
            info: &info,
            ..*req
        };
        let mut frame = lower_frame_with_inputs(
            &frame_req,
            inputs,
            &DocumentGraphSource {
                inner: self,
                collapsed: &collapsed,
            },
            tick,
            cancel,
        )?;
        let (owned_masks, owned_tiles) = own_planes(&frame, inputs)?;
        let mut out_surfaces = BTreeMap::new();
        for (key, t) in &frame.lowering.sources {
            if t.object_key == PRECOMP_TILE_KEY
                && t.format == PRECOMP_TILE_FORMAT
                && let Some(s) = surfaces.get(&t.layer_id)
            {
                out_surfaces.insert(*key, s.clone());
            }
        }
        // Track mattes.
        let mut mattes = BTreeMap::new();
        let mut next_key = super::next_key(&frame.lowering.plan, &frame.tables)?.0;
        for s in &scene.layers {
            let Some(matte) = &s.matte else { continue };
            // A scene matte without a track-matte record is an unlinked vector mask, which this
            // path lowered in place (plan space) with the inputs.
            let record = root.layers.iter().chain(
                collapsed
                    .values()
                    .filter_map(|(_, c)| self.comps.get(c))
                    .flat_map(|c| c.layers.iter()),
            );
            if record
                .filter(|c| c.layer_id == s.layer_id)
                .any(|c| c.matte.is_none())
            {
                continue;
            }
            let plane = crate::composition::matte_coverage(&scene, &s.layer_id, matte, ctx, cancel)?;
            let owner: BTreeSet<SourceKey> = frame
                .lowering
                .sources
                .iter()
                .filter(|(_, t)| t.layer_id == s.layer_id)
                .map(|(k, _)| *k)
                .collect();
            let entry = matte_entry(&frame.lowering.plan, &owner)
                .ok_or_else(|| unsupported(&s.layer_id, COMPOSITION_MATTE_TARGET))?;
            let key = SourceKey(next_key);
            next_key = next_key.checked_add(1).ok_or(CompositeError::Overflow)?;
            let (mut g, li) = entry;
            let existing = match frame.lowering.plan.nodes.get(g) {
                Some(PlanNode::Group(group)) => group.layers.get(li).and_then(|l| l.mask),
                _ => return Err(CompositeError::Overflow.into()),
            };
            if let Some(mask) = existing {
                // The layer's own coverage mask (a vector clip or mask, a raster mask) moves into
                // an isolated wrapper so the matte can take the slot (lane
                // SMB-COMPOSITE-DOCGRAPH-MASKS), as the scene path cuts the static subtree before
                // the matte. A clip-to-base route or an envelope entry beyond the mask feather
                // (a transform, effects) stays refused.
                g = wrap_masked_entry(&mut frame, g, li, mask)
                    .ok_or_else(|| unsupported(&s.layer_id, COMPOSITION_MATTE_WITH_MASK))?;
            }
            let Some(PlanNode::Group(group)) = frame.lowering.plan.nodes.get_mut(g) else {
                return Err(CompositeError::Overflow.into());
            };
            let Some(layer) = group.layers.get_mut(li) else {
                return Err(CompositeError::Overflow.into());
            };
            layer.mask = Some(MaskInput {
                key,
                placement: Rect { x: 0, y: 0, width: plane.width, height: plane.height },
                format: MaskFormat::CoverageU16Le,
                sha256: plane.sha256,
                inverted: matte.inverted,
                density: 1.0,
            });
            frame
                .lowering
                .exactness
                .record(crate::composition::TRACK_MATTE_KEY, hsk_studio_pigment::blend_math::Exactness::Approximate);
            mattes.insert(key, plane);
        }
        if !mattes.is_empty() {
            let ops = frame
                .lowering
                .plan
                .validate(&PlanLimits::default())
                .map_err(CompositeError::Plan)?;
            for op in ops {
                frame.lowering.exactness.record(op.key(), op.intrinsic());
            }
            if !frame.extensions.is_empty() {
                frame
                    .extensions
                    .validate(&frame.lowering.plan)
                    .map_err(CompositeError::Plan)?;
            }
        }
        Ok(DocumentFrame {
            frame,
            surfaces: out_surfaces,
            mattes,
            owned_masks,
            owned_tiles,
        })
    }
}

/// Owned coverage planes and painted tiles of one document frame (see [`own_planes`]).
type OwnedPlanes = (BTreeMap<SourceKey, OwnedMask>, BTreeMap<SourceKey, Surface>);

/// The coverage planes and painted tiles a frame lowered with `inputs` reads, owned (as the scene
/// path's `static_content` owns them): vector, stroke, clip and vector-mask planes at their plan
/// placement, text coverage by layer.
fn own_planes(
    frame: &FrameLowering,
    inputs: &RenderInputs<'_>,
) -> Result<OwnedPlanes, TemporalError> {
    let own = |m: Mask<'_>| OwnedMask {
        bounds: m.bounds,
        sample_format: m.sample_format.to_owned(),
        bytes: m.bytes.to_vec(),
        stride_bytes: m.stride_bytes,
        sha256: m.sha256,
    };
    let mut masks = BTreeMap::new();
    let mut tiles = BTreeMap::new();
    let t = &frame.tables;
    for (key, layer) in &t.text_masks {
        let m = inputs
            .text
            .and_then(|p| p.plane(layer))
            .and_then(|p| p.mask())
            .ok_or_else(|| CompositeError::Unavailable(format!("{layer}:text_layer_not_prepared")))?;
        masks.insert(*key, own(m));
    }
    if let Some(vectors) = inputs.vectors {
        let keys = t
            .vector_masks
            .iter()
            .map(|(k, _)| *k)
            .chain(t.vector_rows.iter().map(|(k, _, _)| *k))
            .chain(t.clip_planes.iter().map(|(k, _)| *k));
        for key in keys {
            if let Some(m) = frame.vector_mask(key, vectors) {
                masks.insert(key, own(m));
            } else if let Some(p) = frame.vector_paint(key, vectors) {
                tiles.insert(
                    key,
                    Surface {
                        width: p.width,
                        height: p.height,
                        colour: p.colour.to_vec(),
                        alpha: p.alpha.to_vec(),
                        colour_sha256: p.colour_sha256,
                        alpha_sha256: p.alpha_sha256,
                    },
                );
            }
        }
    }
    Ok((masks, tiles))
}

/// Moves the coverage mask of group `g`'s layer `li` into a new isolated wrapper group
/// `Group[Layer{content, Normal, 1, 1, mask}]` inserted before `g` (the plan stays index-ordered:
/// every node id at or after the insertion point, the root and the envelope's group ids shift by
/// one), the layer then reads the wrapper with no mask; a mask feather entry moves to the wrapper's
/// layer. Returns the new index of `g`, or `None` for a clip-to-base route or an envelope entry of
/// that layer with anything besides the mask feather (a transform or effects act on the masked
/// content and cannot be split from it here).
fn wrap_masked_entry(frame: &mut FrameLowering, g: usize, li: usize, mask: MaskInput) -> Option<usize> {
    let g32 = u32::try_from(g).ok()?;
    let li32 = u32::try_from(li).ok()?;
    let entry = frame
        .extensions
        .layers
        .iter()
        .position(|e| e.group == PlanNodeId(g32) && e.layer == li32);
    if mask.is_clip_to_base() {
        return None;
    }
    if let Some(i) = entry {
        let e = frame.extensions.layers.get(i)?;
        let feather_only = LayerExtension::new(e.group, e.layer).with_mask_feather(e.mask_feather_px);
        if *e != feather_only {
            return None;
        }
    }
    let parent = super::insert_wrapper(&mut frame.lowering.plan, &mut frame.extensions, g, li, mask)?;
    if let Some(PlanNode::Group(group)) = frame.lowering.plan.nodes.get_mut(parent)
        && let Some(l) = group.layers.get_mut(li)
    {
        l.mask = None;
    }
    if let Some(i) = entry
        && let Some(e) = frame.extensions.layers.get_mut(i)
    {
        e.group = PlanNodeId(g32);
        e.layer = 0;
    }
    Some(parent)
}

/// The (group node, layer index) whose input is the matted layer's content: its single tile node,
/// or an isolated group made only of its tiles.
fn matte_entry(
    plan: &hsk_studio_pigment::render_plan::RenderPlan,
    owner: &BTreeSet<SourceKey>,
) -> Option<(usize, usize)> {
    let is_owned = |id: usize| -> bool {
        match plan.nodes.get(id) {
            Some(PlanNode::Tile(t)) => owner.contains(&t.key),
            Some(PlanNode::Group(g)) => {
                !g.layers.is_empty()
                    && g.layers.iter().all(|l| {
                        matches!(plan.nodes.get(l.input.0 as usize), Some(PlanNode::Tile(t)) if owner.contains(&t.key))
                    })
            }
            _ => false,
        }
    };
    if owner.is_empty() {
        return None;
    }
    for (g, n) in plan.nodes.iter().enumerate() {
        let PlanNode::Group(group) = n else { continue };
        for (li, l) in group.layers.iter().enumerate() {
            if is_owned(l.input.0 as usize) {
                return Some((g, li));
            }
        }
    }
    None
}
