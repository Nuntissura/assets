use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use host_pacing_gate::{
    ClassLimits, Clock, FakeClock, Gate, GateConfig, HostRecord, HostStore, Refused, SystemClock, TryAgain,
};

const HOST: &str = "pictures.example:8443";
const DAY_MS: i64 = 86_400_000;
// 2026-12-10 12:00:00 UTC.
const NOON: i64 = 1_796_904_000_000;
const HOUR: Duration = Duration::from_secs(3600);
const NEVER: &dyn Fn() -> bool = &|| false;

#[derive(Default)]
struct MemStore {
    rows: Mutex<HashMap<String, HostRecord>>,
    fail_load: AtomicBool,
    fail_save: AtomicBool,
}

impl HostStore for MemStore {
    fn load(&self, host: &str) -> Result<Option<HostRecord>, String> {
        if self.fail_load.load(Ordering::SeqCst) {
            return Err("load failed".into());
        }
        Ok(self.rows.lock().unwrap().get(host).cloned())
    }
    fn save(&self, host: &str, record: &HostRecord) -> Result<(), String> {
        if self.fail_save.load(Ordering::SeqCst) {
            return Err("disk full".into());
        }
        self.rows.lock().unwrap().insert(host.to_string(), record.clone());
        Ok(())
    }
}

fn limits(interval_ms: u64, jitter_pct: u8, daily_cap: u32) -> ClassLimits {
    ClassLimits { interval: Duration::from_millis(interval_ms), jitter_pct, daily_cap }
}

fn config(page: ClassLimits, picture: ClassLimits) -> GateConfig {
    GateConfig {
        classes: vec![("page".to_string(), page), ("picture".to_string(), picture)],
        refusal_first_wait: HOUR,
        refusal_max_wait: 24 * HOUR,
        site_wait_min: Duration::from_secs(1),
        site_wait_max: Duration::from_secs(7 * 86_400),
    }
}

fn setup(page: ClassLimits, picture: ClassLimits) -> (Arc<Gate>, Arc<MemStore>, Arc<FakeClock>) {
    let store = Arc::new(MemStore::default());
    let clock = Arc::new(FakeClock::new(NOON));
    let gate = Arc::new(Gate::new(config(page, picture), store.clone(), clock.clone()));
    (gate, store, clock)
}

fn standard() -> (Arc<Gate>, Arc<MemStore>, Arc<FakeClock>) {
    setup(limits(2000, 25, 2000), limits(1000, 25, 5000))
}

fn after(result: Result<host_pacing_gate::Permit<'_>, TryAgain>) -> Duration {
    match result {
        Err(TryAgain::After(wait)) => wait,
        other => panic!("expected After, got {other:?}"),
    }
}

#[test]
fn interval_runs_from_the_end_of_the_previous_request() {
    let (gate, _, clock) = standard();
    let permit = gate.try_acquire(HOST, "page").unwrap();
    clock.advance(Duration::from_secs(5)); // a slow request: the interval starts at its end
    drop(permit);
    assert_eq!(after(gate.try_acquire(HOST, "page")), Duration::from_secs(2));
    clock.advance(Duration::from_millis(1500));
    assert_eq!(after(gate.try_acquire(HOST, "page")), Duration::from_millis(500));
    clock.advance(Duration::from_millis(500));
    drop(gate.try_acquire(HOST, "page").unwrap());
    // Other hosts are independent.
    drop(gate.try_acquire("other.example", "page").unwrap());
}

#[test]
fn interval_is_that_of_the_next_request_class() {
    let (gate, _, clock) = standard();
    drop(gate.try_acquire(HOST, "page").unwrap());
    assert_eq!(after(gate.try_acquire(HOST, "picture")), Duration::from_secs(1));
    clock.advance(Duration::from_secs(1));
    drop(gate.try_acquire(HOST, "picture").unwrap());
}

