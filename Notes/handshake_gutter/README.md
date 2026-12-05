---
file_id: handshake-gutter-readme
file_kind: package-readme
updated_at: 2026-12-05
---

<topic id="package-manual">

# handshake_gutter

Existing egui editor-gutter adapter and breakpoint model extracted from Handshake. The renderer and root exports are unchanged. Breakpoint state and its four original tests now live unchanged in the dependency-free `handshake_gutter_core` package, consumed through the compatible legacy re-export. This package retains `egui = "0.33"` and pins canonical `handshake_text_mechanics` at Git revision `cd2acf846766b3af8ab36b2538369c269047ea28`, with default features disabled. It uses only the text buffer API. The view still owns egui colors and is not toolkit-free. Host consumers must use the same exact `TextBuffer` package identity.

## API and use

```rust
use handshake_gutter::breakpoints::{BreakpointAction, BreakpointSet};
use handshake_gutter::gutter::{Gutter, GutterConfig};

let mut breakpoints = BreakpointSet::new();
assert_eq!(breakpoints.toggle(4), BreakpointAction::Set);
assert!(breakpoints.contains(4));
let width = Gutter::width_for(100, 8.0, &GutterConfig::default());
assert!(width > 0.0);
```

`breakpoints` exposes `BreakpointSet`, `BreakpointAction` and `BreakpointEvent`. The set stores zero-based buffer lines; toggling returns `Set` or `Clear`, `iter` returns lines in ascending order, and `contains`, `len` and `is_empty` inspect state. `BreakpointEvent` carries file path, line and action. The host owns publication and debug-adapter integration; this package does not start a debugger or create a channel.

`gutter` exposes `Gutter`, `GutterConfig`, `GutterGeometry`, `GutterPaintRow`, `GutterMarker`, `GutterMarkerKind`, `DiagnosticSeverity` and `GutterResponse`. `Gutter::width_for` computes a strip width from line count, measured character width and enabled columns. `Gutter::render` accepts a live egui UI, strip rectangle, painted rows, canonical text buffer, diagnostic markers, breakpoint set, column configuration, geometry and fold-state lookup. It paints the gutter and returns optional fold/breakpoint line clicks. The host applies those clicks after rendering and owns the actual document/fold/breakpoint state.

The caller supplies the same folded/wrapped row order and geometry used by the editor body. Continuation fragments reserve row pitch without duplicate numbers, markers or interactions. `GutterPaintRow::first_fragment` builds an ordinary first-fragment row. `GutterConfig` enables line numbers, folds, diagnostics and breakpoints by default. Diagnostic colors use the highest severity on each line; hover messages retain marker order. Fold glyph selection checks the active egui font and falls back to ASCII. Helpers include `digit_count`, `fold_column_width`, `fold_triangle_glyph`, `diagnostic_tokens_for` and `breakpoint_color`.

`HsDiagnosticTokens` is exported at the crate root and in `gutter`. Its dark/light constructors currently return the same severity and breakpoint colors. Rendering resolves these tokens from the UI visual mode. This extraction preserves the existing token values, rendering, interaction ordering and public types.

## Errors, recovery and proof

These APIs have no `Result` error channel. Host code owns UI lifecycle, valid geometry, row alignment, document routing, persistence and recovery. Re-render from host state after layout changes. Breakpoint state can be cloned before changes and restored by the host. No filesystem writes, processes or native-editor dependency are introduced here.

The assigned proof owner must run standalone checks and the required GUI behavior
proof; retained helper tests alone do not prove rendered interaction or layout.
The existing adapter, colors and default column settings are unchanged. This update
does not add a toolkit-free view, remove egui, convert buffers or change Host pins.
Coordinate all Notes consumers and the direct text dependency during later Host
adoption. A different Git revision can produce a distinct `TextBuffer` type even if
the source bytes match. Required publication and independent canonical reread precede
that separate adoption; existing Host source remains its recovery point.

