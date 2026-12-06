use kumihimo_vulkan::borrowed::{Bindings, BorrowError, BorrowedDevice, BorrowedLimits, BufferBinding, ImageBinding, ImageFormat, TextureBinding, validate_bindings};
use kumihimo_vulkan::prepare::{FrameCaps, PreparedFrame, prepare_plan};
use kumihimo_vulkan::ui::{Batch, Instance, PassPlan, Plan};

fn frame() -> PreparedFrame {
    let pass = PassPlan { glyph_side: 2, glyph_reset: true, icon_side: 2, icon_reset: true,
        instances: vec![Instance { quad: [0, 0, 1, 1], ..Instance::default() }],
        batches: vec![Batch { image: None, first: 0, count: 1 }], ..PassPlan::default() };
    prepare_plan((4, 4), &Plan { passes: vec![pass], ..Plan::default() }, FrameCaps::default()).unwrap()
}
fn context(frame: &PreparedFrame) -> (BorrowedDevice, Bindings) {
    let device = BorrowedDevice { get_instance_proc_addr: 1, instance: 2, physical_device: 3, device: 4, generation: 5,
        api_version: (1 << 22) | (3 << 12), dynamic_rendering_enabled: true, rgba8_recipe_supported: true,
        limits: BorrowedLimits { target_width: 100, target_height: 100, texture_side: 100, buffer_bytes: 4096, descriptor_sets: 100 } };
    let image = |handle, width, height| ImageBinding { image: handle, view: handle + 100, width, height, format: ImageFormat::Rgba8Unorm,
        generation: device.generation, device: device.device, sampled: true, transfer_destination: true, color_attachment: true };
    let buffer = |handle, bytes| BufferBinding { buffer: handle, bytes, generation: device.generation, device: device.device, vertex: true, transfer_source: true };
    let bindings = Bindings { target: image(10, 4, 4), upload: buffer(20, frame.upload_bytes().len()), instances: buffer(21, frame.instance_bytes().len()),
        textures: frame.textures().iter().enumerate().map(|(index, required)| TextureBinding { kind: required.kind, image: image(index as u64 + 30, required.width, required.height) }).collect() };
    (device, bindings)
}

#[test]
fn ordinary_binding_metadata_is_consistent_without_loading_any_vulkan_function() {
    let frame = frame();
    let (device, bindings) = context(&frame);
    assert_eq!(validate_bindings(device, &frame, &bindings), Ok(()));
}

#[test]
fn different_device_or_generation_cannot_use_the_same_resource_metadata() {
    let frame = frame();
    let (device, bindings) = context(&frame);
    for changed in [BorrowedDevice { device: 9, ..device }, BorrowedDevice { generation: 9, ..device }] {
        assert_eq!(validate_bindings(changed, &frame, &bindings), Err(BorrowError::Invalid("image")));
    }
    let mut bindings = bindings;
    bindings.instances.generation += 1;
    assert_eq!(validate_bindings(device, &frame, &bindings), Err(BorrowError::Invalid("buffer")));
}

#[test]
fn missing_aliased_and_wrong_order_texture_bindings_are_refused() {
    let frame = frame();
    let (device, original) = context(&frame);
    let mut bindings = original.clone();
    bindings.textures.pop();
    assert_eq!(validate_bindings(device, &frame, &bindings), Err(BorrowError::Invalid("texture_count")));
    let mut bindings = original.clone();
    bindings.textures[1].image.image = bindings.textures[0].image.image;
    assert_eq!(validate_bindings(device, &frame, &bindings), Err(BorrowError::Invalid("aliased_images")));
    let mut bindings = original.clone();
    bindings.textures[0].image.view = bindings.target.view;
    assert_eq!(validate_bindings(device, &frame, &bindings), Err(BorrowError::Invalid("aliased_images")));
    let mut bindings = original.clone();
    bindings.textures.swap(1, 2);
    assert_eq!(validate_bindings(device, &frame, &bindings), Err(BorrowError::Invalid("texture")));
    let mut bindings = original;
    bindings.instances.buffer = bindings.upload.buffer;
    assert_eq!(validate_bindings(device, &frame, &bindings), Err(BorrowError::Invalid("aliased_buffers")));
}

#[test]
fn insufficient_buffer_descriptor_and_device_capacities_are_refused() {
    let frame = frame();
    let (device, original) = context(&frame);
    let mut bindings = original.clone();
    bindings.upload.bytes -= 1;
    assert_eq!(validate_bindings(device, &frame, &bindings), Err(BorrowError::Invalid("buffer")));
    let mut bindings = original.clone();
    bindings.instances.bytes -= 1;
    assert_eq!(validate_bindings(device, &frame, &bindings), Err(BorrowError::Invalid("buffer")));
    let mut changed = device;
    changed.limits.descriptor_sets = 0;
    assert_eq!(validate_bindings(changed, &frame, &original), Err(BorrowError::Invalid("descriptor_capacity")));
    changed = device;
    changed.limits.texture_side = 1;
    assert_eq!(validate_bindings(changed, &frame, &original), Err(BorrowError::Invalid("texture")));
}

#[test]
fn zero_handles_format_extent_and_usage_mismatches_are_refused() {
    let frame = frame();
    let (device, original) = context(&frame);
    let mut changed = device;
    changed.get_instance_proc_addr = 0;
    assert_eq!(validate_bindings(changed, &frame, &original), Err(BorrowError::Invalid("device")));
    let mut bindings = original.clone();
    bindings.target.view = 0;
    assert_eq!(validate_bindings(device, &frame, &bindings), Err(BorrowError::Invalid("image")));
    let mut bindings = original.clone();
    bindings.textures[0].image.format = ImageFormat::Other(43);
    assert_eq!(validate_bindings(device, &frame, &bindings), Err(BorrowError::Invalid("image_format")));
    let mut bindings = original.clone();
    bindings.target.width = 3;
    assert_eq!(validate_bindings(device, &frame, &bindings), Err(BorrowError::Invalid("target")));
    let mut bindings = original.clone();
    bindings.textures[0].image.sampled = false;
    assert_eq!(validate_bindings(device, &frame, &bindings), Err(BorrowError::Invalid("texture")));
    let mut bindings = original;
    bindings.upload.transfer_source = false;
    assert_eq!(validate_bindings(device, &frame, &bindings), Err(BorrowError::Invalid("buffer")));
}
