use std::collections::BTreeMap;

use blind_review::*;

fn arms(ids: &[&str]) -> Vec<Arm> {
    ids.iter().map(|a| Arm { id: a.to_string(), label: format!("{a} label") }).collect()
}

/// `groups` groups of `per_group` items, every arm in every item, pictures named after the arm.
fn input(arm_ids: &[&str], groups: usize, per_group: usize, seed: u64, order: Order) -> SetInput {
    let mut items = Vec::new();
    for g in 0..groups {
        for s in 0..per_group {
            let id = format!("g{g}-s{s}");
            items.push(ItemInput {
                id: id.clone(),
                group: format!("g{g}"),
                reference: Some(format!("refs/g{g}.jpg")),
                seed: Some(1000 + s as u64),
                candidates: arm_ids
                    .iter()
                    .map(|a| Candidate { arm: a.to_string(), image: format!("out/{a}/{id}.png") })
                    .collect(),
            });
        }
    }
    SetInput {
        id: "test-set".into(),
        title: "test".into(),
        question: "Which one is her?".into(),
        arms: arms(arm_ids),
        items,
        shuffle_seed: seed,
        order,
    }
}

fn pick(item: u32, choice: Choice) -> Event {
    Event::Pick { item, choice, note: None, origin: Origin::Gui, at: "2026-12-11T10:00:00Z".into(), after_reveal: false }
}

fn undo() -> Event {
    Event::Undo { origin: Origin::Gui, at: "2026-12-11T10:00:00Z".into(), after_reveal: false }
}

fn reveal() -> Event {
    Event::Reveal { origin: Origin::Gui, at: "2026-12-11T11:00:00Z".into() }
}

/// Slot letter that holds `arm` in item `n`.
fn slot_of(key: &AnswerKey, n: u32, arm: &str) -> char {
    *key.item(n).unwrap().slots.iter().find(|(_, s)| s.arm == arm).unwrap().0
}

// ---------- set, shuffle, fingerprint ----------

#[test]
fn shuffle_is_deterministic() {
    let inp = input(&["v7", "v8"], 4, 8, 20261211, Order::Interleave);
    let (s1, k1) = build(&inp).unwrap();
    let (s2, k2) = build(&inp).unwrap();
    assert_eq!(s1, s2);
    assert_eq!(k1, k2);
    let (s3, k3) = build(&SetInput { shuffle_seed: 20261212, ..inp.clone() }).unwrap();
    assert_ne!(k1.items, k3.items, "another seed must give another slot order");
    assert_ne!(s1.fingerprint, s3.fingerprint);
}

#[test]
fn slot_order_does_not_depend_on_list_position() {
    let inp = input(&["a1", "a2", "a3"], 2, 5, 9, Order::AsListed);
    let (_, k1) = build(&inp).unwrap();
    let mut rev = inp.clone();
    rev.items.reverse();
    let (_, k2) = build(&rev).unwrap();
    for item in &k1.items {
        let other = k2.items.iter().find(|k| k.id == item.id).unwrap();
        assert_eq!(item.slots, other.slots, "item {}", item.id);
    }
}

#[test]
fn every_arm_lands_in_every_slot_about_equally() {
    let ids = ["a", "b", "c", "d", "e"];
    let (set, key) = build(&input(&ids, 1, 1000, 77, Order::AsListed)).unwrap();
    assert_eq!(set.slots, vec!['A', 'B', 'C', 'D', 'E']);
    let mut counts: BTreeMap<(char, String), u32> = BTreeMap::new();
    for k in &key.items {
        assert_eq!(k.slots.len(), 5);
        let mut seen: Vec<&str> = k.slots.values().map(|s| s.arm.as_str()).collect();
        seen.sort();
        assert_eq!(seen, ids, "each item holds every arm exactly once");
        for (c, s) in &k.slots {
            *counts.entry((*c, s.arm.clone())).or_default() += 1;
        }
    }
    // Expected 200 per (slot, arm); 4.5 sd of Bin(1000, 0.2) is ~57.
    for ((c, a), n) in counts {
        assert!((143..=257).contains(&n), "slot {c} arm {a}: {n}");
    }
}

