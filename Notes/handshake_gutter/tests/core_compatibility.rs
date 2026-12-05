use handshake_gutter::breakpoints::{BreakpointAction, BreakpointEvent, BreakpointSet};

#[test]
fn legacy_exports_are_the_core_types_consumed_by_the_renderer() {
    let mut model = handshake_gutter_core::BreakpointSet::new();
    let action: BreakpointAction = model.toggle(7);
    let legacy: &BreakpointSet = &model;
    assert!(legacy.contains(7));
    let event: handshake_gutter_core::BreakpointEvent = BreakpointEvent {
        file_path: "src/main.rs".to_owned(),
        line: 7,
        action,
    };
    assert_eq!(event.action, handshake_gutter_core::BreakpointAction::Set);
    let context = egui::Context::default();
    let buffer = handshake_text_mechanics::buffer::TextBuffer::new("line");
    let _ = context.run(egui::RawInput::default(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            let response = handshake_gutter::gutter::Gutter::render(
                ui,
                egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(80.0, 24.0)),
                &[handshake_gutter::gutter::GutterPaintRow::first_fragment(0)],
                &buffer,
                &[],
                legacy,
                &handshake_gutter::gutter::GutterConfig::default(),
                handshake_gutter::gutter::GutterGeometry {
                    origin: egui::pos2(0.0, 0.0),
                    line_height: 24.0,
                    char_width: 8.0,
                    font_size: 16.0,
                },
                &|_| None,
            );
            assert_eq!(response, handshake_gutter::gutter::GutterResponse::default());
        });
    });
}
