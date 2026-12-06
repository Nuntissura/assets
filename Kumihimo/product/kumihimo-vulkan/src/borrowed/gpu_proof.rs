//! Opt-in hardware fixture using only the existing transient asset-local Owner, never Host adoption or claims.
use super::*;
use crate::{GpuClientPort, Owner, OwnerConfig, PaneId, owner::{HostBuffer, image_barrier}, prepare::{FrameCaps, prepare_frame}, ui::UiLimits};
use kumihimo_ui::{display::{Border, DisplayList, IconId, ImageId, Prim}, geom::{Point, Rect, Rgba8, Scale}, paint::{Canvas, IconMask, ImageRef, Resources, paint}, text::{FaceId, GlyphKey, GlyphMask, ShapedGlyph, ShapedLine, Text, TextError, TextPort}, tokens::{TextStyle, TextToken}};
use std::{fs::{self, OpenOptions}, io::Write, path::{Path, PathBuf}, sync::Arc};

const WIDTH: u32 = 200;
const HEIGHT: u32 = 150;
const CLEAR: Rgba8 = Rgba8::new(19, 19, 19, 255);
type ProofResult<T> = Result<T, String>;
fn failure(error: impl std::fmt::Display) -> String { error.to_string() }
fn bounded_detail(value: &str) -> String {
    let mut chars = value.chars();
    let mut detail: String = chars.by_ref().take(2048).collect();
    if chars.next().is_some() { detail.push_str(" [truncated]"); }
    detail
}