#[test]
fn jitter_stays_within_its_percentage_of_the_interval() {
    let (gate, _, clock) = standard();
    for (permille, expected_ms) in [(0u16, 2000u64), (500, 2250), (1000, 2500)] {
        clock.set_jitter_permille(permille);
        drop(gate.try_acquire(HOST, "page").unwrap());
        let wait = after(gate.try_acquire(HOST, "page"));
        assert_eq!(wait, Duration::from_millis(expected_ms));
        // Drawn once per end: asking again does not draw again.
        assert_eq!(after(gate.try_acquire(HOST, "page")), wait);
        clock.advance(Duration::from_secs(3));
    }
    let system = SystemClock::new();
    let max = Duration::from_millis(500);
    let draws: Vec<Duration> = (0..2000).map(|_| system.jitter(max)).collect();
    assert!(draws.iter().all(|d| *d <= max));
    assert!(draws.iter().any(|d| *d < max / 4) && draws.iter().any(|d| *d > max * 3 / 4));
    assert_eq!(system.jitter(Duration::ZERO), Duration::ZERO);
}

#[test]
fn one_request_in_flight_per_host_across_threads() {
    let (gate, _, _) = setup(limits(0, 0, 100), limits(0, 0, 100));
    let permit = gate.try_acquire(HOST, "page").unwrap();
    assert!(matches!(gate.try_acquire(HOST, "picture"), Err(TryAgain::After(d)) if d >= Duration::from_millis(250)));
    let (sent, received) = mpsc::channel();
    let waiter = {
        let gate = gate.clone();
        thread::spawn(move || {
            let permit = gate.acquire(HOST, "picture", NEVER).unwrap();
            sent.send(Instant::now()).unwrap();
            drop(permit);
        })
    };
    assert!(received.recv_timeout(Duration::from_millis(400)).is_err(), "second request started while first in flight");
    let released = Instant::now();
    drop(permit);
    let started = received.recv_timeout(Duration::from_secs(5)).expect("waiter never started");
    assert!(started >= released);
    waiter.join().unwrap();
}

#[test]
fn a_panic_while_holding_the_permit_releases_it() {
    let (gate, _, _) = setup(limits(0, 0, 100), limits(0, 0, 100));
    let holder = {
        let gate = gate.clone();
        thread::spawn(move || {
            let _permit = gate.try_acquire(HOST, "page").unwrap();
            panic!("request handler failed");
        })
    };
    assert!(holder.join().is_err());
    drop(gate.try_acquire(HOST, "page").expect("permit was not released by the panic"));
}

#[test]
fn acquire_polls_cancel_while_waiting() {
    let (gate, _, _) = setup(limits(0, 0, 100), limits(0, 0, 100));
    let _held = gate.try_acquire(HOST, "page").unwrap();
    let cancelled = Arc::new(AtomicBool::new(false));
    let flag = cancelled.clone();
    let waiter = {
        let gate = gate.clone();
        thread::spawn(move || {
            let cancel = move || flag.load(Ordering::SeqCst);
            let started = Instant::now();
            let result = gate.acquire(HOST, "page", &cancel).map(|_| ());
            (result, started.elapsed())
        })
    };
    thread::sleep(Duration::from_millis(300));
    cancelled.store(true, Ordering::SeqCst);
    let (result, elapsed) = waiter.join().unwrap();
    assert_eq!(result, Err(Refused::Cancelled));
    assert!(elapsed < Duration::from_millis(300 + 1000), "cancel noticed late: {elapsed:?}");
}

