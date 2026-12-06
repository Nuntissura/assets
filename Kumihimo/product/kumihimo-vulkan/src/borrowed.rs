//! Host-owned, command-only Vulkan UI recording. Raw numbers describe bindings, never authorize their use.
//! The host owns the device, image/buffer memory, upload writes, command buffer, submit and retirement. It must
//! retain this object and every bound resource until actual may_release, including timeout/abort paths.
use ash::vk::{self, Handle};
use crate::{pipeline, owner::vk_refusal, prepare::{PreparedFrame, TextureKind}, ui::RecordStats, Refusal};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BorrowedLimits {
    /// Actual minimum framebuffer/viewport limits of the authorized device.
    pub target_width: u32,
    pub target_height: u32,
    pub texture_side: u32,
    pub buffer_bytes: usize,
    /// Host-admitted whole-frame descriptor-set budget.
    pub descriptor_sets: usize,
}
/// A fresh caller-owned authorization context is required at every unsafe operation. Equality checks only detect
/// stale/mismatched metadata. These handles/function pointers and generation are not a safe capability token.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BorrowedDevice {
    pub get_instance_proc_addr: usize,
    pub instance: u64,
    pub physical_device: u64,
    pub device: u64,
    pub generation: u64,
    pub api_version: u32,
    pub dynamic_rendering_enabled: bool,
    /// RGBA8_UNORM colour blend, sampled-image and transfer-destination support were checked by the host.
    pub rgba8_recipe_supported: bool,
    pub limits: BorrowedLimits,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageFormat { Rgba8Unorm, Other(u32) }
