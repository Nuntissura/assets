//! The per-host gate: one request in flight per host, class intervals with jitter, daily caps per class,
//! refusal waits and the site's `Retry-After`.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::clock::{scale, Clock};
use crate::retry_after::parse_retry_after;

/// How often a blocked `acquire` checks `cancel`.
const POLL: Duration = Duration::from_millis(250);
const DAY_MS: i64 = 86_400_000;

/// Limits of one request class (for example "page" or "picture").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClassLimits {
    /// Minimum time from the end of the previous request to the start of a request of this class.
    pub interval: Duration,
    /// Up to this percentage of `interval` is added at random to each wait.
    pub jitter_pct: u8,
    /// Requests of this class per host per UTC day.
    pub daily_cap: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GateConfig {
    pub classes: Vec<(String, ClassLimits)>,
    /// Wait after the first refusal without a usable `Retry-After`; doubled per further refusal.
    pub refusal_first_wait: Duration,
    pub refusal_max_wait: Duration,
    /// Bounds applied to a site's own `Retry-After`.
    pub site_wait_min: Duration,
    pub site_wait_max: Duration,
}

/// What the gate keeps per host through `HostStore`. Times are wall milliseconds since 1970-01-01 UTC.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct HostRecord {
    pub next_allowed_ms: i64,
    pub wait_until_ms: Option<i64>,
    pub wait_level: u8,
    pub wait_reason: Option<String>,
    pub wait_status: Option<u16>,
    /// Days since 1970-01-01 UTC that `counts` belong to.
    pub day: i64,
    /// Requests granted per class on `day`.
    pub counts: BTreeMap<String, u32>,
}

/// The host's persistence for `HostRecord`s, keyed by the host string the caller passes.
pub trait HostStore: Send + Sync {
    fn load(&self, host: &str) -> Result<Option<HostRecord>, String>;
    fn save(&self, host: &str, record: &HostRecord) -> Result<(), String>;
}

#[derive(Debug, Clone, PartialEq)]
pub enum Refused {
    /// A refusal wait is running until `until_ms`.
    Waiting { until_ms: i64, reason: String },
    /// The class's daily cap is reached until `until_ms` (the next 00:00 UTC).
    DailyCap { class: String, until_ms: i64 },
    Cancelled,
    Store(String),
    UnknownClass(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum TryAgain {
    /// Not yet: try again after this long (a lower bound while another request is in flight).
    After(Duration),
    Refused(Refused),
}

#[derive(Default)]
struct Slot {
    in_flight: bool,
    last_end: Option<Instant>,
    /// Start time per class after the last end, jitter included; drawn once per end.
    targets: HashMap<String, Instant>,
}

enum Busy {
    InFlight,
    Until(Instant),
}

enum Mode<'c> {
    Block(&'c dyn Fn() -> bool),
    Try,
}

pub struct Gate {
    config: GateConfig,
    store: Arc<dyn HostStore>,
    clock: Arc<dyn Clock>,
    slots: Mutex<HashMap<String, Slot>>,
    ended: Condvar,
}

/// Proof that a request to a host may run now. Dropping it (a panic included) ends the request.
#[must_use = "the request ends when the permit is dropped"]
pub struct Permit<'a> {
    gate: &'a Gate,
    host: String,
}

impl fmt::Debug for Permit<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Permit").field("host", &self.host).finish()
    }
}

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        self.gate.release(&self.host, true);
    }
}

impl Gate {
    pub fn new(config: GateConfig, store: Arc<dyn HostStore>, clock: Arc<dyn Clock>) -> Gate {
        Gate { config, store, clock, slots: Mutex::new(HashMap::new()), ended: Condvar::new() }
    }