// Same deterministic gradient-mask grammar as tests/support::GradientText, with a fixed 10px raster. No real-font
// shaping/fallback claim is made by this fixture. Forty distinct glyphs force resets of the fixed 32px atlas.
struct ProofText;
impl TextPort for ProofText {
    fn shape(&mut self, text: &str, style: &TextStyle) -> Result<ShapedLine, TextError> {
        let advance = style.size * 0.9;
        let glyphs: Vec<_> = text.char_indices().enumerate().map(|(n, (i, c))| ShapedGlyph {
            face: FaceId(7), glyph_id: u32::from(c), x: n as f32 * advance, y: 0.0, advance,
            cluster: (i as u32, (i + c.len_utf8()) as u32),
        }).collect();
        Ok(ShapedLine { width: glyphs.len() as f32 * advance, glyphs, cap_height: (style.size * 0.7).round() })
    }
    fn rasterize(&mut self, key: GlyphKey) -> Result<GlyphMask, TextError> {
        let seed = key.glyph_id.wrapping_mul(2654435761) ^ u32::from(key.subpx_x) ^ key.px_size_64;
        Ok(GlyphMask { left: 0, top: -10, width: 10, height: 10,
            data: (0..100u32).map(|i| ((i.wrapping_mul(37) ^ seed) % 256) as u8).collect() })
    }
}
struct ProofResources { image: Vec<u8> }
impl ProofResources {
    fn new() -> Self { Self { image: (0..16u8).flat_map(|i| [i * 13, 180, i * 7, 128]).collect() } }
}
impl Resources for ProofResources {
    fn icon(&mut self, _: IconId, px: u32) -> Option<IconMask> {
        Some(IconMask { width: px, height: px, rg: (0..px * px).map(|i| [(i.wrapping_mul(7) % 256) as u8, (i.wrapping_mul(13) % 256) as u8]).collect() })
    }
    fn image(&self, _: ImageId) -> Option<ImageRef<'_>> { Some(ImageRef { width: 4, height: 4, rgba: &self.image }) }
}
fn scene(text: &mut Text) -> ProofResult<DisplayList> {
    let c = Rgba8::new;
    let mut list = DisplayList::default();
    list.push(Prim::Rect { rect: Rect::xywh(0.0, 0.0, 160.0, 120.0), color: c(32, 32, 32, 255) });
    list.push(Prim::RRect { rect: Rect::xywh(4.0, 4.0, 36.0, 22.0), radius: 4.0, fill: c(50, 90, 200, 255), border: Some(Border { width: 1.0, color: c(230, 230, 230, 255) }) });
    list.push(Prim::Shadow { rect: Rect::xywh(52.0, 8.0, 24.0, 12.0), radius: 3.0, offset_y: 2.0, blur: 4.0, color: c(0, 0, 0, 160) });
    list.push(Prim::Rect { rect: Rect::xywh(52.0, 8.0, 24.0, 12.0), color: c(80, 80, 80, 255) });
    list.push(Prim::Line { a: Point::new(4.0, 32.0), b: Point::new(40.0, 38.0), width: 1.0, color: c(240, 240, 240, 255) });
    list.push(Prim::Dash { a: Point::new(50.0, 32.0), b: Point::new(90.0, 32.0), width: 1.5, dash: 3.0, phase: 1.0, on: c(255, 255, 255, 255), off: Some(c(0, 0, 0, 255)) });
    list.push(Prim::Ramp { rect: Rect::xywh(98.0, 4.0, 56.0, 24.0), corners: [c(255, 0, 0, 255), c(0, 255, 0, 255), c(0, 0, 255, 255), c(255, 255, 255, 255)] });
    list.push(Prim::Checker { rect: Rect::xywh(98.0, 34.0, 56.0, 24.0), a: c(204, 204, 204, 255), b: c(255, 255, 255, 255), cell: 4.0 });
    list.push(Prim::Image { rect: Rect::xywh(98.0, 34.0, 56.0, 24.0), image: ImageId(1) });
    list.push(Prim::PushScissor(Rect::xywh(6.5, 48.5, 78.0, 10.0)));
    list.push(Prim::Rect { rect: Rect::xywh(0.0, 44.0, 90.0, 20.0), color: c(70, 180, 90, 255) });
    list.push(Prim::PopScissor);
    for row in 0..4u32 {
        let value: String = (0..10u32).filter_map(|column| char::from_u32(u32::from('A') + row * 10 + column)).collect();
        list.push(Prim::Glyphs { origin: Point::new(4.3, 72.0 + row as f32 * 14.0), token: TextToken::Body,
            glyphs: text.shape(&value, TextToken::Body, 0).map_err(|error| format!("{error:?}"))?.glyphs, color: c(240, 220, 100, 255) });
    }
    list.push(Prim::Icon { rect: Rect::xywh(132.0, 78.0, 12.0, 12.0), icon: IconId(1), form: c(230, 230, 230, 255), hot: c(80, 160, 255, 255) });
    list.push(Prim::Icon { rect: Rect::xywh(132.0, 98.0, 12.0, 12.0), icon: IconId(2), form: c(230, 230, 230, 255), hot: c(255, 80, 80, 255) });
    if Prim::KINDS.iter().any(|kind| !list.items.iter().any(|item| item.kind() == *kind)) { return Err("primitive_class_missing".into()); }
    Ok(list)
}

fn fresh_artifact_dir() -> ProofResult<PathBuf> {
    let requested = PathBuf::from(std::env::var_os("KUMIHIMO_VK_PROOF_DIR").ok_or("KUMIHIMO_VK_PROOF_DIR_required")?);
    if !requested.is_absolute() { return Err("proof_directory_must_be_absolute".into()); }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().find(|p| p.join(".git").exists())
        .ok_or("checkout_root_not_found")?.canonicalize().map_err(failure)?;
    let parent = requested.parent().ok_or("proof_directory_parent_missing")?.canonicalize().map_err(failure)?;
    if parent.starts_with(&root) { return Err("proof_directory_inside_checkout".into()); }
    let name = requested.file_name().ok_or("proof_directory_name_missing")?;
    let output = parent.join(name);
    match fs::symlink_metadata(&output) {
        Ok(_) => return Err("proof_directory_occupied".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {},
        Err(error) => return Err(failure(error)),
    }
    fs::create_dir(&output).map_err(failure)?; // one fresh leaf only, never create_dir_all/fallback.
    Ok(output)
}
fn artifact(dir: &Path, name: &str, bytes: &[u8]) -> ProofResult<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(dir.join(name)).map_err(failure)?;
    file.write_all(bytes).map_err(failure)?;
    file.sync_all().map_err(failure)
}
fn pixels(dir: &Path, prefix: &str, rgba: &[u8], amplify: bool) -> ProofResult<()> {
    if rgba.len() != WIDTH as usize * HEIGHT as usize * 4 { return Err("pixel_length".into()); }
    artifact(dir, &format!("{prefix}.rgba"), rgba)?;
    let mut ppm = format!("P6\n{WIDTH} {HEIGHT}\n255\n").into_bytes();
    for pixel in rgba.chunks_exact(4) { for channel in &pixel[..3] { ppm.push(if amplify { channel.saturating_mul(255) } else { *channel }); } }
    artifact(dir, &format!("{prefix}.ppm"), &ppm)
}

