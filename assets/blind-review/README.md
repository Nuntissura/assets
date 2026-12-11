# blind-review

`blind-review` runs blind visual comparisons of N arms (LoRA versions, checkpoints, ...). The reviewer sees the reference photo ("her") and one candidate per arm in a shuffled slot order (A, B, C, ... up to Z). She picks the candidate that is most like her, or Tie, or None is her, and writes a note per comparison and one note for the whole set. The answer key is opened only at the end, and the tally is reported per group and overall.

It is a Rust library (edition 2021, rust-version 1.91) that depends only on `serde` and `serde_json`. It has no IO, no clock, no randomness from the OS and no GUI. The host (the CUI-Studio Tauri backend and its headless request kinds, workbench agents) stores the files, serves the pictures and draws the screens.

## Start here (for a model with no context)

1. Build the set: `build(&SetInput) -> (ReviewSet, AnswerKey)`. Write `set.json` and `answer-key-do-not-open.json` (layout below).
2. Show `set.json` items in `n` order. For each item, show the reference, then the slots `A..` in that order. Serve each slot picture through the key (`key.image_at(n, letter)`) as a neutral copy, so no file name, path or metadata names the arm.
3. Append every action as one `Event` line to `picks.jsonl`. Never rewrite the file. `fold(&set, &events)` gives the current state, and `status(&set, &state)` gives the progress without arm names.
4. For phone, chat or paper replies, call `parse_result_text`. It returns events to append, or a list of precise errors. Nothing is imported when there is an error.
5. To reveal, append a `reveal` event. Then call `tally(&set, &key, &state, rule)` and write `tally.json`.
6. For contact-sheet strips, call `cell_plan` (public) or `cell_plan_with_images` (backend, with the candidate refs). Use `cell_pages` to split them into pages.

Proof: `cargo test` in this folder. It covers unit tests and the two real operator reviews in `tests/real_data.rs`.

## Files a host writes

```text
<run>/review/<set-id>/
  set.json                      # ReviewSet: public, no arm names, no candidate refs
  answer-key-do-not-open.json   # AnswerKey: slot -> arm and picture per item
  picks.jsonl                   # Event per line, append-only
  tally.json                    # Tally, written at reveal
```

The asset never reads or writes these files. The host should keep raw imports (pasted text, a photo of paper picks) next to them as evidence.

## API

