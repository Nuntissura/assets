//! One shader/layout/rendering recipe shared by the legacy owner and the borrowed command-only pass.
use ash::vk;
use crate::{Refusal, owner::vk_refusal, ui::INSTANCE_BYTES};

pub(crate) const VS: &[u8] = include_bytes!("../shaders/ui.vs_main.spv");
pub(crate) const FS: &[u8] = include_bytes!("../shaders/ui.fs_main.spv");

pub(crate) fn set_layout(device: &ash::Device) -> Result<vk::DescriptorSetLayout, Refusal> {
    let binding = |index| vk::DescriptorSetLayoutBinding::default().binding(index)
        .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE).descriptor_count(1).stage_flags(vk::ShaderStageFlags::FRAGMENT);
    let bindings = [binding(0), binding(1), binding(2)];
    // SAFETY: the injected/legacy creation contract guarantees a live device supporting this recipe.
    unsafe { device.create_descriptor_set_layout(&vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings), None) }.map_err(vk_refusal)
}
pub(crate) fn layout(device: &ash::Device, set: vk::DescriptorSetLayout) -> Result<vk::PipelineLayout, Refusal> {
    let sets = [set];
    let constants = [vk::PushConstantRange::default().stage_flags(vk::ShaderStageFlags::VERTEX).offset(0).size(8)];
    // SAFETY: live device and set layout; both arrays outlive the call.
    unsafe { device.create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default().set_layouts(&sets).push_constant_ranges(&constants), None) }.map_err(vk_refusal)
}
fn shader(device: &ash::Device, bytes: &[u8]) -> Result<vk::ShaderModule, Refusal> {
    if bytes.len() % 4 != 0 || bytes.get(..4) != Some(&0x0723_0203u32.to_le_bytes()) {
        return Err(Refusal::InvalidBuffer);
    }
    let mut words = Vec::new();
    words.try_reserve_exact(bytes.len() / 4).map_err(|_| Refusal::OutOfMemory)?;
    for chunk in bytes.chunks_exact(4) { words.push(u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]])); }
    // SAFETY: checked-in SPIR-V, copied into aligned words. No shader compilation occurs here.
    unsafe { device.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&words), None) }.map_err(vk_refusal)
}
pub(crate) fn create(device: &ash::Device, layout: vk::PipelineLayout) -> Result<vk::Pipeline, Refusal> {
    let vs = shader(device, VS)?;
    let fs = match shader(device, FS) {
        Ok(fs) => fs,
        Err(error) => {
            // SAFETY: this module has never been submitted.
            unsafe { device.destroy_shader_module(vs, None) };
            return Err(error);
        }
    };
    let result = create_inner(device, layout, vs, fs);
    // SAFETY: modules are no longer needed after pipeline creation returns, including its error path.
    unsafe { device.destroy_shader_module(vs, None); device.destroy_shader_module(fs, None); }
    result
}
fn create_inner(device: &ash::Device, layout: vk::PipelineLayout, vs: vk::ShaderModule, fs: vk::ShaderModule) -> Result<vk::Pipeline, Refusal> {
    let stages = [
        vk::PipelineShaderStageCreateInfo::default().stage(vk::ShaderStageFlags::VERTEX).module(vs).name(c"vs_main"),
        vk::PipelineShaderStageCreateInfo::default().stage(vk::ShaderStageFlags::FRAGMENT).module(fs).name(c"fs_main"),
    ];
    let binding = [vk::VertexInputBindingDescription::default().binding(0).stride(INSTANCE_BYTES as u32).input_rate(vk::VertexInputRate::INSTANCE)];
    let attr = |location, format, offset| vk::VertexInputAttributeDescription::default().location(location).binding(0).format(format).offset(offset);
    let attrs = [
        attr(0, vk::Format::R32G32B32A32_SINT, 0), attr(1, vk::Format::R32G32_UINT, 16),
        attr(2, vk::Format::R32G32_SINT, 24), attr(3, vk::Format::R32G32B32A32_UINT, 32),
        attr(4, vk::Format::R32G32B32A32_SFLOAT, 48), attr(5, vk::Format::R32G32B32A32_SFLOAT, 64),
    ];
    let vertex = vk::PipelineVertexInputStateCreateInfo::default().vertex_binding_descriptions(&binding).vertex_attribute_descriptions(&attrs);
    let assembly = vk::PipelineInputAssemblyStateCreateInfo::default().topology(vk::PrimitiveTopology::TRIANGLE_STRIP);
    let viewport = vk::PipelineViewportStateCreateInfo::default().viewport_count(1).scissor_count(1);
    let raster = vk::PipelineRasterizationStateCreateInfo::default().polygon_mode(vk::PolygonMode::FILL)
        .cull_mode(vk::CullModeFlags::NONE).front_face(vk::FrontFace::COUNTER_CLOCKWISE).line_width(1.0);
    let multisample = vk::PipelineMultisampleStateCreateInfo::default().rasterization_samples(vk::SampleCountFlags::TYPE_1);
    let blend = [vk::PipelineColorBlendAttachmentState::default().blend_enable(true)
        .src_color_blend_factor(vk::BlendFactor::SRC_ALPHA).dst_color_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
        .color_blend_op(vk::BlendOp::ADD).src_alpha_blend_factor(vk::BlendFactor::ONE)
        .dst_alpha_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA).alpha_blend_op(vk::BlendOp::ADD)
        .color_write_mask(vk::ColorComponentFlags::RGBA)];
    let blending = vk::PipelineColorBlendStateCreateInfo::default().attachments(&blend);
    let dynamic = [vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR];
    let dynamic = vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&dynamic);
    let formats = [vk::Format::R8G8B8A8_UNORM];
    let mut rendering = vk::PipelineRenderingCreateInfo::default().color_attachment_formats(&formats);
    let info = vk::GraphicsPipelineCreateInfo::default().stages(&stages).vertex_input_state(&vertex)
        .input_assembly_state(&assembly).viewport_state(&viewport).rasterization_state(&raster)
        .multisample_state(&multisample).color_blend_state(&blending).dynamic_state(&dynamic).layout(layout).push_next(&mut rendering);
    // SAFETY: live authorized device, dynamicRendering enabled, exact immutable recipe and live layout/modules.
    match unsafe { device.create_graphics_pipelines(vk::PipelineCache::null(), &[info], None) } {
        Ok(pipelines) => match pipelines.first().copied() {
            Some(pipeline) => Ok(pipeline),
            None => Err(Refusal::InvalidBuffer),
        },
        Err((partial, error)) => {
            // SAFETY: partial outputs have never been used. A failed Vulkan call can still create handles.
            unsafe { for pipeline in partial { device.destroy_pipeline(pipeline, None); } }
            Err(vk_refusal(error))
        }
    }
}