#[derive(Default)]
struct Inventory {
    panes_acquired: usize, panes_released: usize, buffers_acquired: usize, buffers_destroyed: usize,
    pass_acquired: bool, pass_destroyed: bool, owner_dropped: bool, original_submit_pending: bool,
    explicit_release_failed: bool, fallback_used: bool,
}
impl Inventory {
    fn retired(&self) -> bool {
        self.panes_acquired == self.panes_released && self.buffers_acquired == self.buffers_destroyed
            && self.pass_acquired == self.pass_destroyed && self.owner_dropped && !self.original_submit_pending
            && !self.explicit_release_failed && !self.fallback_used
    }
}
#[derive(Default)]
struct Fixture {
    owner: Option<Owner>, objects: Option<PassObjects>, upload: Option<HostBuffer>, instances: Option<HostBuffer>,
    panes: Vec<PaneId>, inventory: Inventory,
}
impl Fixture {
    fn pane(&mut self, width: u32, height: u32) -> ProofResult<PaneId> {
        self.panes.try_reserve(1).map_err(failure)?;
        let pane = self.owner.as_mut().ok_or("owner_missing")?.create_pane(width, height).map_err(failure)?;
        self.panes.push(pane);
        self.inventory.panes_acquired += 1;
        Ok(pane)
    }
    fn cleanup(&mut self) {
        let Some(owner) = self.owner.as_ref() else { return };
        let core = Arc::clone(owner.core());
        // Existing legacy teardown gate: retain EVERYTHING until positive idle or observed device loss. This may
        // outlive the bounded operation wait. No controller, process stop or timeout-as-release is introduced.
        core.wait_idle_for_teardown();
        self.inventory.original_submit_pending = owner.pending_submission();
        if let Some(objects) = self.objects.as_mut() {
            if !objects.is_destroyed() {
                self.inventory.fallback_used = true;
                // SAFETY: this fixture owns the transient device, and the existing actual idle/loss gate above
                // authorizes local cleanup. This is NOT a fabricated Host may_release or Host loss capability.
                unsafe { objects.destroy_unused(); }
                objects.gate.destroyed = true;
            }
            self.inventory.pass_destroyed = objects.is_destroyed();
        }
        self.objects.take();
        for buffer in [&mut self.upload, &mut self.instances] {
            if let Some(mut buffer) = buffer.take() {
                buffer.destroy(&core);
                if buffer.buffer == vk::Buffer::null() && buffer.len == 0 { self.inventory.buffers_destroyed += 1; }
            }
        }
        if let Some(owner) = self.owner.as_mut() {
            for pane in self.panes.drain(..) {
                if owner.release_pane(pane).is_ok() && owner.pane_extent(pane) == Err(Refusal::InvalidPane) {
                    self.inventory.panes_released += 1;
                } else { self.inventory.explicit_release_failed = true; }
            }
        }
        // The Owner still owns any refused pane releases; its existing Drop drains its original submitter and
        // tears those down safely. Such a failure never qualifies the fixture inventory as explicitly retired.
        drop(self.owner.take());
        drop(core);
        self.inventory.owner_dropped = true;
    }
}
impl Drop for Fixture {
    fn drop(&mut self) { self.cleanup(); }
}

