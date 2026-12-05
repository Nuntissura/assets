use packet_flow::*;
use std::cmp::Ordering;

fn cur(status: &str) -> Current<'_> { Current { status, next: None, blocker: None, ask: None } }
fn get<'a>(edits: &'a [Edit], key: &str) -> Option<&'a Option<String>> {
    edits.iter().find(|(name, _)| *name == key).map(|(_, value)| value)
}
fn text(value: &str) -> Option<String> { Some(value.to_string()) }

#[test]
fn vocabulary_is_seven_exact_words_in_column_order() {
    let words: Vec<&str> = ORDER.iter().map(|s| s.as_str()).collect();
    assert_eq!(words, ["planned", "active", "review", "blocked", "parked", "done", "abandoned"]);
    for status in ORDER { assert_eq!(Status::parse(status.as_str()), Some(status)); }
    for outside in ["", "Active", " active", "todo", "in_progress", "paused", "superseded"] {
        assert_eq!(Status::parse(outside), None, "{outside:?}");
    }
    assert_eq!(Status::Review.label(), "Your turn");
}

#[test]
fn planned_and_active_need_nothing() {
    let edits = check_move(&cur("planned"), &MoveInput::to(Status::Active)).unwrap();
    assert_eq!(edits, vec![("status", text("active"))]);
}

#[test]
fn done_needs_pass_or_fail() {
    let mut input = MoveInput::to(Status::Done);
    assert!(check_move(&cur("active"), &input).is_err());
    input.verdict = Some("maybe");
    assert!(check_move(&cur("active"), &input).is_err());
    input.verdict = Some(" pass ");
    let edits = check_move(&cur("active"), &input).unwrap();
    assert_eq!(edits, vec![("status", text("done")), ("verdict", text("pass"))]);
}

#[test]
fn abandoned_needs_a_reason_and_records_it() {
    let mut input = MoveInput::to(Status::Abandoned);
    input.reason = Some("   ");
    assert!(check_move(&cur("active"), &input).is_err());
    input.reason = Some("superseded by WP-050");
    input.next = Some("ignored");
    let edits = check_move(&cur("active"), &input).unwrap();
    assert_eq!(get(&edits, "status"), Some(&text("abandoned")));
    assert_eq!(get(&edits, "verdict"), Some(&text("fail")));
    assert_eq!(get(&edits, "next"), Some(&text("Abandoned: superseded by WP-050")));
    assert_eq!(edits.len(), 3, "one edit per key: {edits:?}");
}

#[test]
fn review_needs_an_ask_and_blocked_needs_a_blocker() {
    assert!(check_move(&cur("active"), &MoveInput::to(Status::Review)).is_err());
    let mut input = MoveInput::to(Status::Review);
    input.ask = Some("Try 01.115 and say if tags save.");
    let edits = check_move(&cur("active"), &input).unwrap();
    assert_eq!(edits, vec![("status", text("review")), ("ask", text("Try 01.115 and say if tags save."))]);

    assert!(check_move(&cur("active"), &MoveInput::to(Status::Blocked)).is_err());
    let mut input = MoveInput::to(Status::Blocked);
    input.blocker = Some("GPU busy");
    let edits = check_move(&cur("active"), &input).unwrap();
    assert_eq!(edits, vec![("status", text("blocked")), ("blocker", text("GPU busy"))]);
}

#[test]
fn parked_needs_a_next_step_given_or_already_there() {
    assert!(check_move(&cur("active"), &MoveInput::to(Status::Parked)).is_err());
    let with_next = Current { status: "active", next: Some("17 close-up picks"), blocker: None, ask: None };
    let edits = check_move(&with_next, &MoveInput::to(Status::Parked)).unwrap();
    assert_eq!(edits, vec![("status", text("parked"))]);
    let mut input = MoveInput::to(Status::Parked);
    input.next = Some("resume after v8");
    let edits = check_move(&cur("active"), &input).unwrap();
    assert_eq!(edits, vec![("status", text("parked")), ("next", text("resume after v8"))]);
}

#[test]
fn leaving_review_blocked_and_closed_clears_their_fields() {
    let edits = check_move(&cur("review"), &MoveInput::to(Status::Active)).unwrap();
    assert_eq!(edits, vec![("status", text("active")), ("ask", None)]);
    let edits = check_move(&cur("blocked"), &MoveInput::to(Status::Active)).unwrap();
    assert_eq!(edits, vec![("status", text("active")), ("blocker", None)]);
    for closed in ["done", "abandoned"] {
        let edits = check_move(&cur(closed), &MoveInput::to(Status::Active)).unwrap();
        assert_eq!(edits, vec![("status", text("active")), ("verdict", None)], "{closed}");
    }
}