#[test]
fn daily_cap_per_class_and_rollover_at_midnight_utc() {
    let (gate, store, clock) = setup(limits(0, 0, 2), limits(0, 0, 5));
    drop(gate.try_acquire(HOST, "page").unwrap());
    drop(gate.acquire(HOST, "page", NEVER).unwrap());
    let midnight = (NOON.div_euclid(DAY_MS) + 1) * DAY_MS;
    let capped = Refused::DailyCap { class: "page".to_string(), until_ms: midnight };
    assert_eq!(gate.try_acquire(HOST, "page").unwrap_err(), TryAgain::Refused(capped.clone()));
    assert_eq!(gate.acquire(HOST, "page", NEVER).unwrap_err(), capped);
    drop(gate.try_acquire(HOST, "picture").unwrap()); // other classes keep their own cap
    let saved = store.rows.lock().unwrap()[HOST].clone();
    assert_eq!((saved.day, saved.counts["page"], saved.counts["picture"]), (NOON / DAY_MS, 2, 1));
    clock.set_wall_ms(midnight - 1);
    assert!(gate.try_acquire(HOST, "page").is_err());
    clock.set_wall_ms(midnight);
    drop(gate.try_acquire(HOST, "page").unwrap());
    let saved = store.rows.lock().unwrap()[HOST].clone();
    assert_eq!((saved.day, saved.counts.get("page"), saved.counts.get("picture")), (midnight / DAY_MS, Some(&1), None));
}

#[test]
fn refusal_waits_double_from_one_hour_to_one_day() {
    let (gate, store, clock) = standard();
    for (level, hours) in [(1u8, 1u64), (2, 2), (3, 4), (4, 8), (5, 16), (6, 24), (7, 24)] {
        let now = clock.wall_ms();
        let until = gate.record_refusal(HOST, 429, None).unwrap();
        assert_eq!(until - now, (hours * 3_600_000) as i64, "level {level}");
        let saved = store.rows.lock().unwrap()[HOST].clone();
        assert_eq!((saved.wait_level, saved.wait_until_ms, saved.wait_status), (level, Some(until), Some(429)));
        clock.advance(Duration::from_secs(60));
    }
}

#[test]
fn the_sites_retry_after_wins_within_its_clamps() {
    let (gate, _, clock) = standard();
    for _ in 0..3 {
        gate.record_refusal(HOST, 503, None).unwrap();
    }
    let now = clock.wall_ms();
    assert_eq!(gate.record_refusal(HOST, 429, Some("120")).unwrap() - now, 120_000);
    assert_eq!(gate.record_refusal(HOST, 429, Some("0")).unwrap() - now, 1_000, "site_wait_min");
    assert_eq!(gate.record_refusal(HOST, 429, Some("Sun, 06 Nov 1994 08:49:37 GMT")).unwrap() - now, 1_000);
    let in_ten_days = gate.record_refusal(HOST, 429, Some("864000")).unwrap();
    assert_eq!(in_ten_days - now, 7 * DAY_MS, "site_wait_max");
    // A 30-digit delta saturates and is clamped to 7 days, not the 1 h fallback.
    let huge = gate.record_refusal(HOST, 429, Some("123456789012345678901234567890")).unwrap();
    assert_eq!(huge - now, 7 * DAY_MS);
    // An unparsable value falls back to the level wait (level 9 here: capped at 24 h).
    assert_eq!(gate.record_refusal(HOST, 429, Some("soon")).unwrap() - now, 24 * 3_600_000);
    let state = gate.state(HOST).unwrap().unwrap();
    assert_eq!(state.wait_level, 9);
    assert_eq!(state.wait_reason.as_deref(), Some("status 429; refusal wait level 9"));
}

#[test]
fn a_running_wait_refuses_at_once_and_blocks_manual_starts() {
    let (gate, _, clock) = standard();
    let until = gate.record_refusal(HOST, 429, Some("600")).unwrap();
    let waiting = Refused::Waiting { until_ms: until, reason: "status 429; the site asked to wait 600 s".to_string() };
    let started = Instant::now();
    assert_eq!(gate.acquire(HOST, "page", NEVER).unwrap_err(), waiting);
    assert!(started.elapsed() < Duration::from_millis(200), "acquire slept through a refusal wait");
    assert_eq!(gate.try_acquire(HOST, "picture").unwrap_err(), TryAgain::Refused(waiting.clone()));
    assert_eq!(gate.check_manual(HOST), Err(waiting));
    assert_eq!(gate.check_manual("other.example"), Ok(()));
    clock.advance(Duration::from_secs(600));
    assert_eq!(gate.check_manual(HOST), Ok(()));
    drop(gate.try_acquire(HOST, "page").unwrap());
}