fn binding(owner: &Owner, pane: PaneId, device: BorrowedDevice) -> ProofResult<ImageBinding> {
    let (image, view, _) = owner.pane_target(pane).map_err(failure)?;
    let (width, height) = owner.pane_extent(pane).map_err(failure)?;
    Ok(ImageBinding { image: image.as_raw(), view: view.as_raw(), width, height, format: ImageFormat::Rgba8Unorm,
        generation: device.generation, device: device.device, sampled: true, transfer_destination: true, color_attachment: true })
}
fn borrowed_context(owner: &Owner, descriptor_budget: usize) -> BorrowedDevice {
    let core = owner.core();
    // SAFETY: the fixture owns this live physical device. These are actual read-only hardware limit queries.
    let (properties, format, max_buffer) = unsafe {
        let mut v13 = vk::PhysicalDeviceVulkan13Properties::default();
        let properties = {
            let mut properties2 = vk::PhysicalDeviceProperties2::default().push_next(&mut v13);
            core.instance.get_physical_device_properties2(core.physical, &mut properties2);
            properties2.properties
        };
        (properties, core.instance.get_physical_device_format_properties(core.physical, vk::Format::R8G8B8A8_UNORM).optimal_tiling_features, v13.max_buffer_size)
    };
    let required = vk::FormatFeatureFlags::COLOR_ATTACHMENT_BLEND | vk::FormatFeatureFlags::SAMPLED_IMAGE | vk::FormatFeatureFlags::TRANSFER_DST;
    let lease = owner.lease();
    let limits = properties.limits;
    BorrowedDevice { get_instance_proc_addr: lease.get_instance_proc_addr, instance: lease.instance, physical_device: lease.physical_device, device: lease.device,
        generation: u64::from(lease.generation), api_version: properties.api_version,
        dynamic_rendering_enabled: owner.device_info().features.contains(&"dynamicRendering"),
        rgba8_recipe_supported: format.contains(required) && limits.max_bound_descriptor_sets >= 1 && limits.max_push_constants_size >= 8
            && limits.max_per_stage_descriptor_sampled_images >= 3 && limits.max_descriptor_set_sampled_images >= 3,
        limits: BorrowedLimits { target_width: limits.max_framebuffer_width.min(limits.max_viewport_dimensions[0]), target_height: limits.max_framebuffer_height.min(limits.max_viewport_dimensions[1]),
            texture_side: limits.max_image_dimension2_d, buffer_bytes: usize::try_from(max_buffer).unwrap_or(usize::MAX),
            descriptor_sets: descriptor_budget }, // actual fixture-admitted budget, not maxBoundDescriptorSets.
    }
}