#[test]
fn answer_and_reject_are_one_write() {
    // Operator answers a Your-turn card: back to active with the answer as next.
    let mut input = MoveInput::to(Status::Active);
    input.next = Some("Operator: tags save, go on with R5.");
    let edits = check_move(&cur("review"), &input).unwrap();
    assert_eq!(edits, vec![("status", text("active")), ("ask", None), ("next", text("Operator: tags save, go on with R5."))]);
    // Reopening a done packet as failed-then-done keeps one verdict edit, the new one.
    let mut input = MoveInput::to(Status::Abandoned);
    input.reason = Some("wrong approach");
    let edits = check_move(&cur("done"), &input).unwrap();
    assert_eq!(get(&edits, "verdict"), Some(&text("fail")));
    assert_eq!(edits.iter().filter(|(key, _)| *key == "verdict").count(), 1);
}

#[test]
fn same_status_only_reorders_or_notes() {
    assert!(check_move(&cur("active"), &MoveInput::to(Status::Active)).is_err());
    let mut input = MoveInput::to(Status::Active);
    input.to_rank = Some(1500);
    assert_eq!(check_move(&cur("active"), &input).unwrap(), vec![("rank", text("1500"))]);
    // Staying in review keeps the ask: nothing is cleared, no new ask is demanded.
    let mut input = MoveInput::to(Status::Review);
    input.to_rank = Some(-5);
    assert_eq!(check_move(&cur("review"), &input).unwrap(), vec![("rank", text("-5"))]);
}

#[test]
fn a_status_outside_the_vocabulary_can_be_moved_out() {
    let mut input = MoveInput::to(Status::Parked);
    input.next = Some("decide later");
    input.to_rank = Some(2000);
    let edits = check_move(&cur("paused"), &input).unwrap();
    assert_eq!(edits, vec![("status", text("parked")), ("next", text("decide later")), ("rank", text("2000"))]);
}

#[test]
fn rank_midpoints_and_exhaustion() {
    assert_eq!(rank_between(None, None), Some(1000));
    assert_eq!(rank_between(Some(3000), None), Some(4000));
    assert_eq!(rank_between(None, Some(1000)), Some(500));
    assert_eq!(rank_between(None, Some(1)), None);
    assert_eq!(rank_between(None, Some(0)), None);
    assert_eq!(rank_between(Some(1000), Some(2000)), Some(1500));
    assert_eq!(rank_between(Some(1000), Some(1001)), None);
    assert_eq!(rank_between(Some(2000), Some(1000)), None);
    assert_eq!(rank_between(Some(i64::MAX), None), None);
    assert_eq!(renumber(3), vec![1000, 2000, 3000]);
    // Ten inserts at the same place always fit after a renumber.
    let (mut above, below) = (1000, 2000);
    for _ in 0..9 { above = rank_between(Some(above), Some(below)).unwrap(); assert!(above > 1000 && above < below); }
}

#[test]
fn column_order_ranked_first_then_newest() {
    let mut cards = vec![
        ("old-unranked", None, Some("2026-11-01")),
        ("second", Some(2000), Some("2026-10-01")),
        ("new-unranked", None, Some("2026-12-05")),
        ("first", Some(1000), None),
        ("undated", None, None),
    ];
    cards.sort_by(|a, b| column_order((a.1, a.2), (b.1, b.2)));
    let names: Vec<&str> = cards.iter().map(|card| card.0).collect();
    assert_eq!(names, ["first", "second", "new-unranked", "old-unranked", "undated"]);
    assert_eq!(column_order((Some(1), None), (Some(1), None)), Ordering::Equal);
}