```rust
// set
pub const SET_SCHEMA: &str = "blind-review-set/1";
pub const MAX_ARMS: usize = 26;
pub struct Arm { pub id: String, pub label: String }
pub struct Candidate { pub arm: String, pub image: String }            // image: opaque host ref
pub struct ItemInput { pub id: String, pub group: String, pub reference: Option<String>,
                       pub seed: Option<u64>, pub candidates: Vec<Candidate> }
pub enum Order { AsListed, Interleave /* default */, Random }        // JSON "as-listed" | "interleave" | "random"
pub struct SetInput { pub id: String, pub title: String, pub question: String, pub arms: Vec<Arm>,
                      pub items: Vec<ItemInput>, pub shuffle_seed: u64, pub order: Order }
pub struct Item { pub n: u32, pub id: String, pub group: String, pub reference: Option<String>, pub seed: Option<u64> }
pub struct ReviewSet { pub schema: String, pub id: String, pub title: String, pub question: String,
                       pub slots: Vec<char>, pub groups: Vec<String>, pub order: Order,
                       pub fingerprint: String, pub items: Vec<Item> }
impl ReviewSet { pub fn item(&self, n: u32) -> Option<&Item>; pub fn arm_count(&self) -> usize; pub fn has_slot(&self, c: char) -> bool }
pub enum BuildError { EmptySetId, WhitespaceInSetId(String), TooFewArms(usize), TooManyArms(usize), EmptyArmId,
                      DuplicateArm(String), NoItems, EmptyItemId, DuplicateItem(String), EmptyGroup{item},
                      UnknownArm{item, arm}, DuplicateCandidate{item, arm}, MissingArm{item, arm} }
pub fn build(input: &SetInput) -> Result<(ReviewSet, AnswerKey), BuildError>;
pub fn fingerprint(set: &ReviewSet, key: &AnswerKey) -> String;
pub fn slot_letter(index: usize) -> Option<char>;                   // 0 -> 'A', None beyond 'Z'
pub fn slot_letters(arms: usize) -> Vec<char>;

// key
pub const KEY_SCHEMA: &str = "blind-review-key/1";
pub struct KeySlot { pub arm: String, pub image: String }
pub struct KeyItem { pub n: u32, pub id: String, pub slots: BTreeMap<char, KeySlot> }
pub struct AnswerKey { pub schema: String, pub set: String, pub fingerprint: String, pub shuffle_seed: u64,
                       pub arms: Vec<Arm>, pub items: Vec<KeyItem> }
impl AnswerKey { pub fn item(&self, n: u32) -> Option<&KeyItem>; pub fn arm_at(&self, n: u32, slot: char) -> Option<&str>;
                 pub fn image_at(&self, n: u32, slot: char) -> Option<&str>; pub fn matches(&self, set: &ReviewSet) -> bool }

// events
pub enum Choice { Slot(char), Tie, None }                            // JSON "A".."Z" | "tie" | "none"
pub enum Origin { Gui, Phone, Chat, Paper, Agent }                   // JSON lowercase
pub enum Event {
    Pick { item: u32, choice: Choice, note: Option<String>, origin: Origin, at: String, after_reveal: bool },
    Note { item: u32, text: String, origin: Origin, at: String, after_reveal: bool },
    SetNote { text: String, origin: Origin, at: String, after_reveal: bool },
    Undo { origin: Origin, at: String, after_reveal: bool },
    Reveal { origin: Origin, at: String },
}
impl Event { pub fn after_reveal(&self) -> bool; pub fn mark_after_reveal(&mut self, value: bool) }
pub struct ItemState { pub choice: Option<Choice>, pub origin: Option<Origin>, pub at: Option<String>,
                       pub note: Option<String>, pub after_reveal_choice: Option<Choice> }
pub struct State { pub items: BTreeMap<u32, ItemState>, pub set_note: Option<String>, pub revealed: bool,
                   pub revealed_at: Option<String>, pub after_reveal_picks: u32, pub ignored_undos: u32,
                   pub invalid: Vec<usize> }
impl State { pub fn answered(&self) -> u32; pub fn choice(&self, n: u32) -> Option<Choice> }
pub struct Status { pub total: u32, pub answered: u32, pub open: Vec<u32>, pub revealed: bool }
pub fn fold(set: &ReviewSet, events: &[Event]) -> State;
pub fn status(set: &ReviewSet, state: &State) -> Status;

// grammar
pub const RESULT_HEADER: &str = "CUIR1";
pub struct Parsed { pub events: Vec<Event>, pub fingerprint_checked: bool, pub missing: Vec<u32>, pub warnings: Vec<String> }
pub enum GrammarError { UnknownItem{..}, LetterBeyondArms{..}, Duplicate{..}, DuplicateNote{..}, DuplicateSetNote{..},
                        EmptyNote{..}, FingerprintMismatch{expected, found}, SetMismatch{expected, found},
                        MissingFingerprint{line}, HeaderTooLong{..}, HeaderNotFirst{line}, UnsupportedHeader{..},
                        Unrecognised{line, token}, NothingFound }
pub fn parse_result_text(set: &ReviewSet, text: &str, origin: Origin, at: &str) -> Result<Parsed, Vec<GrammarError>>;
pub fn result_text(set: &ReviewSet, state: &State) -> String;

// tally
pub const TALLY_SCHEMA: &str = "blind-review-tally/1";
pub struct Threshold { pub wins: u32, pub of: u32 }
pub struct Rule { pub min_wins_overall: Option<Threshold>, pub min_wins_per_group: Option<Threshold> }
pub fn tally(set: &ReviewSet, key: &AnswerKey, state: &State, rule: Option<&Rule>) -> Result<Tally, TallyError>;
pub fn binomial_upper_tail(k: u32, n: u32, p: f64) -> f64;          // P(X >= k), X ~ Bin(n, p)
pub fn binomial_two_sided(k: u32, n: u32) -> f64;                   // against 1/2
// Tally, GroupTally, ArmWins, Leader, SlotBias, RuleResult, RuleCheck, ItemNote, TallyError: see tally.json below

// plan
pub const REFERENCE_LABEL: &str = "her";
pub enum CellKind { Reference, Slot }
pub struct Cell { pub kind: CellKind, pub label: String, pub slot: Option<char>, pub image: Option<String> }
pub struct Row { pub n: u32, pub label: String, pub item: String, pub group: String, pub cells: Vec<Cell> }
pub fn cell_plan(set: &ReviewSet) -> Vec<Row>;                            // slot images None
pub fn cell_plan_with_images(set: &ReviewSet, key: &AnswerKey) -> Vec<Row>; // slot images from the key
pub fn cell_pages(rows: &[Row], per_page: usize) -> Vec<Vec<Row>>;
```