struct Observation { max_difference: u8, different_pixels: usize, passes: usize, glyph_versions: usize, wrong_generation_refused: bool, one_shot_refused: bool, wrong_release_refused: bool, destroyed_access_refused: bool }
fn run(dir: &Path, fixture: &mut Fixture) -> ProofResult<Observation> {
    let scale = Scale::new(1.25).ok_or("scale")?;
    let mut text = Text::new(Box::new(ProofText));
    let mut resources = ProofResources::new();
    let list = scene(&mut text)?;
    let mut cpu = Canvas::new(WIDTH, HEIGHT, CLEAR).ok_or("canvas")?;
    let painted = paint(&mut cpu, &list, scale, &mut text, &mut resources);
    if painted.glyph_refusals != 0 || painted.missing_resources != 0 || painted.scissor_underflow != 0 { return Err("cpu_refused_scene".into()); }
    pixels(dir, "cpu", cpu.rgba(), false)?;
    let caps = FrameCaps::default();
    let limits = UiLimits { glyph_min_side: 32, glyph_max_side: 32, icon_min_side: 32, icon_max_side: 32, instance_cap_bytes: 1 << 20, ..UiLimits::default() };
    let frame = prepare_frame((WIDTH, HEIGHT), &[&list], scale, &mut text, &mut resources, limits, caps, true).map_err(failure)?;
    let passes = frame.passes().len();
    let glyph_versions = frame.textures().iter().filter(|texture| matches!(texture.kind, TextureKind::GlyphPage { .. })).count();
    if passes < 2 || glyph_versions != passes || frame.stats().glyphs != 40 || frame.stats().glyph_refusals != 0 || frame.stats().missing_resources != 0 {
        return Err("forced_page_reset_evidence_missing".into());
    }
    if frame.textures().len() + 1 > 64 { return Err("owner_pane_bound".into()); }
    fixture.owner = Some(Owner::open(OwnerConfig::default()).map_err(failure)?);
    let owner = fixture.owner.as_ref().ok_or("owner_missing")?;
    let info = owner.device_info();
    artifact(dir, "adapter-name.txt", info.name.as_bytes())?;
    artifact(dir, "driver-name.txt", info.driver_name.as_bytes())?;
    artifact(dir, "driver-info.txt", info.driver_info.as_bytes())?;
    artifact(dir, "device-uuid.txt", info.device_uuid.as_bytes())?;
    artifact(dir, "adapter-numeric.json", format!("{{\"vendor_id\":{},\"device_id\":{},\"driver_version\":{},\"api_version\":[{},{},{}],\"queue_family\":{}}}\n", info.vendor_id, info.device_id, info.driver_version, info.api_version[0], info.api_version[1], info.api_version[2], info.queue_family).as_bytes())?;
    let device = borrowed_context(owner, caps.max_descriptors);
    let core = Arc::clone(owner.core());
    fixture.upload = Some(HostBuffer::new(&core, frame.upload_bytes().len(), vk::BufferUsageFlags::TRANSFER_SRC).map_err(failure)?);
    fixture.inventory.buffers_acquired += 1;
    fixture.upload.as_mut().ok_or("upload_missing")?.write(frame.upload_bytes()).map_err(failure)?;
    fixture.instances = Some(HostBuffer::new(&core, frame.instance_bytes().len(), vk::BufferUsageFlags::VERTEX_BUFFER).map_err(failure)?);
    fixture.inventory.buffers_acquired += 1;
    fixture.instances.as_mut().ok_or("instances_missing")?.write(frame.instance_bytes()).map_err(failure)?;
    let target_pane = fixture.pane(WIDTH, HEIGHT)?;
    let mut textures = Vec::new();
    textures.try_reserve_exact(frame.textures().len()).map_err(failure)?;
    for requirement in frame.textures() {
        let pane = fixture.pane(requirement.width, requirement.height)?;
        textures.push(TextureBinding { kind: requirement.kind, image: binding(fixture.owner.as_ref().ok_or("owner_missing")?, pane, device)? });
    }
    let owner = fixture.owner.as_ref().ok_or("owner_missing")?;
    let target = binding(owner, target_pane, device)?;
    let buffer = |buffer: &HostBuffer, vertex| BufferBinding { buffer: buffer.buffer.as_raw(), bytes: buffer.len, generation: device.generation, device: device.device, vertex, transfer_source: !vertex };
    let bindings = Bindings { target, textures,
        upload: buffer(fixture.upload.as_ref().ok_or("upload_missing")?, false), instances: buffer(fixture.instances.as_ref().ok_or("instances_missing")?, true) };
    // SAFETY: THIS fixture owns the actual live transient device and every retained binding; it is not Host adoption.
    fixture.objects = Some(unsafe { PassObjects::create(device, frame, bindings) }.map_err(failure)?);
    fixture.inventory.pass_acquired = true;
    let objects = fixture.objects.as_mut().ok_or("objects_missing")?;
    let submit = owner.submitter();
    submit.begin(&core).map_err(failure)?;
    let cmd = submit.cmd;
    for texture in &objects.bindings.textures {
        image_barrier(&core, cmd, vk::Image::from_raw(texture.image.image), vk::ImageLayout::UNDEFINED, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            vk::AccessFlags::empty(), vk::AccessFlags::SHADER_READ, vk::PipelineStageFlags::TOP_OF_PIPE, vk::PipelineStageFlags::FRAGMENT_SHADER);
    }
    image_barrier(&core, cmd, vk::Image::from_raw(target.image), vk::ImageLayout::UNDEFINED, vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
        vk::AccessFlags::empty(), vk::AccessFlags::COLOR_ATTACHMENT_READ | vk::AccessFlags::COLOR_ATTACHMENT_WRITE,
        vk::PipelineStageFlags::TOP_OF_PIPE, vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT);
    // SAFETY: same current original device and live command buffer; the wrong generation must refuse before commands.
    let wrong_generation_refused = unsafe { objects.record(BorrowedDevice { generation: device.generation + 1, ..device }, cmd.as_raw(), target, [CLEAR.r, CLEAR.g, CLEAR.b, CLEAR.a]) } == Err(BorrowError::DeviceMismatch);
    if !wrong_generation_refused || objects.is_recorded() { return Err("wrong_generation_not_refused".into()); }
    // SAFETY: prologue above authorized these actual owned images into the exact required entry layouts; buffers
    // contain the exact immutable frame bytes, all resources are retained by Fixture through actual settlement.
    unsafe { objects.record(device, cmd.as_raw(), target, [CLEAR.r, CLEAR.g, CLEAR.b, CLEAR.a]) }.map_err(failure)?;
    // SAFETY: one-shot refusal must occur before an additional asset command is appended.
    let one_shot_refused = unsafe { objects.record(device, cmd.as_raw(), target, [CLEAR.r, CLEAR.g, CLEAR.b, CLEAR.a]) } == Err(BorrowError::AlreadyRecorded);
    if !one_shot_refused { return Err("second_record_not_refused".into()); }
    image_barrier(&core, cmd, vk::Image::from_raw(target.image), vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL, vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
        vk::AccessFlags::COLOR_ATTACHMENT_WRITE, vk::AccessFlags::TRANSFER_READ, vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT, vk::PipelineStageFlags::TRANSFER);
    submit.submit_wait(&core, &[], &[]).map_err(failure)?;
    if owner.pending_submission() { return Err("original_submit_not_settled".into()); }
    fixture.owner.as_mut().ok_or("owner_missing")?.set_pane_layout(target_pane, vk::ImageLayout::TRANSFER_SRC_OPTIMAL);
    let gpu = fixture.owner.as_mut().ok_or("owner_missing")?.read_pane(target_pane).map_err(failure)?;
    pixels(dir, "gpu", &gpu, false)?;
    let differences: Vec<u8> = cpu.rgba().iter().zip(&gpu).map(|(a, b)| a.abs_diff(*b)).collect();
    pixels(dir, "difference", &differences, true)?;
    let max_difference = differences.iter().copied().max().ok_or("difference_empty")?;
    let different_pixels = differences.chunks_exact(4).filter(|pixel| pixel.iter().any(|channel| *channel != 0)).count();
    let objects = fixture.objects.as_mut().ok_or("objects_missing")?;
    // SAFETY: original submit fence AND readback fence completed; wrong fresh generation must preserve ownership.
    let wrong_release_refused = unsafe { objects.destroy(BorrowedDevice { generation: device.generation + 1, ..device }, ReleaseAuthorization::Retired { generation: device.generation }) } == Err(BorrowError::DeviceMismatch);
    if !wrong_release_refused || objects.is_destroyed() { return Err("wrong_release_not_refused".into()); }
    // SAFETY: actual original transient-owner fences positively settled, SAME generation, no remaining submit refs.
    unsafe { objects.destroy(device, ReleaseAuthorization::Retired { generation: device.generation }) }.map_err(failure)?;
    // SAFETY: a destroyed object's public method must reject before any Vulkan command, even with its former cmd.
    let destroyed_access_refused = unsafe { objects.record(device, cmd.as_raw(), target, [0; 4]) } == Err(BorrowError::Destroyed);
    if !destroyed_access_refused { return Err("destroyed_access_not_refused".into()); }
    Ok(Observation { max_difference, different_pixels, passes, glyph_versions, wrong_generation_refused, one_shot_refused, wrong_release_refused, destroyed_access_refused })
}

