use kumihimo_ui::display::{DisplayList, Prim};
use kumihimo_ui::emit::emit;
use kumihimo_ui::geom::{Point, Rect, Rgba8, Scale};
use kumihimo_ui::text::{BoxText, GlyphKey, GlyphMask, ShapedLine, Text, TextError, TextPort};
use kumihimo_ui::tokens::{ColorToken, StyleKind, TextStyle, TextToken, Theme};
use kumihimo_ui::tree::{Action, Align, Builder, Interaction, Node, Paint, Panel, Role, Size};

fn rebuild_button(panel: &mut Panel, rev: u64, ui: &Interaction, direct: bool, ancestor: bool) {
    panel.update(rev, ui, Rect::xywh(0.0, 0.0, 120.0, 60.0), Scale::ONE, Theme::Dark, &mut Text::new(Box::new(BoxText)), |b| {
        b.begin(Node::new("studio.test.group", Role::Group).size(Size::Fill, Size::Fill).flags(|f| f.disabled = ancestor));
        b.leaf(Node::new("studio.test.button", Role::Button).actions(&[Action::Click]).size(Size::Fixed(40.0), Size::Fixed(24.0)).flags(|f| f.disabled = direct));
        b.end();
    }).unwrap();
}

fn release_after_disable(direct: bool, ancestor: bool) {
    let mut panel = Panel::default();
    let mut ui = Interaction::default();
    rebuild_button(&mut panel, 1, &ui, false, false);
    let bounds = panel.tree().get(panel.tree().find("studio.test.button").unwrap()).bounds;
    let point = Point::new(bounds.x0 + 1.0, bounds.y0 + 1.0);
    assert!(ui.pointer_down(panel.tree(), point));
    rebuild_button(&mut panel, 2, &ui, direct, ancestor);
    assert_eq!(ui.pointer_up(panel.tree(), point), None);
    assert_eq!(ui.pressed, None);
}

#[test]
fn release_refuses_a_control_disabled_by_rebuild() {
    release_after_disable(true, false);
}

#[test]
fn release_refuses_a_control_whose_ancestor_was_disabled_by_rebuild() {
    release_after_disable(false, true);
}

fn focused_list(bounds: Rect, pane: Rect) -> DisplayList {
    let mut ui = Interaction::default();
    ui.focused = Some("studio.test.button".into());
    ui.focus_visible = true;
    let mut b = Builder::new(Node::new("", Role::Group), &ui);
    let clip = b.begin(Node::new("studio.test.pane", Role::Group).flags(|f| f.clip = true));
    let button = b.leaf(Node::new("studio.test.button", Role::Button).actions(&[Action::Click]).paint(Paint::Surface { kind: StyleKind::Control, radius: 3.0 }));
    b.end();
    // A later fill must not cover the globally ordered ring.
    b.leaf(Node::deco().paint(Paint::Fill(ColorToken::SurfacePanel)));
    let mut tree = b.finish().unwrap();
    let root = tree.root();
    tree.get_mut(root).bounds = Rect::xywh(0.0, 0.0, 100.0, 100.0);
    tree.get_mut(clip).bounds = pane;
    tree.get_mut(button).bounds = bounds;
    emit(&tree, &ui, Theme::Dark, &mut Text::new(Box::new(BoxText)))
}

fn focus_rects(list: &DisplayList) -> Vec<Rect> {
    let ring = ColorToken::FocusRing.resolve(Theme::Dark);
    let halo = ColorToken::FocusHalo.resolve(Theme::Dark);
    list.items.iter().filter_map(|p| match p {
        Prim::RRect { rect, fill, border: Some(border), .. } if *fill == Rgba8::TRANSPARENT && (border.color == ring || border.color == halo) => Some(*rect),
        _ => None,
    }).collect()
}