All errors implement `Display` and `std::error::Error`. All data types implement `Serialize` and `Deserialize`, and so does `GrammarError` (tagged `"error"`), so a host can return parse errors as JSON. `BuildError` and `TallyError` do not.

## Rules

### Building

- The set needs 2 to 26 arms, each with a unique, non-empty id. It needs at least one item. Every item has a unique, non-empty id, a non-empty group, and exactly one candidate for every arm. The set id must not contain whitespace, because it appears in the `CUIR1` header.
- **Slot order.** Each item's slot order is a Fisher–Yates shuffle with SplitMix64, seeded with `shuffle_seed XOR FNV-1a-64(item id)`. Bounded draws use rejection sampling, so there is no modulo bias. An item's slot order depends only on the seed, its id and the arm count, not on its place in the list. The same input always gives the same set, key and fingerprint.
- **Display order.** `n` is 1-based and fixed at build time, so the GUI, phone strips and text replies all use the same numbers.
  - `as-listed`: the order the host listed the items in.
  - `interleave`: round-robin across groups (groups in first-listed order, items in listed order within a group).
  - `random`: a seeded shuffle of all items.
- **Fingerprint.** 8 lowercase hex digits. It is FNV-1a 64 over a tagged, length-prefixed encoding of the schema, the set id, the slot letters and, for every item in display order, its `n`, id, group, reference and seed with its slot → (arm, picture) assignment. The 64-bit hash is folded to 32 bits (`h ^ h >> 32`). Title and question are not covered, so a wording edit keeps picks valid. A new shuffle, a changed item list, or a changed picture or reference gives a new fingerprint. The value is pinned in `tests/api.rs` and was checked once against an independent Python reimplementation.
- **Blindness.** `ReviewSet` has no arm ids, no arm labels, no candidate refs and no shuffle seed. The slot → arm mapping lives only in `AnswerKey`. This is structural, not cryptographic. The host must still serve neutral copies (no arm in the file name, path or PNG metadata), and must not put arm names into item ids, groups or references if it wants those fields to stay neutral. `AnswerKey::matches` re-computes the fingerprint, so a hand-edited key is refused by `tally`.

### Events and fold

- `picks.jsonl` holds one event per line and is append-only. The asset has no clock, so the host supplies `at` (RFC 3339).
- **Latest wins.** The latest pick per item counts.
- **Undo.** `Undo` removes the last pick event that is still in effect, for any item, together with the note that pick carried. Repeated undos pop further back. An undo with nothing to remove is counted in `ignored_undos`.
- **After reveal.** An event counts as after reveal when the host set `after_reveal: true`, or when it comes after a `reveal` event. Picks made after reveal are kept in `after_reveal_choice` and counted in `after_reveal_picks`, but they never reach the tally. An undo made after reveal only removes picks made after reveal, so it cannot change the tally.
- **Notes.** A `Note`, or a `Pick` with `note`, sets the item note. Empty text clears it. Notes are applied before and after reveal; they are not counted.
- **Invalid events.** Events that name an unknown item, or a slot letter beyond the arm count, are listed in `State::invalid` (as indices into the event list) and are otherwise ignored.

