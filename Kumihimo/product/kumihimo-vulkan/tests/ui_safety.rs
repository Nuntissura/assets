use std::cell::Cell;
use kumihimo_ui::display::{DisplayList, IconId, ImageId, Prim};
use kumihimo_ui::geom::{Point, Rect, Rgba8, Scale};
use kumihimo_ui::paint::{IconMask, ImageRef, NoResources, Resources};
use kumihimo_ui::text::{BoxText, Text};
use kumihimo_ui::tokens::TextToken;
use kumihimo_vulkan::Refusal;
use kumihimo_vulkan::ui::{INSTANCE_BYTES, Recorder, UiLimits};

struct ChangingImage {
    calls: Cell<usize>,
    bytes: [u8; 4],
}
impl Resources for ChangingImage {
    fn icon(&mut self, _: IconId, _: u32) -> Option<IconMask> { None }
    fn image(&self, _: ImageId) -> Option<ImageRef<'_>> {
        let call = self.calls.get();
        self.calls.set(call + 1);
        let side = if call == 0 { 1 } else { 512 };
        Some(ImageRef { width: side, height: side, rgba: &self.bytes })
    }
}

#[test]
fn recording_owns_the_first_valid_image_across_repeated_uses_and_restarts() {
    let mut resources = ChangingImage { calls: Cell::new(0), bytes: [1, 2, 3, 255] };
    let mut text = Text::new(Box::new(BoxText));
    let glyphs = text.shape("A", TextToken::Body, 0).unwrap().glyphs;
    let image = ImageId(1);
    let list = DisplayList { items: vec![
        Prim::Image { rect: Rect::xywh(0.0, 0.0, 20.0, 20.0), image },
        Prim::Glyphs { origin: Point::new(20.0, 20.0), token: TextToken::Body, glyphs, color: Rgba8::new(255, 255, 255, 255) },
        Prim::Image { rect: Rect::xywh(30.0, 0.0, 20.0, 20.0), image },
    ] };
    let mut recorder = Recorder::new(UiLimits { glyph_min_side: 1, glyph_max_side: 64, ..UiLimits::default() });
    let plan = recorder.record((64, 32), &[&list], Scale::ONE, &mut text, &mut resources, false).unwrap();
    assert!(plan.stats.restarts > 0);
    assert_eq!(resources.calls.get(), 1, "the provider's later invalid dimensions are never used");
    let snapshot = plan.image_snapshots.get(&image).unwrap();
    assert_eq!((snapshot.width(), snapshot.height(), snapshot.rgba()), (1, 1, &[1, 2, 3, 255][..]));
    assert_eq!(plan.images, [image]);
    for instance in plan.passes.iter().flat_map(|p| &p.instances).filter(|i| i.kind == kumihimo_vulkan::ui::kind::IMAGE) {
        assert_eq!(&instance.colors[2..], &[1, 1]);
    }
    resources.bytes = [9, 8, 7, 0];
    assert_ne!(resources.bytes.as_slice(), snapshot.rgba());
    assert_eq!(snapshot.rgba(), &[1, 2, 3, 255], "the plan owns exact bytes, independent of provider mutation");
}

#[test]
fn malformed_first_image_never_enters_the_upload_plan() {
    let mut resources = ChangingImage { calls: Cell::new(1), bytes: [1, 2, 3, 255] };
    let list = DisplayList { items: vec![Prim::Image { rect: Rect::xywh(0.0, 0.0, 20.0, 20.0), image: ImageId(1) }] };
    let plan = Recorder::new(UiLimits::default()).record((32, 32), &[&list], Scale::ONE, &mut Text::new(Box::new(BoxText)), &mut resources, false).unwrap();
    assert_eq!(plan.stats.missing_resources, 1);
    assert!(plan.images.is_empty() && plan.image_snapshots.is_empty());
    assert!(plan.passes.iter().all(|p| p.instances.is_empty()));
}

#[test]
fn instance_caps_zero_128_exact_one_and_default_are_honored() {
    let list = DisplayList { items: vec![
        Prim::Rect { rect: Rect::xywh(0.0, 0.0, 4.0, 4.0), color: Rgba8::new(1, 2, 3, 255) },
        Prim::Rect { rect: Rect::xywh(4.0, 0.0, 4.0, 4.0), color: Rgba8::new(1, 2, 3, 255) },
    ] };
    for cap in [0, 128, INSTANCE_BYTES, UiLimits::default().instance_cap_bytes] {
        let result = Recorder::new(UiLimits { instance_cap_bytes: cap, ..UiLimits::default() }).record(
            (32, 32), &[&list], Scale::ONE, &mut Text::new(Box::new(BoxText)), &mut NoResources, false,
        );
        if cap < INSTANCE_BYTES {
            assert_eq!(result, Err(Refusal::OutOfMemory));
        } else {
            let plan = result.unwrap();
            assert_eq!(plan.passes.iter().map(|p| p.instances.len()).sum::<usize>(), 2);
            assert!(plan.passes.iter().all(|p| p.instances.len() * INSTANCE_BYTES <= cap));
            if cap == INSTANCE_BYTES { assert_eq!(plan.passes.len(), 2); }
        }
    }
}