#[test]
fn success_after_a_passed_wait_resets_the_level() {
    let (gate, store, clock) = standard();
    gate.record_refusal(HOST, 403, None).unwrap();
    gate.record_refusal(HOST, 403, None).unwrap();
    gate.record_success(HOST).unwrap(); // wait still running: nothing changes
    assert_eq!(gate.state(HOST).unwrap().unwrap().wait_level, 2);
    clock.advance(3 * HOUR);
    gate.record_success(HOST).unwrap();
    let saved = store.rows.lock().unwrap()[HOST].clone();
    assert_eq!((saved.wait_level, saved.wait_until_ms, saved.wait_reason, saved.wait_status), (0, None, None, None));
    assert_eq!(gate.record_refusal(HOST, 403, None).unwrap() - clock.wall_ms(), 3_600_000);
    gate.record_success("never.example").unwrap();
    assert!(store.rows.lock().unwrap().get("never.example").is_none(), "nothing to clear saves nothing");
}

#[test]
fn store_failures_grant_nothing() {
    let (gate, store, _) = setup(limits(0, 0, 100), limits(0, 0, 100));
    store.fail_save.store(true, Ordering::SeqCst);
    assert_eq!(gate.acquire(HOST, "page", NEVER).unwrap_err(), Refused::Store("disk full".to_string()));
    assert_eq!(gate.record_refusal(HOST, 429, None), Err("disk full".to_string()));
    store.fail_save.store(false, Ordering::SeqCst);
    drop(gate.try_acquire(HOST, "page").expect("a failed save left the host in flight"));
    store.fail_load.store(true, Ordering::SeqCst);
    assert_eq!(gate.try_acquire(HOST, "page").unwrap_err(), TryAgain::Refused(Refused::Store("load failed".to_string())));
    assert_eq!(gate.check_manual(HOST), Err(Refused::Store("load failed".to_string())));
    assert_eq!(gate.state(HOST), Err("load failed".to_string()));
}

#[test]
fn unknown_class_is_refused() {
    let (gate, _, _) = standard();
    assert_eq!(gate.acquire(HOST, "video", NEVER).unwrap_err(), Refused::UnknownClass("video".to_string()));
}

#[test]
fn a_wait_stored_by_a_clock_that_went_back_is_cut_to_the_site_maximum() {
    let (gate, store, clock) = standard();
    let record = HostRecord { wait_until_ms: Some(NOON + 30 * DAY_MS), wait_level: 3, ..HostRecord::default() };
    store.save(HOST, &record).unwrap();
    let state = gate.state(HOST).unwrap().unwrap();
    assert_eq!(state.wait_until_ms, Some(NOON + 7 * DAY_MS));
    assert_eq!(store.rows.lock().unwrap()[HOST].wait_until_ms, Some(NOON + 30 * DAY_MS), "state saves nothing");
    assert!(matches!(gate.check_manual(HOST), Err(Refused::Waiting { until_ms, .. }) if until_ms == NOON + 7 * DAY_MS));
    assert_eq!(store.rows.lock().unwrap()[HOST].wait_until_ms, Some(NOON + 7 * DAY_MS), "the cut is kept");
    clock.advance(Duration::from_secs(7 * 86_400));
    drop(gate.try_acquire(HOST, "page").unwrap());
}

#[test]
fn a_new_gate_keeps_the_stored_interval_floor() {
    let (gate, store, clock) = standard();
    drop(gate.try_acquire(HOST, "page").unwrap());
    let restarted = Gate::new(config(limits(2000, 25, 2000), limits(1000, 25, 5000)), store.clone(), clock.clone());
    assert_eq!(after(restarted.try_acquire(HOST, "page")), Duration::from_secs(2));
    clock.advance(Duration::from_secs(2));
    drop(restarted.try_acquire(HOST, "page").unwrap());
    assert_eq!(store.rows.lock().unwrap()[HOST].next_allowed_ms, NOON + 4000);
}
