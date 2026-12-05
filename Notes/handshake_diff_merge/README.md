---
file_id: handshake-diff-merge-readme
file_kind: package-readme
updated_at: 2026-12-05
---

<topic id="package-manual">

# handshake_diff_merge

Reusable line diff and base-aligned three-way text merge extracted from the existing Handshake package. The Rust source and its 13 inline tests are unchanged. The package pins canonical `handshake_text_mechanics` at Git revision `cd2acf846766b3af8ab36b2538369c269047ea28`, with default features disabled; callers passing `TextBuffer` must use that exact package identity.

## API and use

```rust
use handshake_diff_merge::{DiffEngine, MergeChoice, MergeEngine};
use handshake_text_mechanics::buffer::TextBuffer;

let base = TextBuffer::new("first\nold\nlast");
let local = TextBuffer::new("first\nlocal\nlast");
let remote = TextBuffer::new("first\nremote\nlast");
let diff = DiffEngine::diff(&base, &local);
let mut plan = MergeEngine::three_way(&base, &local, &remote);
for block in &mut plan {
    block.chosen = Some(MergeChoice::Local);
}
let merged = MergeEngine::apply(&base, &local, &remote, &plan);
assert_eq!(merged.to_string(), local.to_string());
assert!(!diff.is_empty());
```

`DiffEngine::diff` accepts two buffers. `diff_text` accepts two strings. Both return ordered `DiffBlock` values with half-open line ranges and `DiffStatus::{Equal, Added, Removed, Modified}`. `diff_json_blocks` compares JSON arrays by index and returns block-index ranges; it does not perform format-aware alignment.

`MergeEngine::three_way` accepts base, local and remote buffers and returns changed `MergeBlock` values. Unchanged lines produce no block. Blocks carry base/local/remote ranges, `MergeStatus::{LocalOnly, RemoteOnly, BothSame, Conflict}`, and an optional `MergeChoice::{Local, Remote, Both}`. `apply` returns a new buffer. An unresolved choice preserves both sides, local first. Merge output joins logical lines with LF and does not preserve original line endings or a terminal newline.

## Boundaries and recovery

These APIs return values directly, with no `Result` error channel, storage, processes or GUI dependency. The caller owns input selection, conflict decisions, persistence and undo. Keep the original buffers to recover or recompute a merge plan; applying a plan does not mutate them. Use plans with the buffers from which they were computed. No `TextBuffer` or cursor implementation is copied here. Dependencies are `similar = "2"`, `serde_json = "1"`, and the canonical text-mechanics package.

This dependency update preserves all Rust source and existing test cases. Its standalone
graph excludes `ecolor` and `emath`; no color API is used. It does not update Host pins.
A Host sharing buffers with this package must adopt the exact text revision above,
not merely another revision containing equal source. Coordinate all Notes consumers
and the direct text dependency together; do not copy or convert `TextBuffer`.
Existing Host sources remain the recovery point until that adoption passes its proof.

Run the owning commands from the Assets repository:

```text
cargo check --manifest-path Notes/handshake_diff_merge/Cargo.toml --locked --tests -j 1
cargo test --manifest-path Notes/handshake_diff_merge/Cargo.toml --locked -j 1
cargo tree --manifest-path Notes/handshake_diff_merge/Cargo.toml --locked -e normal,build
```

The 13 existing cases cover diff and three-way merge. Verify one resolved text package
at the pinned revision without color dependencies; standalone proof and independent
publication reread do not establish Host adoption or replace historical MT-189 results.

</topic>