#[test]
fn pane_edge_and_partially_clipped_focus_rings_inset_without_scissors() {
    let pane = Rect::new(10.0, 10.0, 80.0, 80.0);
    for bounds in [Rect::new(10.0, 20.0, 40.0, 44.0), Rect::new(0.0, 20.0, 40.0, 44.0)] {
        let list = focused_list(bounds, pane);
        assert_eq!(focus_rects(&list), [bounds.intersect(&pane)]);
        assert!(matches!(list.items.last(), Some(Prim::RRect { border: Some(_), .. })));
        let last_pop = list.items.iter().rposition(|p| matches!(p, Prim::PopScissor)).unwrap();
        assert!(last_pop < list.items.len() - 1, "ring stays after the pane scissor and later fills");
    }
}

#[test]
fn fully_clipped_stale_focus_emits_no_ring_or_halo() {
    let list = focused_list(Rect::new(0.0, 20.0, 9.0, 44.0), Rect::new(10.0, 10.0, 80.0, 80.0));
    assert!(focus_rects(&list).is_empty());
}

#[test]
fn focus_away_from_pane_edges_keeps_the_outside_ring_and_halo() {
    let bounds = Rect::new(20.0, 20.0, 50.0, 44.0);
    let list = focused_list(bounds, Rect::new(10.0, 10.0, 80.0, 80.0));
    let rects = focus_rects(&list);
    assert_eq!(rects, [Rect::new(16.0, 16.0, 54.0, 48.0), Rect::new(17.0, 17.0, 53.0, 47.0)]);
}

struct RefusingText(TextError);
impl TextPort for RefusingText {
    fn shape(&mut self, _: &str, _: &TextStyle) -> Result<ShapedLine, TextError> {
        Err(self.0)
    }
    fn rasterize(&mut self, _: GlyphKey) -> Result<GlyphMask, TextError> {
        panic!("a shaping refusal must not invent glyphs to rasterize")
    }
}

#[test]
fn panel_layout_and_emission_expose_typed_shaping_refusals() {
    for error in [TextError::NoFace, TextError::OverLimit] {
        let mut text = Text::new(Box::new(RefusingText(error)));
        let mut panel = Panel::default();
        panel.update(1, &Interaction::default(), Rect::xywh(0.0, 0.0, 100.0, 40.0), Scale::ONE, Theme::Dark, &mut text, |b| {
            b.leaf(Node::deco().paint(Paint::Label { text: "Missing label".into(), token: TextToken::Body, weight: 0, color: None, align: Align::Start, ellipsis: false }));
        }).unwrap();
        let diagnostics = text.shape_diagnostics();
        assert_eq!(diagnostics.refusals, 2, "layout and emission each report the refusal");
        assert_eq!(diagnostics.last_refusal, Some(error));
        assert!(!panel.display_list().items.iter().any(|p| matches!(p, Prim::Glyphs { .. })));
        assert_eq!(text.stats().mask_misses, 0);
    }
}

struct RefusingEllipsis;
impl TextPort for RefusingEllipsis {
    fn shape(&mut self, text: &str, style: &TextStyle) -> Result<ShapedLine, TextError> {
        if text.contains('\u{2026}') { Err(TextError::OverLimit) } else { BoxText.shape(text, style) }
    }
    fn rasterize(&mut self, key: GlyphKey) -> Result<GlyphMask, TextError> {
        BoxText.rasterize(key)
    }
}

#[test]
fn uncached_ellipsis_refusals_share_diagnostics_and_successful_cache_hits_do_not() {
    let mut text = Text::new(Box::new(RefusingEllipsis));
    text.shape("Long label", TextToken::Body, 0).unwrap();
    text.shape("Long label", TextToken::Body, 0).unwrap();
    assert_eq!(text.shape_diagnostics().refusals, 0);
    text.ellipsize("Long label", TextToken::Body, 0, 1.0);
    assert!(text.shape_diagnostics().refusals > 0);
    assert_eq!(text.shape_diagnostics().last_refusal, Some(TextError::OverLimit));
    assert_eq!(text.shape(&"x".repeat(kumihimo_ui::text::MAX_LABEL_BYTES + 1), TextToken::Body, 0), Err(TextError::OverLimit));
    assert_eq!(text.shape_diagnostics().last_refusal, Some(TextError::OverLimit));
}
