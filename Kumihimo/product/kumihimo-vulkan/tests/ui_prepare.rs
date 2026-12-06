use kumihimo_ui::display::{DisplayList, IconId, ImageId, Prim};
use kumihimo_ui::geom::{Rect, Scale};
use kumihimo_ui::paint::{IconMask, ImageRef, Resources};
use kumihimo_ui::text::{BoxText, Text};
use kumihimo_vulkan::prepare::{FrameCaps, PrepareError, PreparedFrame, TextureKind, prepare_frame, prepare_plan};
use kumihimo_vulkan::ui::{Batch, Instance, PassPlan, Plan, UiLimits, Upload};
use kumihimo_vulkan::Refusal;

fn pass() -> PassPlan {
    PassPlan { glyph_side: 2, glyph_reset: true, icon_side: 2, icon_reset: true, ..PassPlan::default() }
}
fn upload(bytes: &[u8], x: u32) -> Upload {
    Upload { x, y: 0, w: 1, h: 1, bytes: bytes.to_vec() }
}
fn plan(passes: Vec<PassPlan>) -> Plan { Plan { passes, ..Plan::default() } }
fn pixels(frame: &PreparedFrame, kind: TextureKind) -> &[u8] {
    let texture = frame.textures().iter().find(|texture| texture.kind == kind).unwrap();
    &frame.upload_bytes()[texture.upload.offset..texture.upload.offset + texture.upload.len]
}
fn flat_plan() -> Plan {
    let mut p = pass();
    p.instances.push(Instance { quad: [0, 0, 1, 1], ..Instance::default() });
    p.batches.push(Batch { image: None, first: 0, count: 1 });
    plan(vec![p])
}

#[test]
fn later_page_reset_and_cumulative_updates_preserve_earlier_versions() {
    let mut first = pass();
    first.glyph_uploads.push(upload(&[11], 0));
    first.icon_uploads.push(upload(&[12, 13], 0));
    let mut cumulative = pass();
    cumulative.glyph_reset = false;
    cumulative.icon_reset = false;
    cumulative.glyph_uploads.push(upload(&[22], 1));
    cumulative.icon_uploads.push(upload(&[23, 24], 1));
    let mut reset = pass();
    reset.glyph_uploads.push(upload(&[99], 0));
    reset.icon_uploads.push(upload(&[98, 97], 0));
    let frame = prepare_plan((4, 4), &plan(vec![first, cumulative, reset]), FrameCaps::default()).unwrap();
    assert_eq!(&pixels(&frame, TextureKind::GlyphPage { pass: 0 })[..8], &[11, 0, 0, 255, 0, 0, 0, 0]);
    assert_eq!(&pixels(&frame, TextureKind::GlyphPage { pass: 1 })[..8], &[11, 0, 0, 255, 22, 0, 0, 255]);
    assert_eq!(&pixels(&frame, TextureKind::GlyphPage { pass: 2 })[..8], &[99, 0, 0, 255, 0, 0, 0, 0]);
    assert_eq!(&pixels(&frame, TextureKind::IconPage { pass: 0 })[..8], &[12, 13, 0, 255, 0, 0, 0, 0]);
    assert_eq!(&pixels(&frame, TextureKind::IconPage { pass: 1 })[..8], &[12, 13, 0, 255, 23, 24, 0, 255]);
    assert_eq!(&pixels(&frame, TextureKind::IconPage { pass: 2 })[..8], &[98, 97, 0, 255, 0, 0, 0, 0]);
    for (index, texture) in frame.textures().iter().enumerate() {
        assert_eq!(texture.upload.offset % 4, 0);
        if index > 0 {
            let previous = frame.textures()[index - 1].upload;
            assert!(texture.upload.offset >= previous.offset + previous.len);
        }
    }
}

struct Image([u8; 4]);
impl Resources for Image {
    fn icon(&mut self, _: IconId, _: u32) -> Option<IconMask> { None }
    fn image(&self, _: ImageId) -> Option<ImageRef<'_>> { Some(ImageRef { width: 1, height: 1, rgba: &self.0 }) }
}

#[test]
fn prepared_image_and_instance_bytes_are_owned_after_provider_and_text_change() {
    let id = ImageId(5);
    let list = DisplayList { items: vec![Prim::Image { rect: Rect::xywh(0.0, 0.0, 2.0, 2.0), image: id }] };
    let mut source = Image([1, 2, 3, 255]);
    let mut text = Text::new(Box::new(BoxText));
    let limits = UiLimits { glyph_min_side: 2, glyph_max_side: 2, icon_min_side: 2, icon_max_side: 2, ..UiLimits::default() };
    let frame = prepare_frame((4, 4), &[&list], Scale::ONE, &mut text, &mut source, limits, FrameCaps::default(), true).unwrap();
    source.0 = [9, 8, 7, 0];
    assert_ne!(source.0.as_slice(), pixels(&frame, TextureKind::Image(id)));
    text.set_coverage_gamma(2.0);
    assert_eq!(pixels(&frame, TextureKind::Image(id)), &[1, 2, 3, 255]);
    assert_eq!(frame.instance_bytes().len(), kumihimo_vulkan::ui::INSTANCE_BYTES);
    assert_eq!(&frame.instance_bytes()[16..20], &kumihimo_vulkan::ui::kind::IMAGE.to_le_bytes());
    assert_eq!(frame.passes()[0].instances().offset % 16, 0);
    let draw = frame.passes()[0].draws()[0];
    let descriptor = frame.descriptors()[draw.descriptor];
    assert_eq!(frame.textures()[descriptor.textures[2]].kind, TextureKind::Image(id));
    assert_eq!((draw.first_instance, draw.instance_count), (0, 1));
    assert_eq!(frame.stats().prims, 1);
    assert_eq!(frame.trace().len(), 1);
}

