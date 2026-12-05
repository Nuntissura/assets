//! The adapter onto the shared `taskboard` asset. That asset keeps its own three statuses and
//! text limits; this module maps work packets onto them and never changes it.
use crate::status::Status;

/// Longest title the taskboard asset is asked to accept here, in bytes.
pub const TITLE_MAX_BYTES: usize = 300;

/// The taskboard status a packet status stands for: `todo`, `in_progress` or `done`.
pub fn taskboard_status(status: Status) -> &'static str {
    match status {
        Status::Planned => "todo",
        Status::Active | Status::Review | Status::Blocked | Status::Parked => "in_progress",
        Status::Done | Status::Abandoned => "done",
    }
}

/// The taskboard title rule: some text, bounded, no control characters.
pub fn check_title(value: &str) -> Result<(), String> {
    taskboard::title(value, TITLE_MAX_BYTES)
        .map_err(|_| format!("A title needs text on one line, at most {TITLE_MAX_BYTES} bytes."))
}

/// The taskboard long-text rule, used for next, ask, blocker and gate.
pub fn check_text(value: &str) -> Result<(), String> {
    taskboard::body(value).map_err(|_| "That text is too long: 20000 bytes at most.".to_string())
}
