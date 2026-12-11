//! Blind visual comparisons of N arms (LoRA versions, checkpoints, ...).
//!
//! Pure logic: no IO, no GUI, no clock. The host stores the files and draws the screens.
//! See `README.md` for the JSON shapes, the `CUIR1` grammar and the tally meaning.
//!
//! - [`set`]: build a [`ReviewSet`] (public, no arm names) and its [`AnswerKey`] from a [`SetInput`].
//! - [`key`]: the answer key (item -> slot letter -> arm).
//! - [`events`]: append-only pick events and the [`fold`] into the current [`State`].
//! - [`grammar`]: `CUIR1` result text for phone, chat and paper replies.
//! - [`tally`]: wins per arm per group and overall, binomial p, slot bias, an optional pre-stated rule.
//! - [`plan`]: contact-sheet cell plan (reference first, then slots), no pixels.

pub mod events;
pub mod grammar;
mod hash;
pub mod key;
pub mod plan;
pub mod set;
pub mod tally;

pub use events::{fold, status, Choice, Event, ItemState, Origin, State, Status};
pub use grammar::{parse_result_text, result_text, GrammarError, Parsed, RESULT_HEADER};
pub use key::{AnswerKey, KeyItem, KeySlot, KEY_SCHEMA};
pub use plan::{cell_pages, cell_plan, cell_plan_with_images, Cell, CellKind, Row, REFERENCE_LABEL};
pub use set::{
    build, fingerprint, slot_letter, slot_letters, Arm, BuildError, Candidate, Item, ItemInput, Order,
    ReviewSet, SetInput, MAX_ARMS, SET_SCHEMA,
};
pub use tally::{
    binomial_two_sided, binomial_upper_tail, tally, ArmWins, GroupTally, ItemNote, Leader, Rule, RuleCheck,
    RuleResult, SlotBias, Tally, TallyError, Threshold, TALLY_SCHEMA,
};