#[test]
fn fingerprint_is_stable_and_sensitive() {
    let inp = input(&["v7", "v8"], 2, 3, 42, Order::Interleave);
    let (set, key) = build(&inp).unwrap();
    // Pinned: changes only when the hash, the shuffle or the encoding changes (a breaking change).
    assert_eq!(set.fingerprint, "2fa63a36");
    assert_eq!(set.fingerprint.len(), 8);
    assert_eq!(key.fingerprint, set.fingerprint);
    assert_eq!(fingerprint(&set, &key), set.fingerprint);
    assert!(key.matches(&set));

    let reworded = SetInput { title: "other title".into(), question: "other".into(), ..inp.clone() };
    assert_eq!(build(&reworded).unwrap().0.fingerprint, set.fingerprint, "wording does not change it");

    let mut other_picture = inp.clone();
    other_picture.items[0].candidates[0].image = "out/v7/redo.png".into();
    assert_ne!(build(&other_picture).unwrap().0.fingerprint, set.fingerprint);

    let mut other_ref = inp.clone();
    other_ref.items[1].reference = None;
    assert_ne!(build(&other_ref).unwrap().0.fingerprint, set.fingerprint);

    let mut tampered = key.clone();
    let k0 = &mut tampered.items[0];
    let a = k0.slots.get(&'A').unwrap().clone();
    let b = k0.slots.get(&'B').unwrap().clone();
    k0.slots.insert('A', b);
    k0.slots.insert('B', a);
    assert!(!tampered.matches(&set), "an edited key no longer matches");
}

#[test]
fn display_orders() {
    let inp = input(&["x", "y"], 3, 2, 5, Order::Interleave);
    let (set, _) = build(&inp).unwrap();
    let ids: Vec<&str> = set.items.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(ids, ["g0-s0", "g1-s0", "g2-s0", "g0-s1", "g1-s1", "g2-s1"]);
    assert_eq!(set.groups, ["g0", "g1", "g2"]);
    assert!(set.items.iter().enumerate().all(|(i, it)| it.n == i as u32 + 1));

    let (listed, _) = build(&SetInput { order: Order::AsListed, ..inp.clone() }).unwrap();
    let ids: Vec<&str> = listed.items.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(ids, ["g0-s0", "g0-s1", "g1-s0", "g1-s1", "g2-s0", "g2-s1"]);

    let (r1, _) = build(&SetInput { order: Order::Random, ..inp.clone() }).unwrap();
    let (r2, _) = build(&SetInput { order: Order::Random, ..inp.clone() }).unwrap();
    assert_eq!(r1.items, r2.items);
    let mut sorted: Vec<&str> = r1.items.iter().map(|i| i.id.as_str()).collect();
    sorted.sort();
    assert_eq!(sorted, ["g0-s0", "g0-s1", "g1-s0", "g1-s1", "g2-s0", "g2-s1"]);
}

#[test]
fn public_view_holds_no_arm_names_or_candidate_refs() {
    let (set, key) = build(&input(&["lora-alpha", "lora-beta", "lora-gamma"], 2, 4, 1, Order::Interleave)).unwrap();
    let public = serde_json::to_string(&set).unwrap();
    for a in ["lora-alpha", "lora-beta", "lora-gamma", "out/"] {
        assert!(!public.contains(a), "set.json leaks {a}: {public}");
    }
    let plan = serde_json::to_string(&cell_plan(&set)).unwrap();
    assert!(!plan.contains("lora-") && !plan.contains("out/"), "{plan}");
    let secret = serde_json::to_string(&key).unwrap();
    assert!(secret.contains("lora-alpha"));
}

