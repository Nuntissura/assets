//! Per-host request pacing for polite fetchers, std only.
//!
//! One request in flight per host; a minimum interval per request class from the end of the previous
//! request, plus jitter; a daily cap per class and host (UTC days); refusal waits that double per level, or
//! the site's own `Retry-After` within bounds. Persisted state goes through the host's `HostStore` in wall
//! milliseconds; in-process intervals use `Instant`. See README.md for the rules and examples.

#![forbid(unsafe_code)]

mod clock;
mod gate;
mod retry_after;

pub use clock::{Clock, FakeClock, SystemClock};
pub use gate::{ClassLimits, Gate, GateConfig, HostRecord, HostStore, Permit, Refused, TryAgain};
pub use retry_after::parse_retry_after;
