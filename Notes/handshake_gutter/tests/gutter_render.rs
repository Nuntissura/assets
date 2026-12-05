use egui::{pos2, vec2, Color32, Event, FontId, Modifiers, PointerButton, Pos2, Rect};
use egui_kittest::{kittest::Queryable, Harness};
use handshake_gutter::{
    breakpoints::BreakpointSet,
    gutter::{
        fold_column_width, DiagnosticSeverity, Gutter, GutterConfig, GutterGeometry, GutterMarker,
        GutterPaintRow,
    },
};
use handshake_text_mechanics::buffer::TextBuffer;
use image::RgbaImage;
use serde_json::json;
use std::{io::Write, path::Path, time::Instant};

const MESSAGE: &str = "original diagnostic: expected ';'";
const BACKGROUND: u8 = 24;
const HEIGHT: f32 = 30.0;

struct State {
    buffer: TextBuffer,
    markers: Vec<GutterMarker>,
    breakpoints: BreakpointSet,
    fold_open: bool,
    origin: Pos2,
    strip: Rect,
    char_width: f32,
    actions: Vec<(&'static str, usize)>,
}

impl State {
    fn new() -> Self {
        Self {
            buffer: TextBuffer::new("first\nsecond\nthird"),
            markers: vec![
                GutterMarker::diagnostic(0, DiagnosticSeverity::Error, MESSAGE),
                GutterMarker::diagnostic(2, DiagnosticSeverity::Error, "third-row marker"),
            ],
            breakpoints: BreakpointSet::new(),
            fold_open: true,
            origin: Pos2::ZERO,
            strip: Rect::NOTHING,
            char_width: 0.0,
            actions: Vec::new(),
        }
    }