#[test]
fn build_rejects_bad_input() {
    let ok = input(&["a", "b"], 1, 2, 1, Order::AsListed);
    let err = |f: &dyn Fn(&mut SetInput)| {
        let mut i = ok.clone();
        f(&mut i);
        build(&i).unwrap_err()
    };
    assert_eq!(err(&|i| i.arms.truncate(1)), BuildError::TooFewArms(1));
    let many: Vec<String> = (0..27).map(|i| format!("arm{i}")).collect();
    let many_refs: Vec<&str> = many.iter().map(String::as_str).collect();
    assert_eq!(build(&input(&many_refs, 1, 1, 1, Order::AsListed)).unwrap_err(), BuildError::TooManyArms(27));
    let all26: Vec<&str> = many_refs[..26].to_vec();
    let (s26, _) = build(&input(&all26, 1, 1, 1, Order::AsListed)).unwrap();
    assert_eq!(s26.slots.last(), Some(&'Z'));
    assert_eq!(err(&|i| i.arms[1].id = "a".into()), BuildError::DuplicateArm("a".into()));
    assert_eq!(err(&|i| i.id = "has space".into()), BuildError::WhitespaceInSetId("has space".into()));
    assert_eq!(err(&|i| i.items[1].id = "g0-s0".into()), BuildError::DuplicateItem("g0-s0".into()));
    assert_eq!(
        err(&|i| {
            i.items[0].candidates.pop();
        }),
        BuildError::MissingArm { item: "g0-s0".into(), arm: "b".into() }
    );
    assert_eq!(
        err(&|i| i.items[0].candidates[1].arm = "zz".into()),
        BuildError::UnknownArm { item: "g0-s0".into(), arm: "zz".into() }
    );
    assert_eq!(
        err(&|i| i.items[0].candidates[1].arm = "a".into()),
        BuildError::DuplicateCandidate { item: "g0-s0".into(), arm: "a".into() }
    );
    assert_eq!(err(&|i| i.items.clear()), BuildError::NoItems);
}