/// Single-layer, one-mip 2D image and colour view, sample count one. Flags describe actual creation usages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImageBinding {
    pub image: u64,
    pub view: u64,
    pub width: u32,
    pub height: u32,
    pub format: ImageFormat,
    pub generation: u64,
    pub device: u64,
    pub sampled: bool,
    pub transfer_destination: bool,
    pub color_attachment: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextureBinding { pub kind: TextureKind, pub image: ImageBinding }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BufferBinding {
    pub buffer: u64,
    pub bytes: usize,
    pub generation: u64,
    pub device: u64,
    pub vertex: bool,
    pub transfer_source: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bindings {
    pub target: ImageBinding,
    pub upload: BufferBinding,
    pub instances: BufferBinding,
    /// Exact PreparedFrame::textures order, distinct images and views for every retained page version.
    pub textures: Vec<TextureBinding>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BorrowError {
    Invalid(&'static str),
    DeviceMismatch,
    AlreadyRecorded,
    Destroyed,
    OutOfMemory,
    Vulkan(Refusal),
}
impl std::fmt::Display for BorrowError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { write!(f, "{self:?}") }
}
impl std::error::Error for BorrowError {}

fn device_valid(device: BorrowedDevice) -> Result<(), BorrowError> {
    if device.get_instance_proc_addr == 0 || device.instance == 0 || device.physical_device == 0 || device.device == 0 || device.generation == 0 {
        return Err(BorrowError::Invalid("device"));
    }
    if device.api_version >> 29 != 0 || device.api_version < vk::API_VERSION_1_3 || !device.dynamic_rendering_enabled || !device.rgba8_recipe_supported {
        return Err(BorrowError::Invalid("device_features"));
    }
    Ok(())
}
fn image_valid(image: ImageBinding, device: BorrowedDevice) -> Result<(), BorrowError> {
    if image.image == 0 || image.view == 0 || image.width == 0 || image.height == 0 || image.generation != device.generation || image.device != device.device {
        return Err(BorrowError::Invalid("image"));
    }
    if image.format != ImageFormat::Rgba8Unorm { return Err(BorrowError::Invalid("image_format")); }
    Ok(())
}
fn range(offset: usize, len: usize, capacity: usize, alignment: usize) -> Result<(), BorrowError> {
    if offset % alignment != 0 || offset.checked_add(len).is_none_or(|end| end > capacity) {
        return Err(BorrowError::Invalid("buffer_range"));
    }
    Ok(())
}
/// Pure metadata consistency checks. Success does not establish authorization, live handles, memory contents,
/// layouts, actual creation usage flags, host completion or exclusive command-buffer ownership.
pub fn validate_bindings(device: BorrowedDevice, frame: &PreparedFrame, bindings: &Bindings) -> Result<(), BorrowError> {
    device_valid(device)?;
    let target = bindings.target;
    image_valid(target, device)?;
    if (target.width, target.height) != frame.extent() || !target.color_attachment
        || target.width > device.limits.target_width || target.height > device.limits.target_height {
        return Err(BorrowError::Invalid("target"));
    }
    for (buffer, bytes, vertex) in [(bindings.upload, frame.upload_bytes().len(), false), (bindings.instances, frame.instance_bytes().len(), true)] {
        if buffer.buffer == 0 || buffer.generation != device.generation || buffer.device != device.device || buffer.bytes < bytes || buffer.bytes > device.limits.buffer_bytes
            || (vertex && !buffer.vertex) || (!vertex && !buffer.transfer_source) {
            return Err(BorrowError::Invalid("buffer"));
        }
    }
    if bindings.upload.buffer == bindings.instances.buffer { return Err(BorrowError::Invalid("aliased_buffers")); }
    if bindings.textures.len() != frame.textures().len() { return Err(BorrowError::Invalid("texture_count")); }
    for (index, (bound, required)) in bindings.textures.iter().zip(frame.textures()).enumerate() {
        let image = bound.image;
        image_valid(image, device)?;
        if bound.kind != required.kind || (image.width, image.height) != (required.width, required.height)
            || !image.sampled || !image.transfer_destination || image.width > device.limits.texture_side || image.height > device.limits.texture_side {
            return Err(BorrowError::Invalid("texture"));
        }
        if image.image == target.image || image.view == target.view || bindings.textures[..index].iter().any(|other| other.image.image == image.image || other.image.view == image.view) {
            return Err(BorrowError::Invalid("aliased_images"));
        }
        range(required.upload.offset, required.upload.len, frame.upload_bytes().len(), 4)?;
        range(required.upload.offset, required.upload.len, bindings.upload.bytes, 4)?;
    }
    if frame.descriptors().len() > device.limits.descriptor_sets || frame.descriptors().len() > u32::MAX as usize / 3 {
        return Err(BorrowError::Invalid("descriptor_capacity"));
    }
    for descriptor in frame.descriptors() {
        if descriptor.textures.iter().any(|index| *index >= bindings.textures.len()) { return Err(BorrowError::Invalid("descriptor_texture")); }
    }
    for pass in frame.passes() {
        let bytes = pass.instances();
        range(bytes.offset, bytes.len, frame.instance_bytes().len(), 16)?;
        range(bytes.offset, bytes.len, bindings.instances.bytes, 16)?;
        if bytes.len % crate::ui::INSTANCE_BYTES != 0 { return Err(BorrowError::Invalid("instance_stride")); }
        for draw in pass.draws() {
            if draw.descriptor >= frame.descriptors().len() || draw.instance_count == 0
                || draw.first_instance.checked_add(draw.instance_count).is_none_or(|end| end as usize > bytes.len / crate::ui::INSTANCE_BYTES) {
                return Err(BorrowError::Invalid("draw_range"));
            }
        }
    }
    Ok(())
}

#[derive(Default)]
struct RecordGate { recorded: bool, destroyed: bool }
impl RecordGate {
    fn begin(&mut self, expected: BorrowedDevice, fresh: BorrowedDevice, frame: &PreparedFrame, bindings: &Bindings, command_buffer: u64, target: ImageBinding) -> Result<(), BorrowError> {
        if self.destroyed { return Err(BorrowError::Destroyed); }
        if self.recorded { return Err(BorrowError::AlreadyRecorded); }
        if fresh != expected { return Err(BorrowError::DeviceMismatch); }
        if command_buffer == 0 || target != bindings.target { return Err(BorrowError::Invalid("record_target_or_command")); }
        validate_bindings(fresh, frame, bindings)?;
        self.recorded = true;
        Ok(())
    }
}

/// A statement of the host's actual release decision, not a proof producer or a substitute for may_release.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReleaseAuthorization {
    Retired { generation: u64 },
    HandlesToReleaseAfterLoss { generation: u64 },
}
fn release_allowed(expected: BorrowedDevice, fresh: BorrowedDevice, authorization: ReleaseAuthorization) -> bool {
    let same_handles = fresh.get_instance_proc_addr == expected.get_instance_proc_addr && fresh.instance == expected.instance
        && fresh.physical_device == expected.physical_device && fresh.device == expected.device;
    match authorization {
        ReleaseAuthorization::Retired { generation } => fresh == expected && generation == expected.generation,
        ReleaseAuthorization::HandlesToReleaseAfterLoss { generation } => same_handles && fresh.generation == expected.generation && generation == expected.generation,
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecordedOnly { pub passes: usize, pub draws: usize, pub stats: RecordStats }

/// No Vulkan-owning Drop. The host must retain this object across recording/submit/abort/timeout and explicitly
/// destroy it after a real release decision. Dropping it early abandons handles; it never frees in-flight objects.
#[must_use = "retain through actual host retirement and call unsafe destroy explicitly"]
pub struct PassObjects {
    identity: BorrowedDevice,
    gpu: ash::Device,
    frame: PreparedFrame,
    bindings: Bindings,
    set_layout: vk::DescriptorSetLayout,
    layout: vk::PipelineLayout,
    pipeline: vk::Pipeline,
    pool: vk::DescriptorPool,
    sets: Vec<vk::DescriptorSet>,
    gate: RecordGate,
}
struct ConstructionGuard<'a> { objects: &'a mut PassObjects, committed: bool }
impl Drop for ConstructionGuard<'_> {
    fn drop(&mut self) {
        if !self.committed {
            // SAFETY: this exclusive local guard exists only before create returns; no command can reference these
            // objects. It also covers unwinding during constructor housekeeping, without adding GPU Drop to output.
            unsafe { self.objects.destroy_unused(); }
        }
    }
}
impl PassObjects {
    /// # Safety
    /// The caller must freshly authorize this live instance/device/generation and every binding, preserve valid
    /// loader function pointers, and serialize Vulkan access. Vulkan 1.3 dynamicRendering and the stated limits,
    /// UNORM blend/sample/transfer support must really be enabled/supported. Images/views are single-sample, one
    /// layer/mip 2D colour views. Bound memory is host-owned, distinct and remains alive through explicit destroy.
    /// The host must write the EXACT prepared upload/instance bytes and keep them immutable through retirement.
    pub unsafe fn create(device: BorrowedDevice, frame: PreparedFrame, bindings: Bindings) -> Result<Self, BorrowError> {
        validate_bindings(device, &frame, &bindings)?;
        // SAFETY: the caller guarantees valid loader ABI, instance and device, for the object's whole lifetime.
        let gpu = unsafe {
            let static_fn = ash::StaticFn { get_instance_proc_addr: std::mem::transmute::<usize, vk::PFN_vkGetInstanceProcAddr>(device.get_instance_proc_addr) };
            let instance = ash::Instance::load(&static_fn, vk::Instance::from_raw(device.instance));
            ash::Device::load(instance.fp_v1_0(), vk::Device::from_raw(device.device))
        };
        let mut objects = Self { identity: device, gpu, frame, bindings, set_layout: vk::DescriptorSetLayout::null(), layout: vk::PipelineLayout::null(), pipeline: vk::Pipeline::null(), pool: vk::DescriptorPool::null(), sets: Vec::new(), gate: RecordGate::default() };
        let mut construction = ConstructionGuard { objects: &mut objects, committed: false };
        construction.objects.build()?;
        construction.committed = true;
        drop(construction);
        Ok(objects)
    }
    pub fn frame(&self) -> &PreparedFrame { &self.frame }
    pub fn is_recorded(&self) -> bool { self.gate.recorded }
    pub fn is_destroyed(&self) -> bool { self.gate.destroyed }

    fn build(&mut self) -> Result<(), BorrowError> {
        self.set_layout = pipeline::set_layout(&self.gpu).map_err(BorrowError::Vulkan)?;
        if self.set_layout == vk::DescriptorSetLayout::null() { return Err(BorrowError::Invalid("set_layout")); }
        self.layout = pipeline::layout(&self.gpu, self.set_layout).map_err(BorrowError::Vulkan)?;
        if self.layout == vk::PipelineLayout::null() { return Err(BorrowError::Invalid("pipeline_layout")); }
        self.pipeline = pipeline::create(&self.gpu, self.layout).map_err(BorrowError::Vulkan)?;
        if self.pipeline == vk::Pipeline::null() { return Err(BorrowError::Invalid("pipeline")); }
        let count = self.frame.descriptors().len();
        if count == 0 { return Ok(()); }
        let mut layouts = Vec::new();
        layouts.try_reserve_exact(count).map_err(|_| BorrowError::OutOfMemory)?;
        layouts.resize(count, self.set_layout);
        let sizes = [vk::DescriptorPoolSize::default().ty(vk::DescriptorType::SAMPLED_IMAGE).descriptor_count((count * 3) as u32)];
        // SAFETY: creation-only, checked descriptor count and live layout/device, not visible to any submit.
        unsafe {
            self.pool = self.gpu.create_descriptor_pool(&vk::DescriptorPoolCreateInfo::default().max_sets(count as u32).pool_sizes(&sizes), None).map_err(|e| BorrowError::Vulkan(vk_refusal(e)))?;
            if self.pool == vk::DescriptorPool::null() { return Err(BorrowError::Invalid("descriptor_pool")); }
            self.sets = self.gpu.allocate_descriptor_sets(&vk::DescriptorSetAllocateInfo::default().descriptor_pool(self.pool).set_layouts(&layouts)).map_err(|e| BorrowError::Vulkan(vk_refusal(e)))?;
        }
        if self.sets.len() != count || self.sets.iter().any(|set| *set == vk::DescriptorSet::null()) { return Err(BorrowError::Invalid("allocated_descriptor_count")); }
        for (requirement, set) in self.frame.descriptors().iter().zip(&self.sets) {
            let image = |index: usize| [vk::DescriptorImageInfo::default().image_view(vk::ImageView::from_raw(self.bindings.textures[index].image.view)).image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)];
            let infos = [image(requirement.textures[0]), image(requirement.textures[1]), image(requirement.textures[2])];
            let write = |binding: usize| vk::WriteDescriptorSet::default().dst_set(*set).dst_binding(binding as u32).descriptor_type(vk::DescriptorType::SAMPLED_IMAGE).image_info(&infos[binding]);
            let writes = [write(0), write(1), write(2)];
            // SAFETY: immutable fresh sets; all views satisfy validated binding counts and caller lifetime contract.
            unsafe { self.gpu.update_descriptor_sets(&writes, &[]); }
        }
        Ok(())
    }

    /// Appends commands only. No allocation, resource query, begin/endCommandBuffer, submit, wait or destruction.
    /// # Safety
    /// Fresh actual host authorization is required for the same live device/generation, already-recording command
    /// buffer and all immutable objects/bindings. No render pass/rendering instance is active. The host has made
    /// host buffer writes visible to these commands and owner-authorized each texture into ShaderRead in THIS
    /// submit. Target enters/leaves ColorAttachment. All resources remain retained until actual host may_release;
    /// success means recorded only. A panic or abort after commands begin also requires host retirement.
    pub unsafe fn record(&mut self, device: BorrowedDevice, command_buffer: u64, target: ImageBinding, clear: [u8; 4]) -> Result<RecordedOnly, BorrowError> {
        if self.gate.destroyed { return Err(BorrowError::Destroyed); }
        if self.set_layout == vk::DescriptorSetLayout::null() || self.layout == vk::PipelineLayout::null() || self.pipeline == vk::Pipeline::null()
            || self.sets.len() != self.frame.descriptors().len() || self.sets.iter().any(|set| *set == vk::DescriptorSet::null()) {
            return Err(BorrowError::Invalid("pass_objects"));
        }
        self.gate.begin(self.identity, device, &self.frame, &self.bindings, command_buffer, target)?;
        let cmd = vk::CommandBuffer::from_raw(command_buffer);
        let gpu = &self.gpu;
        let upload = vk::Buffer::from_raw(self.bindings.upload.buffer);
        let vertex = vk::Buffer::from_raw(self.bindings.instances.buffer);
        // All fallible validation precedes this first command. All arrays below are fixed-size stack values.
        for (texture, required) in self.bindings.textures.iter().zip(self.frame.textures()) {
            let image = vk::Image::from_raw(texture.image.image);
            // SAFETY: record contract guarantees current ShaderRead layout and exact live charged upload bytes.
            unsafe {
                texture_barrier(gpu, cmd, image, true);
                let region = [vk::BufferImageCopy::default().buffer_offset(required.upload.offset as u64)
                    .image_subresource(crate::owner::color_layers()).image_extent(vk::Extent3D { width: required.width, height: required.height, depth: 1 })];
                gpu.cmd_copy_buffer_to_image(cmd, upload, image, vk::ImageLayout::TRANSFER_DST_OPTIMAL, &region);
                texture_barrier(gpu, cmd, image, false);
            }
        }
        let (width, height) = self.frame.extent();
        let area = vk::Rect2D { offset: vk::Offset2D { x: 0, y: 0 }, extent: vk::Extent2D { width, height } };
        let viewport = [vk::Viewport { x: 0.0, y: 0.0, width: width as f32, height: height as f32, min_depth: 0.0, max_depth: 1.0 }];
        let mut size = [0u8; 8];
        size[..4].copy_from_slice(&(width as f32).to_le_bytes());
        size[4..].copy_from_slice(&(height as f32).to_le_bytes());
        let mut draws = 0;
        for (index, pass) in self.frame.passes().iter().enumerate() {
            if index != 0 {
                let barriers = [vk::ImageMemoryBarrier::default().image(vk::Image::from_raw(target.image))
                    .old_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL).new_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                    .src_access_mask(vk::AccessFlags::COLOR_ATTACHMENT_WRITE)
                    .dst_access_mask(vk::AccessFlags::COLOR_ATTACHMENT_READ | vk::AccessFlags::COLOR_ATTACHMENT_WRITE)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED).dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .subresource_range(crate::owner::color_range())];
                // SAFETY: consecutive dynamic-rendering instances load the previous instance's target writes.
                unsafe { gpu.cmd_pipeline_barrier(cmd, vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT, vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT, vk::DependencyFlags::empty(), &[], &[], &barriers); }
            }
            let attachment = [vk::RenderingAttachmentInfo::default().image_view(vk::ImageView::from_raw(target.view))
                .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                .load_op(if index == 0 { vk::AttachmentLoadOp::CLEAR } else { vk::AttachmentLoadOp::LOAD })
                .store_op(vk::AttachmentStoreOp::STORE)
                .clear_value(vk::ClearValue { color: vk::ClearColorValue { float32: clear.map(|c| f32::from(c) / 255.0) } })];
            let rendering = vk::RenderingInfo::default().render_area(area).layer_count(1).color_attachments(&attachment);
            // SAFETY: complete validation and fresh authorization above; host keeps all objects through retirement.
            unsafe {
                gpu.cmd_begin_rendering(cmd, &rendering);
                gpu.cmd_set_viewport(cmd, 0, &viewport);
                gpu.cmd_set_scissor(cmd, 0, &[area]);
                if !pass.draws().is_empty() {
                    gpu.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, self.pipeline);
                    gpu.cmd_push_constants(cmd, self.layout, vk::ShaderStageFlags::VERTEX, 0, &size);
                    gpu.cmd_bind_vertex_buffers(cmd, 0, &[vertex], &[pass.instances().offset as u64]);
                    for draw in pass.draws() {
                        gpu.cmd_bind_descriptor_sets(cmd, vk::PipelineBindPoint::GRAPHICS, self.layout, 0, &[self.sets[draw.descriptor]], &[]);
                        gpu.cmd_draw(cmd, 4, draw.instance_count, 0, draw.first_instance);
                        draws += 1;
                    }
                }
                gpu.cmd_end_rendering(cmd);
            }
        }
        Ok(RecordedOnly { passes: self.frame.passes().len(), draws, stats: self.frame.stats() })
    }

    /// # Safety
    /// The caller must provide actual may_release for ALL recorded/possibly recorded references, or the real
    /// handles_to_release authorization after loss/revoke. An enum value is not proof. The original parent device
    /// and function pointers remain valid; no old handles may be applied to a newly created device reusing numbers.
    /// No implicit wait or queue operation occurs. A refusal leaves this object and its handles intact.
    pub unsafe fn destroy(&mut self, device: BorrowedDevice, authorization: ReleaseAuthorization) -> Result<(), BorrowError> {
        if self.gate.destroyed { return Err(BorrowError::Destroyed); }
        if !release_allowed(self.identity, device, authorization) { return Err(BorrowError::DeviceMismatch); }
        // SAFETY: this method's caller supplies actual external retirement/loss authority for these exact handles.
        unsafe { self.destroy_unused(); }
        self.gate.destroyed = true;
        Ok(())
    }
    unsafe fn destroy_unused(&mut self) {
        // SAFETY: called only for never-recorded construction outputs or after actual external release authority.
        unsafe {
            self.gpu.destroy_descriptor_pool(self.pool, None);
            self.gpu.destroy_pipeline(self.pipeline, None);
            self.gpu.destroy_pipeline_layout(self.layout, None);
            self.gpu.destroy_descriptor_set_layout(self.set_layout, None);
        }
        self.pool = vk::DescriptorPool::null(); self.pipeline = vk::Pipeline::null();
        self.layout = vk::PipelineLayout::null(); self.set_layout = vk::DescriptorSetLayout::null();
        self.sets.clear();
    }
}
unsafe fn texture_barrier(device: &ash::Device, cmd: vk::CommandBuffer, image: vk::Image, to_transfer: bool) {
    let (old, new, source_access, target_access, source_stage, target_stage) = if to_transfer {
        (vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL, vk::ImageLayout::TRANSFER_DST_OPTIMAL,
         vk::AccessFlags::SHADER_READ, vk::AccessFlags::TRANSFER_WRITE, vk::PipelineStageFlags::FRAGMENT_SHADER, vk::PipelineStageFlags::TRANSFER)
    } else {
        (vk::ImageLayout::TRANSFER_DST_OPTIMAL, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
         vk::AccessFlags::TRANSFER_WRITE, vk::AccessFlags::SHADER_READ, vk::PipelineStageFlags::TRANSFER, vk::PipelineStageFlags::FRAGMENT_SHADER)
    };
    let barriers = [vk::ImageMemoryBarrier::default().image(image).old_layout(old).new_layout(new)
        .src_access_mask(source_access).dst_access_mask(target_access)
        .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED).dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .subresource_range(crate::owner::color_range())];
    // SAFETY: the enclosing record contract supplies actual layouts, exclusive access and live resources.
    unsafe { device.cmd_pipeline_barrier(cmd, source_stage, target_stage, vk::DependencyFlags::empty(), &[], &[], &barriers); }
}

