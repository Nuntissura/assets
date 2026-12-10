# Host pacing gate

`host_pacing_gate` paces requests to each host so that a fetcher stays polite. It is a std-only Rust library (edition 2021, rust-version 1.91, no dependencies, no unsafe code). It makes no request and owns no storage: the host makes the requests and gives the gate a `HostStore` for its per-host records and a `Clock`.

Per host it keeps:

- **One request in flight.** A second request to the same host waits until the first permit is dropped.
- **An interval per request class.** Each class (for example `page` and `picture`) has a minimum time from the *end* of the previous request to the host to the start of the next one. The class of the *next* request decides the interval. A random jitter of up to `jitter_pct` percent of that interval is added, drawn once per end.
- **A daily cap per class.** Counted per UTC day (`day` is days since 1970-01-01 UTC); the counts start again at 00:00 UTC.
- **Refusal waits.** After a refusal (429, 403, 503 or whatever the host treats as one) the host calls `record_refusal`. A parsable `Retry-After` from the site wins, clamped to `[site_wait_min, site_wait_max]`. Without one, the wait is `refusal_first_wait`, doubled per level (level 1, 2, 3 ...) up to `refusal_max_wait`. Every refusal raises the level by one. `record_success` after the wait has passed sets the level back to 0.

## API

```rust
pub trait Clock: Send + Sync {
    fn now(&self) -> Instant;            // in-process intervals
    fn wall_ms(&self) -> i64;            // persisted values, ms since 1970-01-01 UTC
    fn jitter(&self, max: Duration) -> Duration; // 0..=max
}
pub struct SystemClock;   // SystemClock::new(): std time; jitter from RandomState hashing a counter
pub struct FakeClock;     // FakeClock::new(wall_ms), advance(d), set_wall_ms(ms), set_jitter_permille(p)

pub struct ClassLimits { pub interval: Duration, pub jitter_pct: u8, pub daily_cap: u32 }
pub struct GateConfig {
    pub classes: Vec<(String, ClassLimits)>,
    pub refusal_first_wait: Duration, pub refusal_max_wait: Duration,
    pub site_wait_min: Duration, pub site_wait_max: Duration,
}
pub struct HostRecord {
    pub next_allowed_ms: i64, pub wait_until_ms: Option<i64>, pub wait_level: u8,
    pub wait_reason: Option<String>, pub wait_status: Option<u16>,
    pub day: i64, pub counts: BTreeMap<String, u32>,
}
pub trait HostStore: Send + Sync {
    fn load(&self, host: &str) -> Result<Option<HostRecord>, String>;
    fn save(&self, host: &str, record: &HostRecord) -> Result<(), String>;
}
pub enum Refused { Waiting { until_ms: i64, reason: String }, DailyCap { class: String, until_ms: i64 },
                   Cancelled, Store(String), UnknownClass(String) }
pub enum TryAgain { After(Duration), Refused(Refused) }

impl Gate {
    pub fn new(config: GateConfig, store: Arc<dyn HostStore>, clock: Arc<dyn Clock>) -> Gate;
    pub fn acquire(&self, host: &str, class: &str, cancel: &dyn Fn() -> bool) -> Result<Permit<'_>, Refused>;
    pub fn try_acquire(&self, host: &str, class: &str) -> Result<Permit<'_>, TryAgain>;
    pub fn check_manual(&self, host: &str) -> Result<(), Refused>;
    pub fn record_refusal(&self, host: &str, status: u16, retry_after: Option<&str>) -> Result<i64, String>;
    pub fn record_success(&self, host: &str) -> Result<(), String>;
    pub fn state(&self, host: &str) -> Result<Option<HostRecord>, String>;
}
pub struct Permit<'a>;  // dropping it ends the request, also during a panic
pub fn parse_retry_after(value: &str, now_wall_ms: i64) -> Option<Duration>;
```

## Rules

