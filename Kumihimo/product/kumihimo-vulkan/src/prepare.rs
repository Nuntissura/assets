//! Immutable CPU preparation for a host-owned Vulkan recording. All textures are complete RGBA8 snapshots.
//! The host must create/upload these requirements before recording and retain every version, descriptor and
//! buffer through its actual completion/abort retirement. Preparation provides no device authorization or lease.
use crate::ui::{self, Instance, Plan, RecordStats, Recorder, TraceRecord, UiLimits, Upload};
use crate::Refusal;
use kumihimo_ui::display::{DisplayList, ImageId};
use kumihimo_ui::geom::Scale;
use kumihimo_ui::paint::Resources;
use kumihimo_ui::text::Text;

/// Logical payload and element-metadata bounds for frame materialization, separate from recording's UiLimits.
/// These exclude allocator slack/overhead, the prior Plan, Recorder, Text and provider allocations, and process RSS.
/// Bytes count RGBA8 expansion; actual host resource admission remains external.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameCaps {
    pub max_passes: usize,
    pub max_textures: usize,
    pub max_descriptors: usize,
    pub max_draws: usize,
    pub max_trace_records: usize,
    pub max_texture_side: u32,
    pub max_upload_bytes: usize,
    pub max_instance_bytes: usize,
    pub max_image_bytes: usize,
    pub max_page_bytes: usize,
    /// Sum of the largest requested payload lengths of the two cumulative CPU page buffers.
    pub max_scratch_bytes: usize,
    /// Logical upload/instance bytes plus texture, pass, descriptor, draw and trace element metadata.
    pub max_retained_bytes: usize,
}
impl Default for FrameCaps {
    fn default() -> Self {
        Self {
            max_passes: 16, max_textures: 289, max_descriptors: 4112, max_draws: 4112,
            max_trace_records: 1_000_000, max_texture_side: 16384,
            max_upload_bytes: 512 << 20, max_instance_bytes: 64 << 20,
            max_image_bytes: 256 << 20, max_page_bytes: 256 << 20,
            max_scratch_bytes: 128 << 20,
            max_retained_bytes: 640 << 20,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrepareError {
    Record(Refusal),
    InvalidPlan(&'static str),
    FrameCap(&'static str),
    OutOfMemory,
}
impl std::fmt::Display for PrepareError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { write!(f, "{self:?}") }
}
impl std::error::Error for PrepareError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ByteRange { pub offset: usize, pub len: usize }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextureKind { Dummy, Image(ImageId), GlyphPage { pass: usize }, IconPage { pass: usize } }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextureRequirement {
    pub kind: TextureKind,
    pub width: u32,
    pub height: u32,
    /// Offset in [`PreparedFrame::upload_bytes`], tightly packed RGBA8, four-byte aligned. The host supplies a
    /// sampled + transfer-destination image in ShaderRead layout. Recording will balance its upload transitions;
    /// the upload buffer requires transfer-source usage. No upload/residency is complete merely by preparing.
    pub upload: ByteRange,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DescriptorRequirement {
    /// Texture indices for shader bindings 0 (glyph), 1 (icon), 2 (image or dummy).
    pub textures: [usize; 3],
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PreparedDraw { pub descriptor: usize, pub first_instance: u32, pub instance_count: u32 }
#[derive(Debug, PartialEq, Eq)]
pub struct PreparedPass {
    instances: ByteRange,
    draws: Vec<PreparedDraw>,
}
impl PreparedPass {
    /// Bind the whole-frame instance buffer at this 16-byte aligned offset before this pass's draws.
    pub fn instances(&self) -> ByteRange { self.instances }
    pub fn draws(&self) -> &[PreparedDraw] { &self.draws }
}

/// No mutable getters, borrowed provider data, GPU handles or residency promises.
#[derive(Debug, PartialEq)]
pub struct PreparedFrame {
    extent: (u32, u32),
    uploads: Vec<u8>,
    instances: Vec<u8>,
    textures: Vec<TextureRequirement>,
    descriptors: Vec<DescriptorRequirement>,
    passes: Vec<PreparedPass>,
    stats: RecordStats,
    trace: Vec<TraceRecord>,
}
impl PreparedFrame {
    pub fn extent(&self) -> (u32, u32) { self.extent }
    pub fn upload_bytes(&self) -> &[u8] { &self.uploads }
    pub fn instance_bytes(&self) -> &[u8] { &self.instances }
    pub fn textures(&self) -> &[TextureRequirement] { &self.textures }
    pub fn descriptors(&self) -> &[DescriptorRequirement] { &self.descriptors }
    pub fn passes(&self) -> &[PreparedPass] { &self.passes }
    pub fn stats(&self) -> RecordStats { self.stats }
    pub fn trace(&self) -> &[TraceRecord] { &self.trace }
}

/// A fresh recorder makes every first page complete; no legacy inter-frame residency is borrowed.
#[allow(clippy::too_many_arguments)]
pub fn prepare_frame(
    extent: (u32, u32), lists: &[&DisplayList], scale: Scale, text: &mut Text, resources: &mut dyn Resources,
    limits: UiLimits, caps: FrameCaps, trace: bool,
) -> Result<PreparedFrame, PrepareError> {
    let plan = Recorder::new(limits).record(extent, lists, scale, text, resources, trace).map_err(PrepareError::Record)?;
    prepare_plan(extent, &plan, caps)
}

fn add(a: usize, b: usize) -> Result<usize, PrepareError> { a.checked_add(b).ok_or(PrepareError::InvalidPlan("size_overflow")) }
fn mul(a: usize, b: usize) -> Result<usize, PrepareError> { a.checked_mul(b).ok_or(PrepareError::InvalidPlan("size_overflow")) }
fn aligned(n: usize, alignment: usize) -> Result<usize, PrepareError> { Ok(add(n, alignment - 1)? & !(alignment - 1)) }
fn limit(n: usize, cap: usize, name: &'static str) -> Result<(), PrepareError> {
    if n > cap { Err(PrepareError::FrameCap(name)) } else { Ok(()) }
}
fn reserve<T>(v: &mut Vec<T>, n: usize) -> Result<(), PrepareError> { v.try_reserve_exact(n).map_err(|_| PrepareError::OutOfMemory) }
fn rgba_len(width: u32, height: u32, caps: FrameCaps) -> Result<usize, PrepareError> {
    if width == 0 || height == 0 { return Err(PrepareError::InvalidPlan("empty_texture")); }
    if width > i32::MAX as u32 || height > i32::MAX as u32 { return Err(PrepareError::InvalidPlan("texture_dimension")); }
    if width > caps.max_texture_side || height > caps.max_texture_side { return Err(PrepareError::FrameCap("texture_side")); }
    mul(mul(width as usize, height as usize)?, 4)
}
fn check_uploads(side: u32, uploads: &[Upload], channels: usize) -> Result<(), PrepareError> {
    for u in uploads {
        if u.w == 0 || u.h == 0 || u.x.checked_add(u.w).is_none_or(|x| x > side) || u.y.checked_add(u.h).is_none_or(|y| y > side) {
            return Err(PrepareError::InvalidPlan("upload_rectangle"));
        }
        if u.bytes.len() != mul(mul(u.w as usize, u.h as usize)?, channels)? {
            return Err(PrepareError::InvalidPlan("upload_length"));
        }
    }
    Ok(())
}
fn check_instance(i: &Instance, extent: (u32, u32), glyph_side: u32, icon_side: u32) -> Result<(), PrepareError> {
    let [x0, y0, x1, y1] = i.quad;
    if x0 < 0 || y0 < 0 || x0 >= x1 || y0 >= y1 || x1 as u32 > extent.0 || y1 as u32 > extent.1
        || i.kind > ui::kind::RAMP || i.params.iter().any(|v| !v.is_finite()) {
        return Err(PrepareError::InvalidPlan("instance"));
    }
    if i.kind == ui::kind::GLYPH || i.kind == ui::kind::ICON {
        let side = if i.kind == ui::kind::GLYPH { glyph_side } else { icon_side };
        if i.kind == ui::kind::ICON && i.sel > 1 { return Err(PrepareError::InvalidPlan("icon_channel")); }
        for axis in 0..2 {
            let start = i64::from(i.quad[axis]) - i64::from(i.org[axis]);
            let end = i64::from(i.quad[axis + 2]) - i64::from(i.org[axis]);
            if start < 0 || end > i64::from(side) { return Err(PrepareError::InvalidPlan("page_sample")); }
        }
    }
    Ok(())
}
fn check_image(i: &Instance, width: u32, height: u32) -> Result<(), PrepareError> {
    if i.kind != ui::kind::IMAGE || i.colors[2..] != [width, height] { return Err(PrepareError::InvalidPlan("image_instance")); }
    for (axis, side) in [width, height].into_iter().enumerate() {
        let target = i.colors[axis];
        let start = i64::from(i.quad[axis]) - i64::from(i.org[axis]);
        let end = i64::from(i.quad[axis + 2]) - i64::from(i.org[axis]);
        if target == 0 || target > i32::MAX as u32 || start < 0 || end > i64::from(target)
            || (end - 1).checked_mul(i64::from(side)).is_none_or(|v| v > i64::from(i32::MAX)) {
            return Err(PrepareError::InvalidPlan("image_sample"));
        }
    }
    Ok(())
}

struct Sizes { uploads: usize, instances: usize, textures: usize, draws: usize }
fn validate(extent: (u32, u32), plan: &Plan, caps: FrameCaps) -> Result<Sizes, PrepareError> {
    crate::rgba_len(extent.0, extent.1).map_err(PrepareError::Record)?;
    if ui::INSTANCE_BYTES != 80 || plan.passes.is_empty() { return Err(PrepareError::InvalidPlan("frame_schema")); }
    limit(plan.passes.len(), caps.max_passes, "passes")?;
    limit(plan.trace.len(), caps.max_trace_records, "trace_records")?;
    if plan.images.len() > ui::MAX_FRAME_IMAGES || plan.image_snapshots.len() != plan.images.len() { return Err(PrepareError::InvalidPlan("image_membership")); }
    let textures = add(add(mul(plan.passes.len(), 2)?, plan.images.len())?, 1)?;
    limit(textures, caps.max_textures, "textures")?;
    let mut image_bytes = 0;
    for (index, id) in plan.images.iter().enumerate() {
        if plan.images[..index].contains(id) { return Err(PrepareError::InvalidPlan("duplicate_image")); }
        let image = plan.image_snapshots.get(id).ok_or(PrepareError::InvalidPlan("missing_image"))?;
        let bytes = rgba_len(image.width(), image.height(), caps)?;
        if image.rgba().len() != bytes { return Err(PrepareError::InvalidPlan("image_length")); }
        image_bytes = add(image_bytes, bytes)?;
        if !plan.passes.iter().any(|p| p.batches.iter().any(|b| b.image == Some(*id))) { return Err(PrepareError::InvalidPlan("unused_image")); }
    }
    limit(image_bytes, caps.max_image_bytes, "image_bytes")?;
    let (mut pages, mut instances, mut draws) = (0, 0, 0);
    let (mut glyph_scratch, mut icon_scratch) = (0, 0);
    let (mut previous_glyph, mut previous_icon) = (None, None);
    for pass in &plan.passes {
        glyph_scratch = glyph_scratch.max(rgba_len(pass.glyph_side, pass.glyph_side, caps)?);
        icon_scratch = icon_scratch.max(rgba_len(pass.icon_side, pass.icon_side, caps)?);
        for (side, reset, previous, uploads, channels) in [
            (pass.glyph_side, pass.glyph_reset, &mut previous_glyph, &pass.glyph_uploads, 1),
            (pass.icon_side, pass.icon_reset, &mut previous_icon, &pass.icon_uploads, 2),
        ] {
            if !reset && *previous != Some(side) { return Err(PrepareError::InvalidPlan("incomplete_page")); }
            *previous = Some(side);
            pages = add(pages, rgba_len(side, side, caps)?)?;
            check_uploads(side, uploads, channels)?;
        }
        instances = add(aligned(instances, 16)?, mul(pass.instances.len(), ui::INSTANCE_BYTES)?)?;
        if pass.instances.len() > u32::MAX as usize { return Err(PrepareError::InvalidPlan("instance_count")); }
        for instance in &pass.instances { check_instance(instance, extent, pass.glyph_side, pass.icon_side)?; }
        let mut next = 0usize;
        for batch in &pass.batches {
            let end = add(batch.first as usize, batch.count as usize)?;
            if batch.count == 0 || batch.first as usize != next || end > pass.instances.len() { return Err(PrepareError::InvalidPlan("batch_range")); }
            match batch.image {
                Some(id) => {
                    if !plan.images.contains(&id) { return Err(PrepareError::InvalidPlan("batch_image")); }
                    let image = plan.image_snapshots.get(&id).ok_or(PrepareError::InvalidPlan("missing_image"))?;
                    for instance in &pass.instances[next..end] { check_image(instance, image.width(), image.height())?; }
                }
                None if pass.instances[next..end].iter().any(|i| i.kind == ui::kind::IMAGE) => return Err(PrepareError::InvalidPlan("unbound_image")),
                None => {},
            }
            next = end;
        }
        if next != pass.instances.len() { return Err(PrepareError::InvalidPlan("unbatched_instances")); }
        draws = add(draws, pass.batches.len())?;
    }
    let uploads = add(add(pages, image_bytes)?, 4)?;
    limit(pages, caps.max_page_bytes, "page_bytes")?;
    limit(add(glyph_scratch, icon_scratch)?, caps.max_scratch_bytes, "scratch_bytes")?;
    limit(uploads, caps.max_upload_bytes, "upload_bytes")?;
    limit(instances, caps.max_instance_bytes, "instance_bytes")?;
    limit(draws, caps.max_draws, "draws")?;
    limit(draws, caps.max_descriptors, "descriptors")?;
    let mut retained = add(uploads, instances)?;
    for (count, size) in [
        (textures, std::mem::size_of::<TextureRequirement>()), (draws, std::mem::size_of::<DescriptorRequirement>()),
        (draws, std::mem::size_of::<PreparedDraw>()), (plan.passes.len(), std::mem::size_of::<PreparedPass>()),
        (plan.trace.len(), std::mem::size_of::<TraceRecord>()),
    ] { retained = add(retained, mul(count, size)?)?; }
    limit(retained, caps.max_retained_bytes, "retained_bytes")?;
    Ok(Sizes { uploads, instances, textures, draws })
}

/// Validates a complete fresh-recorder plan before materializing any page. Useful when a caller records separately.
/// Plans that rely on pre-existing atlas residency are refused. Each pass gets separate complete page versions.
pub fn prepare_plan(extent: (u32, u32), plan: &Plan, caps: FrameCaps) -> Result<PreparedFrame, PrepareError> {
    let sizes = validate(extent, plan, caps)?;
    let mut frame = PreparedFrame { extent, uploads: Vec::new(), instances: Vec::new(), textures: Vec::new(), descriptors: Vec::new(), passes: Vec::new(), stats: plan.stats, trace: Vec::new() };
    reserve(&mut frame.uploads, sizes.uploads)?;
    reserve(&mut frame.instances, sizes.instances)?;
    reserve(&mut frame.textures, sizes.textures)?;
    reserve(&mut frame.descriptors, sizes.draws)?;
    reserve(&mut frame.passes, plan.passes.len())?;
    reserve(&mut frame.trace, plan.trace.len())?;
    frame.trace.extend_from_slice(&plan.trace);
    frame.texture(TextureKind::Dummy, 1, 1, &[0; 4]);
    for id in &plan.images {
        let image = plan.image_snapshots.get(id).ok_or(PrepareError::InvalidPlan("missing_image"))?;
        frame.texture(TextureKind::Image(*id), image.width(), image.height(), image.rgba());
    }
    let (mut glyph, mut icon) = (Vec::new(), Vec::new());
    for (index, pass) in plan.passes.iter().enumerate() {
        page(&mut glyph, pass.glyph_side, pass.glyph_reset, &pass.glyph_uploads, 1)?;
        page(&mut icon, pass.icon_side, pass.icon_reset, &pass.icon_uploads, 2)?;
        let glyph_id = frame.texture(TextureKind::GlyphPage { pass: index }, pass.glyph_side, pass.glyph_side, &glyph);
        let icon_id = frame.texture(TextureKind::IconPage { pass: index }, pass.icon_side, pass.icon_side, &icon);
        let start = aligned(frame.instances.len(), 16)?;
        frame.instances.resize(start, 0);
        for instance in &pass.instances { encode_instance(&mut frame.instances, instance); }
        let mut prepared = PreparedPass { instances: ByteRange { offset: start, len: frame.instances.len() - start }, draws: Vec::new() };
        reserve(&mut prepared.draws, pass.batches.len())?;
        for batch in &pass.batches {
            let image = match batch.image {
                None => 0,
                Some(id) => 1 + plan.images.iter().position(|v| *v == id).ok_or(PrepareError::InvalidPlan("batch_image"))?,
            };
            let descriptor = frame.descriptors.len();
            frame.descriptors.push(DescriptorRequirement { textures: [glyph_id, icon_id, image] });
            prepared.draws.push(PreparedDraw { descriptor, first_instance: batch.first, instance_count: batch.count });
        }
        frame.passes.push(prepared);
    }
    Ok(frame)
}
impl PreparedFrame {
    fn texture(&mut self, kind: TextureKind, width: u32, height: u32, bytes: &[u8]) -> usize {
        let index = self.textures.len();
        let upload = ByteRange { offset: self.uploads.len(), len: bytes.len() };
        self.uploads.extend_from_slice(bytes);
        self.textures.push(TextureRequirement { kind, width, height, upload });
        index
    }
}
fn page(page: &mut Vec<u8>, side: u32, reset: bool, uploads: &[Upload], channels: usize) -> Result<(), PrepareError> {
    let len = mul(mul(side as usize, side as usize)?, 4)?;
    if reset {
        page.clear();
        reserve(page, len)?;
        page.resize(len, 0);
    }
    if page.len() != len { return Err(PrepareError::InvalidPlan("incomplete_page")); }
    for u in uploads {
        for y in 0..u.h as usize {
            for x in 0..u.w as usize {
                let source = (y * u.w as usize + x) * channels;
                let target = ((u.y as usize + y) * side as usize + u.x as usize + x) * 4;
                page[target..target + 4].copy_from_slice(&[u.bytes[source], if channels == 2 { u.bytes[source + 1] } else { 0 }, 0, 255]);
            }
        }
    }
    Ok(())
}
fn encode_instance(bytes: &mut Vec<u8>, i: &Instance) {
    for v in i.quad { bytes.extend_from_slice(&v.to_le_bytes()); }
    bytes.extend_from_slice(&i.kind.to_le_bytes());
    bytes.extend_from_slice(&i.sel.to_le_bytes());
    for v in i.org { bytes.extend_from_slice(&v.to_le_bytes()); }
    for v in i.colors { bytes.extend_from_slice(&v.to_le_bytes()); }
    for v in i.params { bytes.extend_from_slice(&v.to_le_bytes()); }
}