    /// Waits (polling `cancel` every 250 ms) while a request to `host` is in flight or the class interval
    /// has not passed. A running refusal wait or a reached daily cap is answered at once.
    pub fn acquire(&self, host: &str, class: &str, cancel: &dyn Fn() -> bool) -> Result<Permit<'_>, Refused> {
        self.obtain(host, class, Mode::Block(cancel)).map_err(|again| match again {
            TryAgain::Refused(refused) => refused,
            TryAgain::After(_) => Refused::Cancelled, // unreachable: Block mode never answers After
        })
    }

    /// Like `acquire`, but answers `TryAgain::After` instead of waiting.
    pub fn try_acquire(&self, host: &str, class: &str) -> Result<Permit<'_>, TryAgain> {
        self.obtain(host, class, Mode::Try)
    }

    /// For a start the operator asks for: refused only while a refusal wait is running.
    pub fn check_manual(&self, host: &str) -> Result<(), Refused> {
        let now = self.clock.wall_ms();
        let record = self.load(host, now).map_err(Refused::Store)?;
        match waiting(&record, now) {
            Some(refused) => Err(refused),
            None => Ok(()),
        }
    }

    /// Records a refusal (429, 403, 503 ...) and answers the end of the wait in wall milliseconds.
    /// A parsable `Retry-After` wins, clamped to `[site_wait_min, site_wait_max]`; otherwise the wait is
    /// `refusal_first_wait` doubled per level up to `refusal_max_wait`. Every refusal raises the level.
    pub fn record_refusal(&self, host: &str, status: u16, retry_after: Option<&str>) -> Result<i64, String> {
        let now = self.clock.wall_ms();
        let mut record = self.load(host, now)?;
        record.wait_level = record.wait_level.saturating_add(1);
        let site = retry_after.and_then(|value| parse_retry_after(value, now));
        let (wait, reason) = match site {
            Some(asked) => {
                let wait = asked.max(self.config.site_wait_min).min(self.config.site_wait_max);
                (wait, format!("status {status}; the site asked to wait {} s", wait.as_secs()))
            }
            None => {
                let mut wait = self.config.refusal_first_wait;
                for _ in 1..record.wait_level {
                    if wait >= self.config.refusal_max_wait {
                        break;
                    }
                    wait = wait.checked_mul(2).unwrap_or(Duration::MAX);
                }
                let wait = wait.min(self.config.refusal_max_wait);
                (wait, format!("status {status}; refusal wait level {}", record.wait_level))
            }
        };
        let until = now.saturating_add(millis(wait));
        record.wait_until_ms = Some(until);
        record.wait_reason = Some(reason);
        record.wait_status = Some(status);
        self.store.save(host, &record)?;
        Ok(until)
    }

    /// After a successful answer: once a refusal wait has passed, the level returns to 0. Saves nothing
    /// when there is nothing to clear.
    pub fn record_success(&self, host: &str) -> Result<(), String> {
        let now = self.clock.wall_ms();
        let mut record = self.load(host, now)?;
        let passed = record.wait_until_ms.map_or(true, |until| until <= now);
        let clear = record.wait_level != 0 || record.wait_until_ms.is_some() || record.wait_reason.is_some();
        if !passed || !clear {
            return Ok(());
        }
        record.wait_level = 0;
        record.wait_until_ms = None;
        record.wait_reason = None;
        record.wait_status = None;
        self.store.save(host, &record)
    }

    /// The stored record with the day rollover and the clock-jump cut applied (this call saves nothing).
    pub fn state(&self, host: &str) -> Result<Option<HostRecord>, String> {
        let now = self.clock.wall_ms();
        Ok(self.store.load(host)?.map(|mut record| {
            let _ = self.normalize(&mut record, now);
            record
        }))
    }

    fn obtain(&self, host: &str, class: &str, mode: Mode<'_>) -> Result<Permit<'_>, TryAgain> {
        let limits = self.limits(class).map_err(TryAgain::Refused)?;
        loop {
            if let Mode::Block(cancel) = mode {
                if cancel() {
                    return Err(TryAgain::Refused(Refused::Cancelled));
                }
            }
            let wall = self.clock.wall_ms();
            let record = self.load(host, wall).map_err(|e| TryAgain::Refused(Refused::Store(e)))?;
            if let Some(refused) = self.refusal(&record, class, limits, wall) {
                return Err(TryAgain::Refused(refused));
            }
            let mut slots = self.lock();
            let now = self.clock.now();
            let slot = slots.entry(host.to_string()).or_default();
            match self.busy(slot, class, limits, &record, now, wall) {
                Some(busy) => {
                    let wait = match busy {
                        Busy::InFlight => POLL,
                        Busy::Until(at) => at.saturating_duration_since(now),
                    };
                    match mode {
                        Mode::Try => {
                            let lower = if let Busy::InFlight = busy { limits.interval.max(POLL) } else { wait };
                            return Err(TryAgain::After(lower));
                        }
                        Mode::Block(_) => {
                            let _ = self.ended.wait_timeout(slots, wait.min(POLL));
                            continue;
                        }
                    }
                }
                None => slot.in_flight = true,
            }
            drop(slots);
            return match self.grant(host, class, limits) {
                Ok(()) => Ok(Permit { gate: self, host: host.to_string() }),
                Err(refused) => {
                    self.release(host, false);
                    Err(TryAgain::Refused(refused))
                }
            };
        }
    }

    /// Under the in-flight reservation: reload, check again, count and save.
    fn grant(&self, host: &str, class: &str, limits: &ClassLimits) -> Result<(), Refused> {
        let wall = self.clock.wall_ms();
        let mut record = self.load(host, wall).map_err(Refused::Store)?;
        if let Some(refused) = self.refusal(&record, class, limits, wall) {
            return Err(refused);
        }
        let count = record.counts.entry(class.to_string()).or_insert(0);
        *count = count.saturating_add(1);
        record.next_allowed_ms = wall.saturating_add(millis(limits.interval));
        self.store.save(host, &record).map_err(Refused::Store)
    }

    fn busy(&self, slot: &mut Slot, class: &str, limits: &ClassLimits, record: &HostRecord, now: Instant, wall: i64) -> Option<Busy> {
        if slot.in_flight {
            return Some(Busy::InFlight);
        }
        let target = match (slot.targets.get(class), slot.last_end) {
            (Some(at), _) => *at,
            (None, Some(end)) => {
                let jitter = self.clock.jitter(scale(limits.interval, u128::from(limits.jitter_pct), 100));
                end + limits.interval + jitter
            }
            (None, None) => {
                // A fresh process: the persisted start floor, never longer than the interval (clock jumps).
                let rest = record.next_allowed_ms.saturating_sub(wall).clamp(0, millis(limits.interval));
                now + Duration::from_millis(rest as u64)
            }
        };
        slot.targets.insert(class.to_string(), target);
        (target > now).then_some(Busy::Until(target))
    }

    fn refusal(&self, record: &HostRecord, class: &str, limits: &ClassLimits, wall: i64) -> Option<Refused> {
        if let Some(refused) = waiting(record, wall) {
            return Some(refused);
        }
        let used = record.counts.get(class).copied().unwrap_or(0);
        (used >= limits.daily_cap).then(|| Refused::DailyCap {
            class: class.to_string(),
            until_ms: (record.day.max(wall.div_euclid(DAY_MS)) + 1).saturating_mul(DAY_MS),
        })
    }

    fn release(&self, host: &str, ended: bool) {
        let now = self.clock.now();
        let mut slots = self.lock();
        if let Some(slot) = slots.get_mut(host) {
            slot.in_flight = false;
            if ended {
                slot.last_end = Some(now);
                slot.targets.clear();
            }
        }
        drop(slots);
        self.ended.notify_all();
    }

    /// The normalized record; a cut wait is saved so that it stays cut.
    fn load(&self, host: &str, wall: i64) -> Result<HostRecord, String> {
        let mut record = self.store.load(host)?.unwrap_or_default();
        if self.normalize(&mut record, wall) {
            self.store.save(host, &record)?;
        }
        Ok(record)
    }

    /// Day rollover at 00:00 UTC (a clock that went back keeps the counts), and a stored wait more than
    /// `site_wait_max` ahead is cut to `now + site_wait_max`. Answers whether the wait was cut.
    fn normalize(&self, record: &mut HostRecord, wall: i64) -> bool {
        let today = wall.div_euclid(DAY_MS);
        if today > record.day {
            record.day = today;
            record.counts.clear();
        }
        let latest = wall.saturating_add(millis(self.config.site_wait_max));
        let cut = record.wait_until_ms.is_some_and(|until| until > latest);
        if cut {
            record.wait_until_ms = Some(latest);
        }
        cut
    }

    fn limits(&self, class: &str) -> Result<&ClassLimits, Refused> {
        self.config
            .classes
            .iter()
            .find(|(name, _)| name == class)
            .map(|(_, limits)| limits)
            .ok_or_else(|| Refused::UnknownClass(class.to_string()))
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, Slot>> {
        self.slots.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

fn waiting(record: &HostRecord, wall: i64) -> Option<Refused> {
    let until = record.wait_until_ms.filter(|until| *until > wall)?;
    let reason = record.wait_reason.clone().unwrap_or_else(|| "refusal wait".to_string());
    Some(Refused::Waiting { until_ms: until, reason })
}

fn millis(d: Duration) -> i64 {
    i64::try_from(d.as_millis()).unwrap_or(i64::MAX)
}