#[test]
fn json_round_trip() {
    let (set, key) = build(&input(&["v7", "v8", "v9"], 2, 2, 3, Order::Interleave)).unwrap();
    let s: ReviewSet = serde_json::from_str(&serde_json::to_string_pretty(&set).unwrap()).unwrap();
    let k: AnswerKey = serde_json::from_str(&serde_json::to_string_pretty(&key).unwrap()).unwrap();
    assert_eq!(s, set);
    assert_eq!(k, key);
    assert!(k.matches(&s));

    let line = r#"{"kind":"pick","item":5,"choice":"B","origin":"phone","at":"2026-12-11T14:02:11Z","after_reveal":false}"#;
    let e: Event = serde_json::from_str(line).unwrap();
    assert_eq!(serde_json::to_string(&e).unwrap(), line);
    let tie: Event =
        serde_json::from_str(r#"{"kind":"pick","item":1,"choice":"tie","origin":"gui","at":"t"}"#).unwrap();
    assert!(matches!(tie, Event::Pick { choice: Choice::Tie, after_reveal: false, .. }));
    assert!(serde_json::from_str::<Event>(r#"{"kind":"pick","item":1,"choice":"AB","origin":"gui","at":"t"}"#).is_err());
    assert!(serde_json::from_str::<Event>(r#"{"kind":"pick","item":1,"choice":"A","origin":"fax","at":"t"}"#).is_err());
}

// ---------- fold ----------

#[test]
fn fold_latest_wins_and_undo() {
    let (set, _) = build(&input(&["v7", "v8"], 1, 4, 1, Order::AsListed)).unwrap();
    let mut with_note = pick(2, Choice::Slot('A'));
    if let Event::Pick { note, .. } = &mut with_note {
        *note = Some("first look".into());
    }
    let events = vec![
        pick(1, Choice::Slot('A')),
        pick(1, Choice::Slot('B')), // latest wins
        with_note,
        undo(), // removes item 2's pick and its note
        pick(3, Choice::Tie),
        pick(4, Choice::None),
        Event::Note { item: 3, text: "can't tell".into(), origin: Origin::Gui, at: "t".into(), after_reveal: false },
        Event::SetNote { text: "v8 reads older".into(), origin: Origin::Gui, at: "t".into(), after_reveal: false },
    ];
    let st = fold(&set, &events);
    assert_eq!(st.choice(1), Some(Choice::Slot('B')));
    assert_eq!(st.choice(2), None);
    assert_eq!(st.items[&2].note, None);
    assert_eq!(st.choice(3), Some(Choice::Tie));
    assert_eq!(st.items[&3].note.as_deref(), Some("can't tell"));
    assert_eq!(st.choice(4), Some(Choice::None));
    assert_eq!(st.set_note.as_deref(), Some("v8 reads older"));
    assert_eq!(st.answered(), 3);
    let s = status(&set, &st);
    assert_eq!((s.total, s.answered, s.open.clone(), s.revealed), (4, 3, vec![2], false));

    // Two undos in a row pop two picks; an undo with nothing left is counted, not an error.
    let st = fold(&set, &[pick(1, Choice::Slot('A')), pick(1, Choice::Slot('B')), undo(), undo(), undo()]);
    assert_eq!(st.choice(1), None);
    assert_eq!(st.ignored_undos, 1);
    let st = fold(&set, &[pick(1, Choice::Slot('A')), pick(1, Choice::Slot('B')), undo()]);
    assert_eq!(st.choice(1), Some(Choice::Slot('A')), "undo restores the previous pick");
}

#[test]
fn fold_after_reveal_is_kept_but_not_counted() {
    let (set, key) = build(&input(&["v7", "v8"], 1, 3, 1, Order::AsListed)).unwrap();
    let a1 = slot_of(&key, 1, "v7");
    let b1 = slot_of(&key, 1, "v8");
    let mut flagged = pick(2, Choice::Slot('A'));
    flagged.mark_after_reveal(true);
    let events = vec![
        pick(1, Choice::Slot(a1)),
        reveal(),
        pick(1, Choice::Slot(b1)), // after the reveal event
        undo(),                    // after reveal: removes only the after-reveal pick
        undo(),                    // nothing after reveal left: ignored, the pre-reveal pick stays
        flagged,                   // flagged by the host
    ];
    let st = fold(&set, &events);
    assert!(st.revealed);
    assert_eq!(st.revealed_at.as_deref(), Some("2026-12-11T11:00:00Z"));
    assert_eq!(st.choice(1), Some(Choice::Slot(a1)));
    assert_eq!(st.items[&1].after_reveal_choice, None);
    assert_eq!(st.ignored_undos, 1);
    assert_eq!(st.choice(2), None);
    assert_eq!(st.items[&2].after_reveal_choice, Some(Choice::Slot('A')));
    assert_eq!(st.after_reveal_picks, 1);
    let t = tally(&set, &key, &st, None).unwrap();
    assert_eq!(t.overall.answered, 1);
    assert_eq!(t.overall.wins[0], ArmWins { arm: "v7".into(), wins: 1 });
    assert_eq!(t.after_reveal_picks, 1);
}

#[test]
fn fold_lists_invalid_events() {
    let (set, _) = build(&input(&["v7", "v8"], 1, 2, 1, Order::AsListed)).unwrap();
    let st = fold(&set, &[pick(3, Choice::Slot('A')), pick(1, Choice::Slot('C')), pick(2, Choice::Slot('B'))]);
    assert_eq!(st.invalid, vec![0, 1]);
    assert_eq!(st.choice(2), Some(Choice::Slot('B')));
    assert_eq!(st.answered(), 1);
}

// ---------- grammar ----------

#[test]
fn grammar_parses_header_picks_and_notes() {
    let (set, _) = build(&input(&["v7", "v8"], 2, 3, 1, Order::Interleave)).unwrap();
    let text = format!(
        "CUIR1 test-set {}\n1A 2b, 3T;4n 5A\nn5: eyes too round, nose ok\n6= set: v8 reads older\n",
        set.fingerprint.to_uppercase()
    );
    let p = parse_result_text(&set, &text, Origin::Phone, "2026-12-11T15:30:02Z").unwrap();
    assert!(p.fingerprint_checked);
    assert!(p.missing.is_empty());
    assert!(p.warnings.is_empty());
    let st = fold(&set, &p.events);
    assert_eq!(st.choice(1), Some(Choice::Slot('A')));
    assert_eq!(st.choice(2), Some(Choice::Slot('B')));
    assert_eq!(st.choice(3), Some(Choice::Tie));
    assert_eq!(st.choice(4), Some(Choice::None));
    assert_eq!(st.choice(6), Some(Choice::Tie));
    assert_eq!(st.items[&5].note.as_deref(), Some("eyes too round, nose ok"));
    assert_eq!(st.set_note.as_deref(), Some("v8 reads older"));
    assert_eq!(st.items[&1].origin, Some(Origin::Phone));

    // Header with fingerprint only, picks on the same line.
    let p = parse_result_text(&set, &format!("CUIR1 {} 1A 2B", set.fingerprint), Origin::Chat, "t").unwrap();
    assert!(p.fingerprint_checked);
    assert_eq!(p.missing, vec![3, 4, 5, 6]);

    // Free text without header: accepted with a warning.
    let p = parse_result_text(&set, "1A 2B 3T 4N", Origin::Chat, "t").unwrap();
    assert!(!p.fingerprint_checked);
    assert!(p.warnings.iter().any(|w| w.contains("not checked")));
}

/// A fingerprint of digits ending in a letter ("2688070d", leeseo step 5, 2026-12-11) also reads as a pick
/// ("item 2688070, choice D"); in the header it must count as the fingerprint, with or without the set id.
#[test]
fn grammar_reads_a_pick_shaped_fingerprint_in_the_header() {
    let (mut set, _) = build(&input(&["v4", "v7", "v8"], 2, 3, 1, Order::Interleave)).unwrap();
    set.fingerprint = "2688070d".into();
    for text in [format!("CUIR1 {} 2688070d\n1A 2B", set.id), "CUIR1 2688070d\n1A 2B".to_string(), "CUIR1 2688070D 1A 2B".to_string()] {
        let p = parse_result_text(&set, &text, Origin::Phone, "t").unwrap_or_else(|e| panic!("{text:?}: {e:?}"));
        assert!(p.fingerprint_checked, "{text:?}");
        let st = fold(&set, &p.events);
        assert_eq!(st.choice(1), Some(Choice::Slot('A')));
        assert_eq!(st.choice(2), Some(Choice::Slot('B')));
    }
    // The round trip the phone page and result_text use.
    let st = fold(&set, &parse_result_text(&set, "1A 2B", Origin::Phone, "t").unwrap().events);
    let again = parse_result_text(&set, &result_text(&set, &st), Origin::Phone, "t").unwrap();
    assert!(again.fingerprint_checked);
}

#[test]
fn grammar_reports_precise_errors() {
    let (set, _) = build(&input(&["v7", "v8"], 2, 2, 1, Order::Interleave)).unwrap();
    let errs = |t: &str| parse_result_text(&set, t, Origin::Chat, "t").unwrap_err();

    assert_eq!(
        errs("1A 5B"),
        vec![GrammarError::UnknownItem { line: 1, token: "5B".into(), item: 5, items: 4 }]
    );
    assert_eq!(
        errs("1A\n2C"),
        vec![GrammarError::LetterBeyondArms { line: 2, token: "2C".into(), letter: 'C', last_slot: 'B' }]
    );
    assert_eq!(
        errs("1A 2B\n1B"),
        vec![GrammarError::Duplicate { line: 2, token: "1B".into(), item: 1, first_line: 1 }]
    );
    assert_eq!(
        errs("CUIR1 deadbeef 1A"),
        vec![GrammarError::FingerprintMismatch { expected: set.fingerprint.clone(), found: "deadbeef".into() }]
    );
    assert_eq!(
        errs(&format!("CUIR1 other-set {} 1A", set.fingerprint)),
        vec![GrammarError::SetMismatch { expected: "test-set".into(), found: "other-set".into() }]
    );
    assert_eq!(errs("CUIR1\n1A"), vec![GrammarError::MissingFingerprint { line: 1 }]);
    assert_eq!(errs("1A CUIR1 x"), vec![GrammarError::HeaderNotFirst { line: 1 }, GrammarError::Unrecognised { line: 1, token: "x".into() }]);
    assert_eq!(errs("CUIR2 x"), vec![GrammarError::UnsupportedHeader { line: 1, token: "CUIR2".into() }, GrammarError::Unrecognised { line: 1, token: "x".into() }]);
    assert_eq!(errs("1A A2 …"), vec![
        GrammarError::Unrecognised { line: 1, token: "A2".into() },
        GrammarError::Unrecognised { line: 1, token: "…".into() },
    ]);
    assert_eq!(errs("n9: hi"), vec![GrammarError::UnknownItem { line: 1, token: "n9:".into(), item: 9, items: 4 }]);
    assert_eq!(errs("1A n1:"), vec![GrammarError::EmptyNote { line: 1, token: "n1:".into() }]);
    assert_eq!(errs("n1: a\nn1: b"), vec![GrammarError::DuplicateNote { line: 2, item: 1, first_line: 1 }]);
    assert_eq!(errs("set: a\nset: b"), vec![GrammarError::DuplicateSetNote { line: 2, first_line: 1 }]);
    assert_eq!(errs("  \n "), vec![GrammarError::NothingFound]);
    // Several errors are all reported, and nothing is imported.
    assert_eq!(errs("9A 1C 1A 1B").len(), 3);
}

#[test]
fn grammar_round_trips_result_text() {
    let (set, _) = build(&input(&["v7", "v8", "v9"], 3, 5, 8, Order::Interleave)).unwrap();
    let mut events = Vec::new();
    for n in 1..=15u32 {
        if n == 7 {
            continue; // left open
        }
        let c = match n % 5 {
            0 => Choice::Tie,
            1 => Choice::None,
            2 => Choice::Slot('A'),
            3 => Choice::Slot('B'),
            _ => Choice::Slot('C'),
        };
        events.push(pick(n, c));
    }
    events.push(Event::Note { item: 4, text: "hair gives\nit away".into(), origin: Origin::Gui, at: "t".into(), after_reveal: false });
    events.push(Event::SetNote { text: "v9 too smooth".into(), origin: Origin::Gui, at: "t".into(), after_reveal: false });
    let st = fold(&set, &events);
    let text = result_text(&set, &st);
    assert!(text.starts_with(&format!("CUIR1 test-set {}\n", set.fingerprint)), "{text}");
    let p = parse_result_text(&set, &text, Origin::Phone, "t").unwrap();
    assert_eq!(p.missing, vec![7]);
    let back = fold(&set, &p.events);
    for n in 1..=15u32 {
        assert_eq!(back.choice(n), st.choice(n), "item {n}");
    }
    assert_eq!(back.items[&4].note.as_deref(), Some("hair gives it away"));
    assert_eq!(back.set_note.as_deref(), Some("v9 too smooth"));
}

#[test]
fn grammar_with_many_arms_uses_symbols_for_tie_and_none() {
    let ids: Vec<String> = (0..20).map(|i| format!("arm{i}")).collect();
    let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
    let (set, _) = build(&input(&refs, 1, 4, 2, Order::AsListed)).unwrap();
    assert!(set.has_slot('N') && set.has_slot('T'));
    let p = parse_result_text(&set, "1N 2T 3= 4-", Origin::Chat, "t").unwrap();
    let st = fold(&set, &p.events);
    assert_eq!(st.choice(1), Some(Choice::Slot('N')));
    assert_eq!(st.choice(2), Some(Choice::Slot('T')));
    assert_eq!(st.choice(3), Some(Choice::Tie));
    assert_eq!(st.choice(4), Some(Choice::None));
    let text = result_text(&set, &st);
    assert!(text.contains("1N 2T 3= 4-"), "{text}");
    let errs = parse_result_text(&set, "1U", Origin::Chat, "t").unwrap_err();
    assert_eq!(errs, vec![GrammarError::LetterBeyondArms { line: 1, token: "1U".into(), letter: 'U', last_slot: 'T' }]);
}

// ---------- tally ----------

#[test]
fn binomial_known_values() {
    let close = |a: f64, b: f64| (a - b).abs() < 1e-12;
    assert!(close(binomial_upper_tail(7, 8, 0.5), 9.0 / 256.0));
    assert!(close(binomial_upper_tail(6, 8, 0.5), 37.0 / 256.0));
    assert!(close(binomial_upper_tail(4, 8, 0.5), 163.0 / 256.0));
    assert!(close(binomial_upper_tail(24, 32, 0.5), 0.0035001833457499743));
    assert!(close(binomial_upper_tail(0, 8, 0.5), 1.0));
    assert!(close(binomial_upper_tail(9, 8, 0.5), 0.0));
    // 1/3 chance: P(X >= 2 | n = 2) = 1/9.
    assert!(close(binomial_upper_tail(2, 2, 1.0 / 3.0), 1.0 / 9.0));
    assert!(close(binomial_two_sided(4, 8), 1.0));
    assert!(close(binomial_two_sided(8, 8), 2.0 / 256.0));
    assert!(close(binomial_two_sided(0, 8), 2.0 / 256.0));
}

#[test]
fn tally_two_arms_with_rule() {
    let (set, key) = build(&input(&["v7", "v8"], 2, 4, 11, Order::Interleave)).unwrap();
    // g0: v7 wins 3, one tie. g1: v8 wins 2, one none, one open.
    let mut ev = Vec::new();
    for it in &set.items {
        let c = match (it.group.as_str(), it.id.as_str()) {
            ("g0", "g0-s3") => Some(Choice::Tie),
            ("g0", _) => Some(Choice::Slot(slot_of(&key, it.n, "v7"))),
            ("g1", "g1-s0") | ("g1", "g1-s1") => Some(Choice::Slot(slot_of(&key, it.n, "v8"))),
            ("g1", "g1-s2") => Some(Choice::None),
            _ => None,
        };
        if let Some(c) = c {
            ev.push(pick(it.n, c));
        }
    }
    ev.push(reveal());
    let st = fold(&set, &ev);
    let rule = Rule { min_wins_overall: Some(Threshold { wins: 6, of: 8 }), min_wins_per_group: Some(Threshold { wins: 3, of: 4 }) };
    let t = tally(&set, &key, &st, Some(&rule)).unwrap();
    assert!(t.revealed);
    assert_eq!(t.arms, ["v7", "v8"]);
    assert_eq!(t.chance_share, 0.5);
    let o = &t.overall;
    assert_eq!((o.n, o.answered, o.unanswered, o.tie, o.none, o.decisive), (8, 7, 1, 1, 1, 5));
    assert_eq!(o.wins, vec![ArmWins { arm: "v7".into(), wins: 3 }, ArmWins { arm: "v8".into(), wins: 2 }]);
    let l = o.leader.as_ref().unwrap();
    assert_eq!((l.arm.as_str(), l.wins, l.runner_up.as_str(), l.runner_up_wins), ("v7", 3, "v8", 2));
    assert!((l.share - 0.6).abs() < 1e-12);
    assert!((o.p_leader_vs_runner_up.unwrap() - 0.5).abs() < 1e-12); // P(X>=3 | 5) = 16/32
    let g0 = &t.groups[0];
    assert_eq!((g0.id.as_str(), g0.decisive, g0.tie), ("g0", 3, 1));
    assert!((g0.p_leader_vs_runner_up.unwrap() - 0.125).abs() < 1e-12);
    let g1 = &t.groups[1];
    assert_eq!((g1.unanswered, g1.none, g1.leader.as_ref().unwrap().arm.as_str()), (1, 1, "v8"));
    assert!(!g1.none_at_least_half);
    // Slot bias counts every decisive pick by letter.
    assert_eq!(t.slots.decisive, 5);
    assert_eq!(t.slots.counts.values().sum::<u32>(), 5);
    assert!(t.slots.p_two_sided.is_some());
    // Rule: nobody reaches 6 of 8 overall; v7 reaches 3 of 4 in g0.
    let r = t.rule.as_ref().unwrap();
    let ov = r.overall.as_ref().unwrap();
    assert!(ov.met_by.is_empty() && ov.n_matches);
    assert_eq!(r.groups[0].met_by, ["v7"]);
    assert!(r.groups[1].met_by.is_empty());
    // No rule passed: none reported.
    assert!(tally(&set, &key, &st, None).unwrap().rule.is_none());
}

#[test]
fn tally_refuses_a_foreign_key() {
    let (set, _) = build(&input(&["v7", "v8"], 1, 2, 1, Order::AsListed)).unwrap();
    let (_, other_key) = build(&SetInput { id: "other-set".into(), ..input(&["v7", "v8"], 1, 2, 1, Order::AsListed) }).unwrap();
    let st = fold(&set, &[]);
    assert!(matches!(tally(&set, &other_key, &st, None), Err(TallyError::KeyMismatch { .. })));
}

#[test]
fn five_arms_a_to_e() {
    let ids = ["v4", "v5", "v6", "v7", "v8"];
    let (set, key) = build(&input(&ids, 2, 10, 2026, Order::Interleave)).unwrap();
    assert_eq!(set.slots, ['A', 'B', 'C', 'D', 'E']);
    // Every decisive pick goes to v7 except four to v8, one tie, one none.
    let mut ev = Vec::new();
    for it in &set.items {
        let c = match it.n {
            1..=4 => Choice::Slot(slot_of(&key, it.n, "v8")),
            5 => Choice::Tie,
            6 => Choice::None,
            _ => Choice::Slot(slot_of(&key, it.n, "v7")),
        };
        ev.push(pick(it.n, c));
    }
    let st = fold(&set, &ev);
    // Result text uses T and N here (only 5 slots).
    let text = result_text(&set, &st);
    assert!(text.contains("5T 6N"), "{text}");
    let t = tally(&set, &key, &st, Some(&Rule { min_wins_overall: Some(Threshold { wins: 12, of: 20 }), min_wins_per_group: None })).unwrap();
    assert!((t.chance_share - 0.2).abs() < 1e-12);
    let o = &t.overall;
    assert_eq!(o.decisive, 18);
    let wins: Vec<u32> = o.wins.iter().map(|w| w.wins).collect();
    assert_eq!(wins, [0, 0, 0, 14, 4]);
    let l = o.leader.as_ref().unwrap();
    assert_eq!((l.arm.as_str(), l.runner_up.as_str()), ("v7", "v8"));
    assert!((l.share - 14.0 / 18.0).abs() < 1e-12);
    // Leader vs runner-up over the 18 picks that went to them.
    assert!((o.p_leader_vs_runner_up.unwrap() - binomial_upper_tail(14, 18, 0.5)).abs() < 1e-15);
    assert_eq!(t.slots.counts.len(), 5);
    assert_eq!(t.slots.p_two_sided, None);
    assert!((t.slots.expected_share - 0.2).abs() < 1e-12);
    assert_eq!(t.rule.unwrap().overall.unwrap().met_by, ["v7"]);
    // Cell plan: her first, then A..E.
    let plan = cell_plan(&set);
    assert_eq!(plan.len(), 20);
    let labels: Vec<&str> = plan[0].cells.iter().map(|c| c.label.as_str()).collect();
    assert_eq!(labels, ["her", "A", "B", "C", "D", "E"]);
}

#[test]
fn tied_top_has_no_leader() {
    let (set, key) = build(&input(&["x", "y", "z"], 1, 4, 3, Order::AsListed)).unwrap();
    let ev = vec![
        pick(1, Choice::Slot(slot_of(&key, 1, "x"))),
        pick(2, Choice::Slot(slot_of(&key, 2, "y"))),
        pick(3, Choice::None),
        pick(4, Choice::None),
    ];
    let t = tally(&set, &key, &fold(&set, &ev), None).unwrap();
    assert!(t.overall.leader.is_none());
    assert_eq!(t.overall.top, ["x", "y"]);
    assert!((t.overall.p_leader_vs_runner_up.unwrap() - 0.75).abs() < 1e-12); // P(X>=1 | 2)
    assert!(t.overall.none_at_least_half);
}

// ---------- plan ----------

#[test]
fn cell_plan_public_and_backend() {
    let (set, key) = build(&input(&["v7", "v8"], 2, 3, 5, Order::Interleave)).unwrap();
    let public = cell_plan(&set);
    assert_eq!(public.len(), 6);
    let r = &public[0];
    assert_eq!((r.n, r.label.as_str(), r.item.as_str()), (1, "1", "g0-s0"));
    assert_eq!(r.cells[0].kind, CellKind::Reference);
    assert_eq!(r.cells[0].image.as_deref(), Some("refs/g0.jpg"));
    assert!(r.cells[1..].iter().all(|c| c.kind == CellKind::Slot && c.image.is_none()));

    let backend = cell_plan_with_images(&set, &key);
    for row in &backend {
        for c in &row.cells[1..] {
            let slot = c.slot.unwrap();
            assert_eq!(c.label, slot.to_string());
            assert_eq!(c.image.as_deref(), key.image_at(row.n, slot));
        }
    }
    let pages = cell_pages(&public, 4);
    assert_eq!(pages.iter().map(Vec::len).collect::<Vec<_>>(), [4, 2]);
    assert_eq!(cell_pages(&public, 0).len(), 6);
}