#[test]
fn whole_frame_caps_cover_bytes_versions_metadata_and_scratch() {
    let source = flat_plan();
    for (caps, expected) in [
        (FrameCaps { max_passes: 0, ..FrameCaps::default() }, "passes"),
        (FrameCaps { max_textures: 0, ..FrameCaps::default() }, "textures"),
        (FrameCaps { max_upload_bytes: 0, ..FrameCaps::default() }, "upload_bytes"),
        (FrameCaps { max_instance_bytes: 0, ..FrameCaps::default() }, "instance_bytes"),
        (FrameCaps { max_page_bytes: 0, ..FrameCaps::default() }, "page_bytes"),
        (FrameCaps { max_scratch_bytes: 0, ..FrameCaps::default() }, "scratch_bytes"),
        (FrameCaps { max_draws: 0, ..FrameCaps::default() }, "draws"),
        (FrameCaps { max_descriptors: 0, ..FrameCaps::default() }, "descriptors"),
        (FrameCaps { max_retained_bytes: 0, ..FrameCaps::default() }, "retained_bytes"),
    ] {
        assert_eq!(prepare_plan((4, 4), &source, caps), Err(PrepareError::FrameCap(expected)));
    }
    let two_passes = plan(vec![pass(), pass()]);
    assert_eq!(prepare_plan((4, 4), &two_passes, FrameCaps { max_page_bytes: 32, ..FrameCaps::default() }), Err(PrepareError::FrameCap("page_bytes")), "per-pass fit is not whole-frame fit");
}

#[test]
fn bad_upload_rectangles_lengths_and_incomplete_pages_are_refused() {
    let mut p = pass();
    p.glyph_uploads.push(Upload { x: u32::MAX, y: 0, w: 2, h: 1, bytes: vec![1, 2] });
    assert_eq!(prepare_plan((4, 4), &plan(vec![p]), FrameCaps::default()), Err(PrepareError::InvalidPlan("upload_rectangle")));
    let mut p = pass();
    p.icon_uploads.push(upload(&[1], 0));
    assert_eq!(prepare_plan((4, 4), &plan(vec![p]), FrameCaps::default()), Err(PrepareError::InvalidPlan("upload_length")));
    let mut p = pass();
    p.glyph_reset = false;
    assert_eq!(prepare_plan((4, 4), &plan(vec![p]), FrameCaps::default()), Err(PrepareError::InvalidPlan("incomplete_page")));
}

#[test]
fn incomplete_batches_and_image_bindings_are_refused() {
    let mut p = flat_plan();
    p.passes[0].batches[0].first = 1;
    assert_eq!(prepare_plan((4, 4), &p, FrameCaps::default()), Err(PrepareError::InvalidPlan("batch_range")));
    let mut p = flat_plan();
    p.passes[0].batches.clear();
    assert_eq!(prepare_plan((4, 4), &p, FrameCaps::default()), Err(PrepareError::InvalidPlan("unbatched_instances")));
    let mut p = flat_plan();
    p.passes[0].instances[0].kind = kumihimo_vulkan::ui::kind::IMAGE;
    assert_eq!(prepare_plan((4, 4), &p, FrameCaps::default()), Err(PrepareError::InvalidPlan("unbound_image")));
    let mut p = flat_plan();
    p.images.push(ImageId(1));
    assert_eq!(prepare_plan((4, 4), &p, FrameCaps::default()), Err(PrepareError::InvalidPlan("image_membership")));
}

#[test]
fn aggregate_size_overflow_is_refused_before_allocating_pages() {
    let mut p = pass();
    p.glyph_side = i32::MAX as u32;
    p.icon_side = i32::MAX as u32;
    let caps = FrameCaps { max_texture_side: u32::MAX, max_page_bytes: usize::MAX, max_scratch_bytes: usize::MAX, max_upload_bytes: usize::MAX, max_retained_bytes: usize::MAX, ..FrameCaps::default() };
    assert_eq!(prepare_plan((4, 4), &plan(vec![p]), caps), Err(PrepareError::InvalidPlan("size_overflow")));
}

#[test]
fn recorder_refusal_is_preserved_as_a_typed_preparation_error() {
    let mut text = Text::new(Box::new(BoxText));
    let mut source = Image([1, 2, 3, 255]);
    assert_eq!(prepare_frame((4, 4), &[], Scale::ONE, &mut text, &mut source, UiLimits { instance_cap_bytes: 0, ..UiLimits::default() }, FrameCaps::default(), false), Err(PrepareError::Record(Refusal::OutOfMemory)));
}