/// Explicit opt-in; the owning invocation must pass --ignored AND --exact for THIS full test name, then require
/// one executed ok row plus report.json. An ignored row, missing report or zero-body result provides no credit.
#[test]
#[ignore = "requires admitted offscreen GPU supervisor and fresh external KUMIHIMO_VK_PROOF_DIR"]
fn offscreen_borrowed_matches_cpu_and_retires_fixture_inventory() {
    let dir = fresh_artifact_dir().expect("fresh external artifact directory");
    let mut fixture = Fixture::default();
    // Keep ownership outside the catch: a run panic must still reach the existing real settlement/cleanup path
    // before evidence is finalized. The original panic hook remains captured by the external supervisor.
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&dir, &mut fixture)));
    let (result, run_panicked) = match caught {
        Ok(result) => (result, false),
        Err(payload) => {
            let detail = if let Some(value) = payload.downcast_ref::<String>() { bounded_detail(value) }
                else if let Some(value) = payload.downcast_ref::<&str>() { bounded_detail(value) }
                else { "non_string_panic_payload".into() };
            (Err(format!("run_panicked: {detail}")), true)
        }
    };
    fixture.cleanup();
    let validation = crate::process_validation();
    let inventory = &fixture.inventory;
    let observed = result.as_ref().ok();
    let validation_clean = validation.state != "on" || (validation.errors == 0 && validation.warnings == 0);
    let success = observed.is_some_and(|o| o.max_difference <= 1) && inventory.retired() && validation_clean;
    let failure_reason_written = if !success {
        let mut reasons = Vec::new();
        if let Err(error) = &result { reasons.push(format!("run_error: {}", bounded_detail(error))); }
        if let Some(observed) = observed {
            if observed.max_difference > 1 { reasons.push(format!("pixel_difference_exceeds_one: {}", observed.max_difference)); }
        }
        if !validation_clean { reasons.push(format!("dirty_validation: errors={} warnings={}", validation.errors, validation.warnings)); }
        if !inventory.retired() { reasons.push("fixture_inventory_not_retired; inspect acquired/released and fallback fields in report.json".into()); }
        match artifact(&dir, "failure.txt", reasons.join("\n").as_bytes()) {
            Ok(()) => true,
            Err(error) => { let _ = writeln!(std::io::stderr(), "failure_reason_write_failed: {}", bounded_detail(&error)); false },
        }
    } else { false };
    let numeric = |f: fn(&Observation) -> usize| observed.map_or(0, f);
    let boolean = |f: fn(&Observation) -> bool| observed.is_some_and(f);
    let report = format!(concat!("{{\"schema\":\"kumihimo.borrowed-gpu-proof@1\",\"scope\":\"transient_asset_local\",\"success\":{},\"run_panicked\":{},\"failure_reason_written\":{},",
        "\"width\":{},\"height\":{},\"scale\":1.25,\"required_primitive_classes\":11,\"pixel_comparison_observed\":{},\"max_channel_difference\":{},\"different_pixels\":{},",
        "\"passes\":{},\"fixed_glyph_page_versions\":{},\"wrong_generation_refused\":{},\"one_shot_refused\":{},\"wrong_release_refused\":{},\"destroyed_access_refused\":{},",
        "\"panes_acquired\":{},\"panes_explicitly_released\":{},\"direct_buffers_acquired\":{},\"direct_buffers_destroyed\":{},\"pass_acquired\":{},\"pass_destroyed\":{},",
        "\"original_submit_pending\":{},\"owner_dropped\":{},\"fallback_used\":{},\"explicit_release_failed\":{},\"fixture_inventory_retired\":{},",
        "\"validation_state\":\"{}\",\"validation_errors\":{},\"validation_warnings\":{},\"host_claims_or_global_driver_allocations_measured\":false}}\n"),
        success, run_panicked, failure_reason_written, WIDTH, HEIGHT, observed.is_some(), observed.map_or(255, |o| o.max_difference), numeric(|o| o.different_pixels), numeric(|o| o.passes), numeric(|o| o.glyph_versions),
        boolean(|o| o.wrong_generation_refused), boolean(|o| o.one_shot_refused), boolean(|o| o.wrong_release_refused), boolean(|o| o.destroyed_access_refused),
        inventory.panes_acquired, inventory.panes_released, inventory.buffers_acquired, inventory.buffers_destroyed, inventory.pass_acquired, inventory.pass_destroyed,
        inventory.original_submit_pending, inventory.owner_dropped, inventory.fallback_used, inventory.explicit_release_failed, inventory.retired(), validation.state, validation.errors, validation.warnings);
    artifact(&dir, "report.json", report.as_bytes()).expect("preserve authoritative external report");
    assert!(success, "offscreen borrowed proof FAILED; inspect external report and preserved raw pixels");
    println!("KUMIHIMO_BORROWED_GPU_BODY_COMPLETE fixture_inventory_retired=true max_channel_difference={}", observed.map_or(255, |o| o.max_difference));
}