struct LookupResources {
    calls: Cell<usize>,
    valid: ImageId,
}
impl Resources for LookupResources {
    fn icon(&mut self, _: IconId, _: u32) -> Option<IconMask> { None }
    fn image(&self, id: ImageId) -> Option<ImageRef<'_>> {
        self.calls.set(self.calls.get() + 1);
        if id == self.valid {
            Some(ImageRef { width: 1, height: 1, rgba: &[1, 2, 3, 255] })
        } else if id.0 % 2 == 0 {
            None
        } else {
            Some(ImageRef { width: 2, height: 1, rgba: &[1, 2, 3, 255, 1, 2, 3, 255] })
        }
    }
}

#[test]
fn failed_lookups_do_not_consume_the_successful_image_quota() {
    let valid = ImageId(1000);
    let mut resources = LookupResources { calls: Cell::new(0), valid };
    let rect = Rect::xywh(0.0, 0.0, 8.0, 8.0);
    let mut list = DisplayList { items: (0..256).map(|id| Prim::Image { rect, image: ImageId(id) }).collect() };
    list.push(Prim::Image { rect, image: valid });
    let plan = Recorder::new(UiLimits { max_image_side: 1, ..UiLimits::default() }).record(
        (32, 32), &[&list], Scale::ONE, &mut Text::new(Box::new(BoxText)), &mut resources, false,
    ).unwrap();
    assert_eq!((plan.stats.missing_resources, plan.stats.image_over_limit), (128, 128));
    assert_eq!(plan.images, [valid]);
    assert_eq!(plan.image_snapshots.len(), 1);
    assert_eq!(resources.calls.get(), 257);
}

#[test]
fn clipped_out_images_do_not_fetch_or_consume_lookup_or_draw_quotas() {
    let valid = ImageId(u32::MAX);
    let mut resources = LookupResources { calls: Cell::new(0), valid };
    let outside = Rect::xywh(50.0, 50.0, 8.0, 8.0);
    let mut list = DisplayList { items: (0..kumihimo_vulkan::ui::MAX_FRAME_IMAGE_LOOKUPS + 1)
        .map(|id| Prim::Image { rect: outside, image: ImageId(id as u32) }).collect() };
    list.push(Prim::Image { rect: Rect::xywh(0.0, 0.0, 8.0, 8.0), image: valid });
    let plan = Recorder::new(UiLimits::default()).record(
        (32, 32), &[&list], Scale::ONE, &mut Text::new(Box::new(BoxText)), &mut resources, false,
    ).unwrap();
    assert_eq!(resources.calls.get(), 1);
    assert_eq!(plan.images, [valid]);
}

#[test]
fn image_lookup_metadata_limit_is_explicit_and_refuses_the_whole_frame() {
    let bound = kumihimo_vulkan::ui::MAX_FRAME_IMAGE_LOOKUPS;
    let mut resources = LookupResources { calls: Cell::new(0), valid: ImageId(u32::MAX) };
    let mut list = DisplayList { items: (0..bound).map(|id| Prim::Image {
        rect: Rect::xywh(0.0, 0.0, 8.0, 8.0), image: ImageId(id as u32),
    }).collect() };
    let limits = UiLimits { max_image_side: 1, ..UiLimits::default() };
    let mut recorder = Recorder::new(limits);
    let mut text = Text::new(Box::new(BoxText));
    assert!(recorder.record((32, 32), &[&list], Scale::ONE, &mut text, &mut resources, false).is_ok());
    assert_eq!(resources.calls.get(), bound);
    list.push(Prim::Image { rect: Rect::xywh(0.0, 0.0, 8.0, 8.0), image: ImageId(u32::MAX) });
    assert_eq!(recorder.record((32, 32), &[&list], Scale::ONE, &mut text, &mut resources, false), Err(Refusal::UiResourceLimit));
    assert_eq!(resources.calls.get(), bound * 2, "the over-bound identity is refused before a provider call");
}

#[test]
fn a_missing_first_result_is_not_queried_again_later_in_the_frame() {
    struct MissingFirst(Cell<usize>);
    impl Resources for MissingFirst {
        fn icon(&mut self, _: IconId, _: u32) -> Option<IconMask> { None }
        fn image(&self, _: ImageId) -> Option<ImageRef<'_>> {
            let call = self.0.get();
            self.0.set(call + 1);
            (call != 0).then_some(ImageRef { width: 1, height: 1, rgba: &[1, 2, 3, 255] })
        }
    }
    let mut resources = MissingFirst(Cell::new(0));
    let image = Prim::Image { rect: Rect::xywh(0.0, 0.0, 8.0, 8.0), image: ImageId(1) };
    let list = DisplayList { items: vec![image.clone(), image] };
    let plan = Recorder::new(UiLimits::default()).record(
        (32, 32), &[&list], Scale::ONE, &mut Text::new(Box::new(BoxText)), &mut resources, false,
    ).unwrap();
    assert_eq!(resources.0.get(), 1);
    assert_eq!(plan.stats.missing_resources, 2);
    assert!(plan.images.is_empty());
}