## Toolkit-independent breakpoint core

`handshake_gutter_core` is the dependency-free state package in `core/`. Import
`BreakpointSet`, `BreakpointAction` and `BreakpointEvent` from its crate root or
`breakpoints` module. It retains the same zero-based line keys, toggle results,
sorted iteration, cloning and event fields. The host owns document paths,
persistence and debug-adapter delivery. No rendering, channels or I/O occur here.

The existing `handshake_gutter::breakpoints` module re-exports these exact types.
The current egui `Gutter::render` therefore consumes the core state directly;
no conversion, duplicated state or new UI adapter is required. Existing public
paths, renderer signatures, colors and defaults remain available. If a host imports
both packages directly, pin both to this same published asset revision so their
core types have one Cargo identity. Direct core consumers resolve no text, color
or GUI toolkit dependency. Gutter's text pin
remains unchanged. The five-package snapshot at `3cf0d8f010bf` remains a separate
published adoption choice; this extraction receives its own revision.

Row, diagnostic and geometry APIs remain in the existing adapter for this pico.
In particular, the public diagnostic `dot_color` method still uses egui colors.
This core does not claim a Kumihimo view or change the separate KG-01 dependency.

From this asset directory, run the focused core and compatibility proofs:

```text
cargo check --locked --offline -p handshake_gutter_core
cargo test --locked --offline -p handshake_gutter_core
cargo tree --locked --offline -p handshake_gutter_core -e normal,build
cargo check --locked --offline --tests -p handshake_gutter -j 1
cargo test --locked --offline -p handshake_gutter --lib --test core_compatibility -j 1
```

The four original breakpoint cases run once in the core target. The legacy
compatibility target verifies identical exported types, while adapter tests retain
its width and diagnostic behavior. The renderer source and rendered-test source
are unchanged; their prior captured proof remains historical evidence, not a new
GPU or deployed Host result for this extraction.

## Owning checks and quiet rendered proof

From the Assets repository, run:

```text
cargo check --manifest-path Notes/handshake_gutter/Cargo.toml --locked --tests -j 1
cargo test --manifest-path Notes/handshake_gutter/Cargo.toml --locked --lib -j 1
cargo tree --manifest-path Notes/handshake_gutter/Cargo.toml --locked -e normal,build
```

The graph must resolve one text package at the exact revision above. The existing
egui view legitimately retains its color dependencies. The `gpu-proof` feature only
selects the owning `gutter_render` integration target; default CPU tests create no
adapter. `egui_kittest`, `image` and `serde_json` are dev dependencies, not a new view
package or runtime rendering backend.

The assigned evaluator reserves a compatible quiet GPU window and owns an external
monotonic deadline, original process/Job handles and natural retirement. With a fresh
absolute `GUTTER_ARTIFACT_DIR` outside the checkout, the owning rendered command is:

```text
cargo test --manifest-path Notes/handshake_gutter/Cargo.toml --locked --features gpu-proof --test gutter_render -j 1 -- --exact render_contract_gpu --nocapture --test-threads=1
```

Run this through that admitted supervisor, including inside the official isolated
publication candidate. It invokes public `Gutter::render` with live input, dwells on
the original diagnostic, separately clicks fold and breakpoint targets, and checks
continuation rows have no number, marker or click while preserving row pitch. It
captures and decodes `gutter-base.png`, `gutter-hover.png` and `gutter-actions.png`,
and records actual adapter information and observations in `gutter-result.json`.
The test starts its 60-second deadline before adapter creation. Adapter unavailability,
timeout, missing pixels or failed assertions are not a rendered pass. A report's
`CAPTURED` status describes evidence only; acceptance also requires actual test and
supervisor numeric success, complete natural retirement and checked releases.
Default adapter selection may use software rendering; report the actual adapter
without inferring hardware identity. No visible native window or forced device loss
is needed. This standalone proof does not accept a deployed Host or its x64 app gate.

</topic>