### `CUIR1` result text (phone, chat, paper)

```text
CUIR1 wp012-step4-v8-blind 48a045e4
1A 2B 3T 4N 5A 6B 7T 8A 9B 10A
n5: eyes too round
n12: hair gives it away
set: v8 reads older
```

- **Header.** The header is optional and must be the first word of the text. It takes the form `CUIR1 <fingerprint>` or `CUIR1 <set-id> <fingerprint>`. Picks may follow on the same line. A wrong set id or fingerprint rejects the text. Text without a header is accepted with a warning that the fingerprint was not checked.
- **Pick tokens.** A pick token is `<n><mark>`: `n` is the display number, and the mark is a slot letter `A..`, `T` (tie) or `N` (none is her). Case does not matter. Tokens are separated by spaces, commas, semicolons or newlines.
  - `=` (tie) and `-` (none) always work.
  - In a set with 14 or more arms, `N` is a slot letter. With 20 or more arms, `T` is one too. In those sets, only `=` and `-` mean tie and none, and `result_text` writes them that way.
- **Notes.** `n<k>: text` is the note for item k, and `set: text` is the set note. A note runs to the next note marker or to the end of its line.
- **Errors.** Parsing is all-or-nothing. Every problem is returned with its 1-based line and token, and no events are returned:
  - an unknown item
  - a letter beyond the arm count
  - a duplicate pick, note or set note
  - an empty note
  - a fingerprint or set mismatch, a header without a fingerprint, extra header words, a header that is not first, an unsupported header such as `CUIR2`
  - an unrecognised token
  - empty text

  A partial reply is fine. `Parsed::missing` lists the items that have no pick.
- **Round trip.** `result_text(set, state)` writes the same grammar: header, picks ten per line, item notes, set note. Parsing its output gives the same picks and notes back.

### Tally (`tally.json`)

`tally` refuses a key that does not belong to the set. It does not enforce reveal: the host decides when to reveal, and appends a `reveal` event first. It counts pre-reveal picks only.

The same numbers are given per group (in first-listed order) and for `overall`:

- `n`: the number of items.
- `answered` and `unanswered`.
- `wins`: wins per arm, in arm order.
- `tie` and `none`.
- `decisive`: picks of a slot.
- `leader`: the arm with strictly the most wins, with its `share` = wins / decisive, the runner-up and the runner-up's wins. It is `null` when two or more arms share the top; `top` then lists them.
- `p_leader_vs_runner_up`: a one-sided binomial p, P(X ≥ top wins) with X ~ Bin(top wins + second wins, 1/2).
  - In a **two-arm** set this is the sign test of the leader against the other arm over the decisive picks.
  - With **more than two arms** it is the same test restricted to the picks that went to the top two arms. It is descriptive: the two arms are chosen after seeing the data, and nothing is corrected for that. Compare `share` with `chance_share` (1 / arms) as well.
  - Ties and nones are not in n.
- `none_at_least_half`: "none is her" in at least half of the answered items. This is a finding about the prompt, not a loss for an arm.

The tally also reports:

- **Slot bias** (`slots`): how often each slot letter was picked (decisive pre-reveal picks), and `expected_share` = 1 / slots. For two-arm sets, `p_two_sided` is the two-sided binomial p of the A count against 1/2. There is no p for more slots.
- **Rule** (`rule`): present only when the host passes a `Rule` that was stated before the review. Copy it from the work packet. The asset never invents one. Per scope it reports `needed`, `of`, the actual `n`, `n_matches` (false when the set size differs from what the rule was stated for) and `met_by` (arms with at least `needed` wins). It does not combine the per-group and overall checks into one verdict.
- `notes`: every item note, with the item's choice and the picked arm.
- `set_note`, `after_reveal_picks` and `revealed`.