    fn ui(ui: &mut egui::Ui, state: &mut Self) {
        state.origin = ui.cursor().min + vec2(8.0, 8.0);
        let font = FontId::monospace(16.0);
        state.char_width = ui.fonts_mut(|fonts| fonts.glyph_width(&font, '0'));
        let config = GutterConfig::default();
        state.strip = Rect::from_min_size(
            state.origin,
            vec2(
                Gutter::width_for(state.buffer.len_lines(), state.char_width, &config),
                3.0 * HEIGHT,
            ),
        );
        ui.allocate_space(vec2(310.0, 110.0));
        ui.painter()
            .rect_filled(state.strip, 0.0, Color32::from_gray(BACKGROUND));
        for (row, label) in ["first", "continued fragment", "third"].iter().enumerate() {
            ui.painter().text(
                pos2(
                    state.strip.right() + 12.0,
                    state.origin.y + (row as f32 + 0.5) * HEIGHT,
                ),
                egui::Align2::LEFT_CENTER,
                label,
                font.clone(),
                Color32::LIGHT_GRAY,
            );
        }
        let rows = [
            GutterPaintRow::first_fragment(0),
            GutterPaintRow {
                line: 0,
                is_first_fragment: false,
            },
            GutterPaintRow::first_fragment(2),
        ];
        let open = state.fold_open;
        let response = Gutter::render(
            ui,
            state.strip,
            &rows,
            &state.buffer,
            &state.markers,
            &state.breakpoints,
            &config,
            GutterGeometry {
                origin: state.origin,
                line_height: HEIGHT,
                char_width: state.char_width,
                font_size: 16.0,
            },
            &|line| (line == 0).then_some(open),
        );
        if let Some(line) = response.fold_toggled {
            state.fold_open = !state.fold_open;
            state.actions.push(("fold", line));
        }
        if let Some(line) = response.breakpoint_toggled {
            state.breakpoints.toggle(line);
            state.actions.push(("breakpoint", line));
        }
    }
}

fn click(harness: &mut Harness<'_, State>, position: Pos2) {
    harness.event(Event::PointerMoved(position));
    harness.run_steps(1);
    for pressed in [true, false] {
        harness.event(Event::PointerButton {
            pos: position,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::default(),
        });
        harness.run_steps(1);
    }
    harness.run_steps(2);
}

fn save(image: &RgbaImage, directory: &Path, name: &str) {
    assert!(image.width() > 0 && image.height() > 0);
    let path = directory.join(name);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .expect("fresh PNG name required");
    image
        .write_to(&mut file, image::ImageFormat::Png)
        .expect("actual offscreen PNG save");
    file.sync_all().expect("actual PNG sync");
    drop(file);
    let decoded = image::open(path).expect("actual PNG decode").to_rgba8();
    assert_eq!(decoded.dimensions(), image.dimensions());
    assert_eq!(decoded.as_raw(), image.as_raw());
}

fn row_pixels(image: &RgbaImage, rect: Rect, row: usize, ppp: f32) -> (usize, usize, usize) {
    let x0 = (rect.left() * ppp).ceil() as u32;
    let x1 = (rect.right() * ppp).floor() as u32;
    let y0 = ((rect.top() + row as f32 * HEIGHT + 1.0) * ppp).ceil() as u32;
    let y1 = ((rect.top() + (row + 1) as f32 * HEIGHT - 1.0) * ppp).floor() as u32;
    let mut red = 0;
    let mut gray = 0;
    let mut painted = 0;
    for y in y0..y1.min(image.height()) {
        for x in x0..x1.min(image.width()) {
            let [r, g, b, _] = image.get_pixel(x, y).0;
            red += usize::from(r > 170 && g < 110 && b < 110);
            gray += usize::from(r > 70 && r.abs_diff(g) < 12 && g.abs_diff(b) < 12);
            painted += usize::from(
                r.abs_diff(BACKGROUND) > 2
                    || g.abs_diff(BACKGROUND) > 2
                    || b.abs_diff(BACKGROUND) > 2,
            );
        }
    }
    (red, gray, painted)
}

#[test]
fn render_contract_gpu() {
    let directory = std::path::PathBuf::from(
        std::env::var_os("GUTTER_ARTIFACT_DIR").expect("owning external artifact directory"),
    );
    assert!(directory.is_absolute() && directory.is_dir());
    let started = Instant::now();
    let render_state = match std::panic::catch_unwind(|| {
        egui_kittest::wgpu::create_render_state(egui_kittest::wgpu::default_wgpu_setup())
    }) {
        Ok(state) => state,
        Err(_) => {
            std::fs::write(
                directory.join("gutter-result.json"),
                json!({
                    "schema": "gutter.gpu_result@1", "status": "DEFERRED",
                    "reason": "offscreen adapter initialization failed",
                })
                .to_string(),
            )
            .unwrap();
            panic!("DEFERRED: no offscreen adapter");
        }
    };
    let adapter = render_state.adapter.get_info();
    let renderer = egui_kittest::wgpu::WgpuTestRenderer::from_render_state(render_state);
    let mut harness = Harness::builder()
        .with_size(vec2(340.0, 170.0))
        .with_step_dt(0.1)
        .renderer(renderer)
        .build_ui_state(State::ui, State::new());
    harness.ctx.set_visuals(egui::Visuals::dark());
    harness.run_steps(3);
    let image = harness.render().expect("actual offscreen base pixels");
    let strip = harness.state().strip;
    let counts: Vec<_> = (0..3)
        .map(|row| row_pixels(&image, strip, row, harness.ctx.pixels_per_point()))
        .collect();
    assert!(
        counts[0].0 > 0 && counts[0].1 > 0,
        "first row marker and number"
    );
    assert_eq!(
        counts[1],
        (0, 0, 0),
        "continuation paints no marker or number"
    );
    assert!(
        counts[2].0 > 0 && counts[2].1 > 0,
        "next first fragment retains row pitch"
    );
    save(&image, &directory, "gutter-base.png");

    let origin = harness.state().origin;
    harness.event(Event::PointerMoved(pos2(
        strip.right() - 7.0,
        origin.y + HEIGHT * 0.5,
    )));
    harness.run_steps(12);
    let expected = format!("error: {MESSAGE}");
    let tooltip_node = harness.get_by_label(&expected);
    let tooltip_debug = format!("{tooltip_node:?}");
    let image = harness.render().expect("actual offscreen tooltip pixels");
    save(&image, &directory, "gutter-hover.png");

    let breakpoint = pos2(origin.x + 4.0 + 8.0, origin.y + HEIGHT * 0.5);
    let fold = pos2(
        origin.x + 4.0 + 16.0 + fold_column_width(harness.state().char_width) * 0.5,
        origin.y + HEIGHT * 0.5,
    );
    harness.state_mut().actions.clear();
    click(&mut harness, fold);
    assert_eq!(harness.state().actions, vec![("fold", 0)]);
    assert!(!harness.state().fold_open);
    harness.state_mut().actions.clear();
    click(&mut harness, breakpoint);
    assert_eq!(harness.state().actions, vec![("breakpoint", 0)]);
    assert!(harness.state().breakpoints.contains(0));
    harness.state_mut().actions.clear();
    click(&mut harness, breakpoint + vec2(0.0, HEIGHT));
    click(&mut harness, fold + vec2(0.0, HEIGHT));
    assert!(
        harness.state().actions.is_empty(),
        "continuation has neither click target"
    );
    assert!(!harness.state().fold_open && harness.state().breakpoints.contains(0));
    harness.remove_cursor();
    harness.run_steps(3);
    let image = harness.render().expect("actual offscreen action pixels");
    save(&image, &directory, "gutter-actions.png");
    assert!(
        started.elapsed().as_secs_f64() < 60.0,
        "DEFERRED: GPU proof exceeded deadline"
    );
    let report = json!({
        "schema": "gutter.gpu_result@1", "status": "CAPTURED",
        "assertions": {"real_gutter_render": true, "png_pixels": true,
            "diagnostic_hover": true, "fold_click": true, "breakpoint_click": true,
            "continuation_excluded": true, "deadline_observed": true},
        "adapter": {"name": adapter.name, "vendor": adapter.vendor, "device": adapter.device,
            "device_type": format!("{:?}", adapter.device_type),
            "backend": format!("{:?}", adapter.backend), "driver": adapter.driver,
            "driver_info": adapter.driver_info},
        "pixel_counts_red_gray_painted": counts, "tooltip_exact_label": expected,
        "tooltip_node": tooltip_debug, "fold_click_line": 0, "breakpoint_click_line": 0,
        "continuation_clicks": harness.state().actions, "elapsed_seconds": started.elapsed().as_secs_f64(),
        "pngs": ["gutter-base.png", "gutter-hover.png", "gutter-actions.png"],
        "terminal_authority": "NATIVE_EXIT_AND_SUPERVISOR_JOIN_REQUIRED",
    });
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(directory.join("gutter-result.json"))
        .unwrap();
    file.write_all(&serde_json::to_vec_pretty(&report).unwrap())
        .unwrap();
    file.sync_all().unwrap();
    drop(file);
    assert!(
        started.elapsed().as_secs_f64() < 60.0,
        "DEFERRED: final GPU evidence exceeded deadline"
    );
}
