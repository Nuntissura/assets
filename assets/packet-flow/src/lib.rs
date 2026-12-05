//! Work-packet board rules, built as an adapter over the shared `taskboard` asset.
//! Pure: no files, no clock, no YAML. The host reads and writes the packet record and
//! supplies the current time.
mod bridge;
mod lease;
mod moves;
mod rank;
mod status;
mod time;

pub use bridge::{check_text, check_title, taskboard_status, TITLE_MAX_BYTES};
pub use lease::{check_claim, check_release, claim_expiry, lease_state, Lease, DEFAULT_CHECKOUT_MINUTES, OPERATOR};
pub use moves::{check_move, Current, Edit, MoveInput};
pub use rank::{column_order, rank_between, renumber, RANK_STEP};
pub use status::{Status, ORDER};
pub use time::{format_rfc3339_utc, parse_rfc3339};