#[cfg(test)]
mod gpu_proof;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{prepare::{FrameCaps, prepare_plan}, ui::{PassPlan, Plan}};

    #[test]
    fn actual_record_gate_refuses_stale_inputs_and_reuse_before_commands() {
        let frame = prepare_plan((4, 4), &Plan { passes: vec![PassPlan { glyph_side: 1, glyph_reset: true, icon_side: 1, icon_reset: true, ..PassPlan::default() }], ..Plan::default() }, FrameCaps::default()).unwrap();
        let device = BorrowedDevice { get_instance_proc_addr: 1, instance: 2, physical_device: 3, device: 4, generation: 5,
            api_version: vk::API_VERSION_1_3, dynamic_rendering_enabled: true, rgba8_recipe_supported: true,
            limits: BorrowedLimits { target_width: 4, target_height: 4, texture_side: 1, buffer_bytes: 4096, descriptor_sets: 0 } };
        let image = |id, w, h| ImageBinding { image: id, view: id + 100, width: w, height: h, format: ImageFormat::Rgba8Unorm,
            generation: 5, device: 4, sampled: true, transfer_destination: true, color_attachment: true };
        let buffer = |id| BufferBinding { buffer: id, bytes: 4096, generation: 5, device: 4, vertex: true, transfer_source: true };
        let bindings = Bindings { target: image(10, 4, 4), upload: buffer(20), instances: buffer(21),
            textures: frame.textures().iter().enumerate().map(|(n, r)| TextureBinding { kind: r.kind, image: image(30 + n as u64, r.width, r.height) }).collect() };
        let mut gate = RecordGate::default();
        assert_eq!(gate.begin(device, BorrowedDevice { generation: 6, ..device }, &frame, &bindings, 1, bindings.target), Err(BorrowError::DeviceMismatch));
        assert!(!gate.recorded);
        assert_eq!(gate.begin(device, device, &frame, &bindings, 0, bindings.target), Err(BorrowError::Invalid("record_target_or_command")));
        assert!(!gate.recorded);
        assert_eq!(gate.begin(device, device, &frame, &bindings, 1, bindings.target), Ok(()));
        assert_eq!(gate.begin(device, device, &frame, &bindings, 1, bindings.target), Err(BorrowError::AlreadyRecorded));
    }

    #[test]
    fn actual_release_check_refuses_wrong_parent_or_generation_without_consuming_ownership() {
        let expected = BorrowedDevice { get_instance_proc_addr: 1, instance: 2, physical_device: 3, device: 4, generation: 5,
            api_version: vk::API_VERSION_1_3, dynamic_rendering_enabled: true, rgba8_recipe_supported: true,
            limits: BorrowedLimits { target_width: 4, target_height: 4, texture_side: 1, buffer_bytes: 4096, descriptor_sets: 0 } };
        assert!(release_allowed(expected, expected, ReleaseAuthorization::Retired { generation: 5 }));
        assert!(!release_allowed(expected, expected, ReleaseAuthorization::Retired { generation: 6 }));
        let revoked = BorrowedDevice { generation: 6, ..expected };
        assert!(!release_allowed(expected, revoked, ReleaseAuthorization::Retired { generation: 5 }));
        assert!(!release_allowed(expected, revoked, ReleaseAuthorization::HandlesToReleaseAfterLoss { generation: 5 }));
        assert!(release_allowed(expected, expected, ReleaseAuthorization::HandlesToReleaseAfterLoss { generation: 5 }));
        assert!(!release_allowed(expected, BorrowedDevice { device: 9, ..revoked }, ReleaseAuthorization::HandlesToReleaseAfterLoss { generation: 5 }));
    }
}
