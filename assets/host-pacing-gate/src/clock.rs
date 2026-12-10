//! Time sources: `SystemClock` for production, `FakeClock` for tests.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The gate's only source of time and randomness.
pub trait Clock: Send + Sync {
    /// Monotonic time for in-process intervals.
    fn now(&self) -> Instant;
    /// Milliseconds since 1970-01-01 UTC, for persisted values.
    fn wall_ms(&self) -> i64;
    /// A value in `0..=max`.
    fn jitter(&self, max: Duration) -> Duration;
}

/// `Instant::now`, `SystemTime::now`, and jitter from a `RandomState` hashing a counter.
#[derive(Debug, Default)]
pub struct SystemClock {
    keys: RandomState,
    counter: AtomicU64,
}

impl SystemClock {
    pub fn new() -> SystemClock {
        SystemClock::default()
    }
}

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn wall_ms(&self) -> i64 {
        match SystemTime::now().duration_since(UNIX_EPOCH) {
            Ok(since) => i64::try_from(since.as_millis()).unwrap_or(i64::MAX),
            Err(before) => -i64::try_from(before.duration().as_millis()).unwrap_or(i64::MAX),
        }
    }

    fn jitter(&self, max: Duration) -> Duration {
        let span = max.as_nanos();
        if span == 0 {
            return Duration::ZERO;
        }
        let mut hasher = self.keys.build_hasher();
        hasher.write_u64(self.counter.fetch_add(1, Ordering::Relaxed));
        let pick = u128::from(hasher.finish()) % (span + 1);
        Duration::from_nanos(u64::try_from(pick).unwrap_or(u64::MAX))
    }
}

#[derive(Debug)]
struct FakeState {
    offset: Duration,
    wall_ms: i64,
    jitter_permille: u16,
}

/// A clock that moves only when told to. `advance` moves both the monotonic and the wall time;
/// `set_wall_ms` moves the wall time alone (a clock jump). Jitter is `max * permille / 1000`, 0 by default.
#[derive(Debug)]
pub struct FakeClock {
    base: Instant,
    state: Mutex<FakeState>,
}

impl FakeClock {
    pub fn new(wall_ms: i64) -> FakeClock {
        FakeClock {
            base: Instant::now(),
            state: Mutex::new(FakeState { offset: Duration::ZERO, wall_ms, jitter_permille: 0 }),
        }
    }

    pub fn advance(&self, by: Duration) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state.offset = state.offset.saturating_add(by);
        state.wall_ms = state.wall_ms.saturating_add(i64::try_from(by.as_millis()).unwrap_or(i64::MAX));
    }

    pub fn set_wall_ms(&self, wall_ms: i64) {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).wall_ms = wall_ms;
    }

    /// Values above 1000 count as 1000.
    pub fn set_jitter_permille(&self, permille: u16) {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).jitter_permille = permille.min(1000);
    }
}

impl Clock for FakeClock {
    fn now(&self) -> Instant {
        self.base + self.state.lock().unwrap_or_else(|p| p.into_inner()).offset
    }

    fn wall_ms(&self) -> i64 {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).wall_ms
    }

    fn jitter(&self, max: Duration) -> Duration {
        let permille = self.state.lock().unwrap_or_else(|p| p.into_inner()).jitter_permille;
        scale(max, u128::from(permille), 1000)
    }
}

/// `d * num / den`, saturating at `u64::MAX` nanoseconds.
pub(crate) fn scale(d: Duration, num: u128, den: u128) -> Duration {
    let nanos = d.as_nanos().saturating_mul(num) / den.max(1);
    Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX))
}