- `acquire` blocks only for the in-flight wait and the interval wait, checking `cancel` at the start and at least every 250 ms; a cancel answers `Refused::Cancelled`. A running refusal wait (`Refused::Waiting`) or a reached daily cap (`Refused::DailyCap`, `until_ms` the next 00:00 UTC) is answered at once; the gate never sleeps through a refusal wait.
- `try_acquire` never blocks: `TryAgain::After(d)` says when to try again. While another request is in flight `d` is a lower bound (the interval, at least 250 ms).
- When a permit is granted the class count of the day is raised and `next_allowed_ms` (grant time plus the class interval) is saved through `HostStore` in the same save. If that save fails, nothing is granted (`Refused::Store`) and the host is not left in flight. A failed `load` is `Refused::Store` too.
- The host key is the exact string passed as `host`; normalise it (case, trailing dot, port) before calling.
- Persisted values are wall milliseconds; in-process intervals use `Instant`. A new `Gate` over the same store (a restart) waits for the stored `next_allowed_ms`, never longer than the class interval.
- Clock jumps: a stored `wait_until_ms` more than `site_wait_max` ahead is cut to `now + site_wait_max`, and the cut is saved by the next `acquire`, `try_acquire`, `check_manual`, `record_refusal` or `record_success`. If the wall clock goes back across midnight, the counts of the later day are kept until that day has passed.
- `check_manual(host)` is for a start the operator asks for: refused only while a refusal wait runs (not by caps or intervals).
- `record_success` saves only when there is a passed wait or a level to clear.
- `state(host)` reads the record with the day rollover and the cut applied, and saves nothing.
- `parse_retry_after` accepts delta-seconds (`1*DIGIT`, surrounding spaces and tabs ignored) and the three HTTP-date forms of RFC 9110 section 5.6.7, case-sensitive: IMF-fixdate `Sun, 06 Nov 1994 08:49:37 GMT`, RFC 850 `Sunday, 06-Nov-94 08:49:37 GMT` (a two-digit year more than 50 years ahead is the previous century) and asctime `Sun Nov  6 08:49:37 1994`. Delta-seconds too large for `u64` are `u64::MAX` seconds, which `record_refusal` clamps to `site_wait_max`. A past date is `Duration::ZERO`; anything else is `None` (and `record_refusal` then uses the level wait). The weekday name is checked for form, not against the date.

## Example

```rust
use std::sync::Arc;
use std::time::Duration;
use host_pacing_gate::{ClassLimits, Gate, GateConfig, Refused, SystemClock};

let config = GateConfig {
    classes: vec![
        ("page".into(), ClassLimits { interval: Duration::from_millis(2000), jitter_pct: 25, daily_cap: 2000 }),
        ("picture".into(), ClassLimits { interval: Duration::from_millis(1000), jitter_pct: 25, daily_cap: 5000 }),
    ],
    refusal_first_wait: Duration::from_secs(3600),
    refusal_max_wait: Duration::from_secs(24 * 3600),
    site_wait_min: Duration::from_secs(1),
    site_wait_max: Duration::from_secs(7 * 86_400),
};
let gate = Gate::new(config, my_store, Arc::new(SystemClock::new()));

match gate.acquire("example.org", "page", &|| job_cancelled()) {
    Ok(permit) => {
        let answer = fetch(url);
        if matches!(answer.status, 429 | 403 | 503) {
            let until_ms = gate.record_refusal("example.org", answer.status, answer.retry_after.as_deref())?;
            // stop the job until until_ms
        } else if answer.ok() {
            gate.record_success("example.org")?;
        }
        drop(permit); // the interval to the next request starts here
    }
    Err(Refused::Waiting { until_ms, reason }) => { /* report the wait */ }
    Err(Refused::DailyCap { class, until_ms }) => { /* report the cap */ }
    Err(other) => { /* cancelled, store error or unknown class */ }
}
```

## Limits

- One process owns the in-flight rule: two processes sharing a store each keep their own in-flight state; only the stored counts, waits and `next_allowed_ms` are shared, and counts can be lost when two processes save the same host at the same moment (the store has no compare-and-set).
- Blocking waits use real sleeps of at most 250 ms; with `FakeClock` a blocked `acquire` returns only when the fake time is advanced, another permit is dropped, or `cancel` answers true.
- No robots rules, no request making, no host-name normalisation.

## Proof

From this folder: `cargo +1.91.1 test --offline`. `tests/gate.rs` covers intervals, jitter bounds, the in-flight rule across threads, release on panic, cancel, daily caps and rollover, refusal doubling from 1 h to 1 day, the site's wait and its clamps, manual starts during a wait, store failures, clock jumps and the stored interval floor. `tests/retry_after.rs` covers the three date forms, the two-digit-year rule, saturating delta-seconds and malformed values. Hosts pin a Git revision of this repository.