### Cell plan

Each row is one item in display order. Its cells are the reference (`her`) first, then `A`, `B`, ... The public plan leaves the slot images `null`. The backend plan fills them from the key, for hosts that render blind strips; the labels stay letters. An item without its own reference has a reference cell with `image: null`, and the host shows its reference pool there.

## JSON shapes

`SetInput` (the host's request):

```json
{"id": "wp012-step4-v8-blind", "title": "close-up, same seeds", "question": "Which one is her?",
 "arms": [{"id": "v7", "label": "v7 final s3000"}, {"id": "v8", "label": "v8 final s3000"}],
 "items": [{"id": "face-01-R0-s0", "group": "face-01-R0", "reference": "sources/close-ups/0042.jpg", "seed": 41720013,
            "candidates": [{"arm": "v7", "image": "eval/v7/face-01-R0-s0.png"},
                           {"arm": "v8", "image": "eval/v8/face-01-R0-s0.png"}]}],
 "shuffle_seed": 20261211, "order": "interleave"}
```

`set.json` (`ReviewSet`):

```json
{"schema": "blind-review-set/1", "id": "wp012-step4-v8-blind", "title": "close-up, same seeds",
 "question": "Which one is her?", "slots": ["A", "B"], "groups": ["face-01-R0"], "order": "interleave",
 "fingerprint": "48a045e4",
 "items": [{"n": 1, "id": "face-01-R0-s0", "group": "face-01-R0", "reference": "sources/close-ups/0042.jpg", "seed": 41720013},
           {"n": 2, "id": "face-01-R0-s1", "group": "face-01-R0", "reference": "sources/close-ups/0042.jpg", "seed": 41720014}]}
```

`answer-key-do-not-open.json` (`AnswerKey`):

```json
{"schema": "blind-review-key/1", "set": "wp012-step4-v8-blind", "fingerprint": "48a045e4", "shuffle_seed": 20261211,
 "arms": [{"id": "v7", "label": "v7 final s3000"}, {"id": "v8", "label": "v8 final s3000"}],
 "items": [{"n": 1, "id": "face-01-R0-s0", "slots": {"A": {"arm": "v7", "image": "eval/v7/face-01-R0-s0.png"},
                                                       "B": {"arm": "v8", "image": "eval/v8/face-01-R0-s0.png"}}},
           {"n": 2, "id": "face-01-R0-s1", "slots": {"A": {"arm": "v8", "image": "eval/v8/face-01-R0-s1.png"},
                                                       "B": {"arm": "v7", "image": "eval/v7/face-01-R0-s1.png"}}}]}
```

`picks.jsonl` (`Event`, one per line):

```json
{"kind":"pick","item":1,"choice":"A","note":"v8 chin too long","origin":"gui","at":"2026-12-11T14:02:11Z","after_reveal":false}
{"kind":"pick","item":2,"choice":"tie","origin":"phone","at":"2026-12-11T15:30:02Z","after_reveal":false}
{"kind":"undo","origin":"gui","at":"2026-12-11T15:31:00Z","after_reveal":false}
{"kind":"pick","item":2,"choice":"none","origin":"gui","at":"2026-12-11T15:31:05Z","after_reveal":false}
{"kind":"note","item":2,"text":"hair gives it away","origin":"gui","at":"2026-12-11T15:31:10Z","after_reveal":false}
{"kind":"set_note","text":"v8 reads older","origin":"gui","at":"2026-12-11T15:32:00Z","after_reveal":false}
{"kind":"reveal","origin":"gui","at":"2026-12-11T15:33:00Z"}
```

`tally.json` (`Tally`; one group shown):

```json
{"schema": "blind-review-tally/1", "set": "wp012-step4-v8-blind", "fingerprint": "48a045e4",
 "arms": ["v7", "v8"], "chance_share": 0.5, "revealed": true,
 "overall": {"id": "overall", "n": 32, "answered": 32, "unanswered": 0,
             "wins": [{"arm": "v7", "wins": 18}, {"arm": "v8", "wins": 14}], "tie": 0, "none": 0, "decisive": 32,
             "leader": {"arm": "v7", "wins": 18, "share": 0.5625, "runner_up": "v8", "runner_up_wins": 14},
             "top": ["v7"], "p_leader_vs_runner_up": 0.2983, "none_at_least_half": false},
 "groups": [{"id": "face-01-R0", "n": 8, "answered": 8, "unanswered": 0,
             "wins": [{"arm": "v7", "wins": 6}, {"arm": "v8", "wins": 2}], "tie": 0, "none": 0, "decisive": 8,
             "leader": {"arm": "v7", "wins": 6, "share": 0.75, "runner_up": "v8", "runner_up_wins": 2},
             "top": ["v7"], "p_leader_vs_runner_up": 0.1445, "none_at_least_half": false}],
 "slots": {"counts": {"A": 15, "B": 17}, "decisive": 32, "expected_share": 0.5, "p_two_sided": 0.86},
 "after_reveal_picks": 0,
 "rule": {"rule": {"min_wins_overall": {"wins": 24, "of": 32}, "min_wins_per_group": {"wins": 7, "of": 8}},
          "overall": {"scope": "overall", "needed": 24, "of": 32, "n": 32, "n_matches": true, "met_by": []},
          "groups": [{"scope": "face-01-R0", "needed": 7, "of": 8, "n": 8, "n_matches": true, "met_by": []}]},
 "notes": [{"n": 2, "id": "face-01-R0-s1", "group": "face-01-R0", "choice": "none", "picked_arm": null, "note": "hair gives it away"}],
 "set_note": "v8 reads older"}
```

Cell plan row (`cell_plan`):

```json
{"n": 1, "label": "1", "item": "face-01-R0-s0", "group": "face-01-R0",
 "cells": [{"kind": "reference", "label": "her", "image": "sources/close-ups/0042.jpg"},
           {"kind": "slot", "label": "A", "slot": "A", "image": null},
           {"kind": "slot", "label": "B", "slot": "B", "image": null}]}
```

## Proof

`cargo test` runs three groups of tests:

- **`src/hash.rs`**: FNV-1a 64 test vectors, SplitMix64 reference output and the range of bounded draws.
- **`tests/api.rs`**:
  - shuffle determinism and independence from list position;
  - a uniform slot spread for 5 arms over 1000 items;
  - fingerprint stability (pinned value) and sensitivity;
  - display orders;
  - no arm names in the public view;
  - build errors;
  - JSON round trips;
  - fold rules (latest wins, undo, after reveal, invalid events);
  - grammar parsing, every error kind, round trip, and sets with 14 or more arms;
  - binomial values;
  - tallies for 2, 3 and 5 arms (A–E);
  - the cell plan.
- **`tests/real_data.rs`** re-decodes two real operator reviews from leeseo WP-012 (`tests/fixtures/`, copies of the workbench run files: letters and arm names only). Each legacy key and pick file is converted into a set, key and `CUIR1` text, then parsed, folded and tallied:
  - step 4, v7 vs v8, picks of 2026-12-11: overall v7 18 and v8 14. Per group: face-01-R0 6/2, face-01-R5 4/4, face-10-R0 6/2, face-10-R5 2/6 (v7/v8).
  - step 3, v4 vs v7, picks of 2026-12-05: overall v7 20 and v4 12. Per group (v7/v4): 7/1, 6/2, 5/3, 2/6.

## Not in v1

- Repeated items with swapped slots (self-consistency).
- Time on item (`ms`) and the fatigue flag.
- Labelled (non-blind) mode.
- Bradley–Terry ranking across sets.
- Balanced slot assignment per group (the shuffle is independent per item, so slot counts per arm are only balanced on average).
- The phone HTML page, strip rendering, neutral picture copies, file IO.

Some of these the host owns: the phone page, strip rendering, neutral copies and file IO. The rest can be added later as compatible extensions.
