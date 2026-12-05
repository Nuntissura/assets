# handshake_text_mechanics

Reusable text buffer, cursor, Unicode layout, formatting-edit and jump-history mechanics. The package owns one `TextBuffer` and `Cursor` implementation. Native application policy and rendering stay in the host.

## Public modules

- `buffer` and `cursor`: text storage, positions and selections.
- `line_ops`: line-edit transformations.
- `virtual_lines`, `text_intl`, `render_decorations` and `word_wrap`: viewport, Unicode and decoration calculations.
- `formatting`: UTF-16 formatting positions, ranges and edit application against the same buffer.
- `navigation` and `jump_history`: buffer positions and cross-file back/forward history using the same cursor type.

The host supplies LSP transport, capability checks, formatting menus, asynchronous requests, undo transactions, diagnostic gutter markers and GUI events. Formatting coordinates use UTF-16; the separate rename implementation's byte-column contract is not interchangeable.

## Paragraph-aware bidi layout

Use `text_intl::reorder_paragraphs(text)` for a multiline block. It returns every
`ReorderedParagraph` in logical paragraph order, including blank paragraphs and
an empty final paragraph after a separator. `logical_range` covers content;
`separator_range` covers its unchanged suffix. Both address the complete original
UTF-8 input in bytes. Each `line` contains separator-free visual text, its own base
direction, and visual-order runs whose logical ranges also address the complete
original input. They are not paragraph-relative or Unicode scalar offsets.

Paint each paragraph's `line.visual_text` using its base direction. Preserve the
original `text[paragraph.separator_range.clone()]` between paragraphs. Use global
run ranges for the host's caret and Find geometry, and keep the model in logical
order. A second paragraph's first byte must not be treated as byte zero.

Boundaries use the locked `unicode-bidi` paragraph classification. LF, CR, NEL and
U+2029 are paragraph separators; CRLF is retained as one suffix. U+2028 is bidi
whitespace within a paragraph and remains in the content/run mapping. Visual line
wrapping within a bidi paragraph stays a separate layout concern. The existing
`reorder_line` function and shaping limitations are unchanged; its input contract
remains one logical line rather than a multiline block.

The focused owning regression target is `cargo test --manifest-path
handshake_text_mechanics/Cargo.toml --locked -j 1 --test paragraph_bidi`. It covers
later-paragraph text and global ranges, mixed directions, separator/blank/trailing
paragraphs, complete byte coverage, and existing single-line behavior. The full
source-proof commands below remain required. These tests have not been executed
during source preparation; use the assigned proof owner's admitted tool/target.

## Model use

### Toolkit-free builds and color compatibility

Use `default-features = false` in a dependency declaration, or
`--no-default-features` with Cargo, for a build without `ecolor` or `emath`.
All text, Unicode, wrapping, bracket matching and indent geometry remain available.
`render_decorations::bracket_pair_color_indices(buffer, range, palette_len)` and
`bracket_pair_color_indices_in_segments(buffer, segments, palette_len)` return
original UTF-8 byte ranges and palette indices. The host maps those indices into
its own palette. Depth remains window-relative, continues across visible segments,
skips hidden bytes and wraps modulo the palette length. Zero length returns no entries.

The default-enabled `ecolor` feature retains the existing `bracket_pair_colors`
and `bracket_pair_colors_in_segments` paths, exact `Color32` signatures and behavior.
Both APIs use the same bracket walk as the index APIs. Enabling `ecolor` explicitly
also restores these helpers when defaults are disabled. No existing consumer needs
to change its default dependency declaration. Cargo unifies features, so every path
to this package must disable defaults to keep the resolved host graph toolkit-free.

The focused compatibility target is `toolkit_free_decorations`. Run it with defaults
and with `--no-default-features`. Also run the source-proof commands below in both
configurations, and inspect `cargo tree --manifest-path handshake_text_mechanics/Cargo.toml
--locked --no-default-features -e normal,build` to confirm that neither `ecolor` nor
`emath` is selected. The lockfile may still record optional packages.

Read `src/lib.rs` for exports and each module's public functions and owning tests before calling it. Create a `buffer::TextBuffer`, pass it to cursor or formatting operations, and retain returned errors. Keep file paths in jump entries so cross-file navigation restores the correct location. The crate performs no account, storage, network or process initialization.

From the containing Assets repository, the source-proof commands are:

```powershell
cargo check --manifest-path handshake_text_mechanics/Cargo.toml --locked --tests -j 1
cargo test --manifest-path handshake_text_mechanics/Cargo.toml --locked -j 1
```

Run these only through the assigned proof owner with the required gameplan and external artifact paths. Lock generation, compilation and tests have not been run during source assembly. Dependencies are `ropey`, `unicode-segmentation`, `unicode-linebreak` and `unicode-bidi`, plus optional `ecolor` without its own default features. The package's default `ecolor` feature preserves its color API; there is no egui, gutter or LSP runtime dependency.

## Compatibility and recovery

This extraction preserves the existing formatter's newline, CR, surrogate-position, overlapping-edit and error behavior, and the existing history behavior. It does not add overlap rejection or transactional rollback. Hosts must not reinterpret extraction as corrected coordinate semantics or an undo boundary.

On an edit error, let the host handle its existing recovery or undo policy; do not assume every failure leaves the buffer unchanged. On dependency or API mismatch, retain the previous host implementation and pin. Adopt this package only after independent source proof, canonical publication and an independent reread of the immutable revision. Source review alone does not establish host compilation or runtime acceptance.
