# Prompt document

A GUI-independent Rust library for compiling ordered, nested, repeatable authoring fields into positive and negative prompts. The host supplies templates, immutable revisions, identity lookup, raw graph bindings, storage and GUI. No model, database or renderer runs here.

Use `Template::validate()` before publishing a template. Call `compile(&template, &document)` with the exact pinned pair. The returned `positive` and `negative` strings contain field text in template order and repeated groups in document order. Existing raw text follows structured values, separated by `, ` only when both are present. Raw-only text survives byte for byte. Stable `tags` contain populated renderable field and ancestor IDs. Use `fields[].instance_path` with `field_id` to correlate conditions on the same subject.

A schema `Field` has an immutable `id`, a display `label` and a `kind`. A `group` may repeat and nest. A `text` or `trigger` field has a positive or negative `channel`. A `note`, a field's `hint` and retired subtrees never reach generation. Field IDs are unique across one template. Repeatable-group values carry an `instance_id` unique among their siblings in that group. Unknown, misplaced or ambiguous values fail validation.

Descriptive subjects have no identity binding. A project or selected-evaluation identity pins its own ID and revision. A selected evaluation LoRA also requires a 64-character hexadecimal artifact SHA-256. Only a declared `trigger` field inserts the stored token. Nested nonrepeatable groups inherit their enclosing identity. A nested repeated group starts a new instance with its own binding.

The tests in `tests/document.rs` give complete JSON examples of two subjects, note isolation, raw text, historical projections and pinned identities. Run `cargo test --locked` from this package.