#[test]
fn time_round_trips_and_rejects_junk() {
    assert_eq!(parse_rfc3339("1970-01-01T00:00:00Z"), Some(0));
    assert_eq!(parse_rfc3339("2026-12-05T14:30:00Z"), Some(1_796_481_000));
    assert_eq!(parse_rfc3339("2026-12-05T15:30:00+01:00"), Some(1_796_481_000));
    assert_eq!(parse_rfc3339("2026-12-05 14:30:00.250Z"), Some(1_796_481_000));
    assert_eq!(parse_rfc3339("2024-02-29T00:00:00Z").map(format_rfc3339_utc).as_deref(), Some("2024-02-29T00:00:00Z"));
    assert_eq!(format_rfc3339_utc(1_796_481_000), "2026-12-05T14:30:00Z");
    for junk in ["", "2026-12-05", "2026-12-05T14:30:00", "2026-02-30T00:00:00Z", "2026-13-01T00:00:00Z",
                 "2026-12-05T24:00:00Z", "2026-12-05T14:30:00+0100", "2026-12-05T14:30:00Zx", "soon"] {
        assert_eq!(parse_rfc3339(junk), None, "{junk:?}");
    }
}

#[test]
fn lease_free_held_stale() {
    let now = 1_796_481_000; // 2026-12-05T14:30:00Z
    assert_eq!(lease_state(None, None, now), Lease::Free);
    assert_eq!(lease_state(Some("  "), Some("2026-12-05T15:00:00Z"), now), Lease::Free);
    assert_eq!(lease_state(Some("codex"), Some("2026-12-05T15:00:00Z"), now),
        Lease::Held { by: "codex".into(), expires: "2026-12-05T15:00:00Z".into() });
    assert_eq!(lease_state(Some("codex"), Some("2026-12-05T14:30:00Z"), now),
        Lease::Stale { by: "codex".into(), expired: "2026-12-05T14:30:00Z".into() });
    assert_eq!(lease_state(Some("codex"), None, now), Lease::Stale { by: "codex".into(), expired: "".into() });
    assert_eq!(lease_state(Some("codex"), Some("later"), now), Lease::Stale { by: "codex".into(), expired: "later".into() });
    assert_eq!(claim_expiry(now, None), "2026-12-05T15:30:00Z");
    assert_eq!(claim_expiry(now, Some(0)), "2026-12-05T15:30:00Z");
    assert_eq!(claim_expiry(now, Some(15)), "2026-12-05T14:45:00Z");
    assert_eq!(DEFAULT_CHECKOUT_MINUTES, 60);
}

#[test]
fn claim_and_release_rules() {
    let held = Lease::Held { by: "codex".into(), expires: "2026-12-05T15:00:00Z".into() };
    let stale = Lease::Stale { by: "codex".into(), expired: "2026-12-05T13:00:00Z".into() };
    assert!(check_claim(&Lease::Free, "claude").is_ok());
    assert!(check_claim(&Lease::Free, " ").is_err());
    assert!(check_claim(&held, "codex").is_ok(), "renew");
    assert!(check_claim(&held, "claude").is_err());
    assert!(check_claim(&held, OPERATOR).is_err(), "a live checkout is released first, never overwritten");
    assert!(check_claim(&stale, "codex").is_ok());
    assert!(check_claim(&stale, OPERATOR).is_ok());
    assert!(check_claim(&stale, "claude").is_err(), "a stale checkout is never taken silently");
    assert!(check_release(&Lease::Free, "claude").is_ok());
    assert!(check_release(&held, "codex").is_ok());
    assert!(check_release(&held, OPERATOR).is_ok());
    assert!(check_release(&held, "claude").is_err());
    assert!(check_release(&stale, "claude").is_err());
}

#[test]
fn every_status_maps_onto_a_status_the_taskboard_asset_accepts() {
    let mapped: Vec<&str> = ORDER.iter().map(|s| taskboard_status(*s)).collect();
    assert_eq!(mapped, ["todo", "in_progress", "in_progress", "in_progress", "in_progress", "done", "done"]);
    for word in mapped { assert!(taskboard::status(word).is_ok(), "{word}"); }
    assert!(taskboard::status("review").is_err(), "the asset keeps its own three words");
}

#[test]
fn titles_and_texts_follow_the_taskboard_asset_limits() {
    assert!(check_title("Taskboard component").is_ok());
    assert!(check_title("  ").is_err());
    assert!(check_title("two\nlines").is_err());
    assert!(check_title(&"a".repeat(TITLE_MAX_BYTES + 1)).is_err());
    assert!(check_text(&"a".repeat(20_000)).is_ok());
    let long = "a".repeat(20_001);
    assert!(check_text(&long).is_err());
    let mut input = MoveInput::to(Status::Review);
    input.ask = Some(&long);
    assert_eq!(check_move(&cur("active"), &input).unwrap_err(), "That text is too long: 20000 bytes at most.");
}
