//! Re-decode two real operator blind reviews (leeseo WP-012) through the public API.
//!
//! Fixtures are copies of the workbench run files (letters and arm names only, no pictures):
//! - step 4, v7 vs v8: `runs/step4-v8/review/blind/answer-key-do-not-open.json` and
//!   `runs/step4-v8/review/operator-picks-2026-12-11.json`
//! - step 3, v4 vs v7: `runs/step3-v7/review/blind/answer-key-do-not-open.json` and
//!   `runs/step3-v7/review/blind/operator-picks-2026-12-05.json`
//!
//! The legacy key is `{"<n>": {"A": arm, "B": arm, "pair": "<item id>"}}`; the adapter below turns
//! it into a `ReviewSet` + `AnswerKey` in display order, turns the legacy picks into `CUIR1` text,
//! and runs parse -> fold -> tally.

use std::collections::BTreeMap;

use blind_review::*;
use serde_json::Value;

fn fixture(name: &str) -> Value {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))).unwrap()
}

/// `face-01-R0-s3` -> `face-01-R0`.
fn group_of(pair: &str) -> String {
    match pair.rsplit_once("-s") {
        Some((g, s)) if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) => g.to_string(),
        _ => pair.to_string(),
    }
}

fn legacy_set(id: &str, legacy_key: &Value) -> (ReviewSet, AnswerKey) {
    let map = legacy_key.as_object().unwrap();
    let mut ns: Vec<u32> = map.keys().map(|k| k.parse().unwrap()).collect();
    ns.sort();
    assert_eq!(ns, (1..=ns.len() as u32).collect::<Vec<_>>(), "legacy numbers are 1..n");
    let mut arm_ids: Vec<String> = Vec::new();
    let mut items = Vec::new();
    let mut key_items = Vec::new();
    let mut groups: Vec<String> = Vec::new();
    for n in ns {
        let e = &map[&n.to_string()];
        let pair = e["pair"].as_str().unwrap().to_string();
        let group = group_of(&pair);
        if !groups.contains(&group) {
            groups.push(group.clone());
        }
        let mut slots = BTreeMap::new();
        for letter in ['A', 'B'] {
            let arm = e[letter.to_string()].as_str().unwrap().to_string();
            if !arm_ids.contains(&arm) {
                arm_ids.push(arm.clone());
            }
            slots.insert(letter, KeySlot { arm, image: format!("legacy/{n}-{letter}") });
        }
        items.push(Item { n, id: pair.clone(), group, reference: None, seed: None });
        key_items.push(KeyItem { n, id: pair, slots });
    }
    arm_ids.sort();
    let mut set = ReviewSet {
        schema: SET_SCHEMA.into(),
        id: id.into(),
        title: String::new(),
        question: "Which one is her?".into(),
        slots: slot_letters(2),
        groups,
        order: Order::AsListed,
        fingerprint: String::new(),
        items,
    };
    let mut key = AnswerKey {
        schema: KEY_SCHEMA.into(),
        set: id.into(),
        fingerprint: String::new(),
        shuffle_seed: 0,
        arms: arm_ids.into_iter().map(|a| Arm { label: a.clone(), id: a }).collect(),
        items: key_items,
    };
    let fp = fingerprint(&set, &key);
    set.fingerprint = fp.clone();
    key.fingerprint = fp;
    (set, key)
}

fn run(set: &ReviewSet, key: &AnswerKey, letters: &BTreeMap<u32, String>, origin: Origin, at: &str) -> (State, Tally) {
    let body: Vec<String> = letters.iter().map(|(n, l)| format!("{n}{l}")).collect();
    let text = format!("CUIR1 {} {}\n{}\n", set.id, set.fingerprint, body.join(" "));
    let parsed = parse_result_text(set, &text, origin, at).expect("legacy picks parse");
    assert!(parsed.fingerprint_checked);
    assert!(parsed.missing.is_empty(), "missing {:?}", parsed.missing);
    let mut events = parsed.events;
    events.push(Event::Reveal { origin: Origin::Agent, at: at.into() });
    let state = fold(set, &events);
    assert!(state.invalid.is_empty());
    let rule = Rule {
        min_wins_overall: Some(Threshold { wins: 24, of: 32 }),
        min_wins_per_group: Some(Threshold { wins: 7, of: 8 }),
    };
    let t = tally(set, key, &state, Some(&rule)).unwrap();
    (state, t)
}

fn wins(g: &GroupTally, arm: &str) -> u32 {
    g.wins.iter().find(|w| w.arm == arm).unwrap().wins
}

fn group<'a>(t: &'a Tally, id: &str) -> &'a GroupTally {
    t.groups.iter().find(|g| g.id == id).unwrap_or_else(|| panic!("group {id}"))
}

#[test]
fn step4_v7_vs_v8_picks_2026_12_11() {
    let (set, key) = legacy_set("wp012-step4-v8-blind", &fixture("step4-v8-answer-key.json"));
    let picks = fixture("step4-v8-operator-picks-2026-12-11.json");
    let mut letters = BTreeMap::new();
    for p in picks["picks"].as_array().unwrap() {
        let n = p["pair"].as_u64().unwrap() as u32;
        let letter = p["pick"].as_str().unwrap().to_string();
        // The legacy file's own decoding must agree with the key through this adapter.
        let decoded = key.arm_at(n, letter.chars().next().unwrap()).unwrap();
        assert_eq!(decoded, p["winner"].as_str().unwrap(), "item {n}");
        assert_eq!(key.item(n).unwrap().id, p["key"].as_str().unwrap());
        letters.insert(n, letter);
    }
    assert_eq!(letters.len(), 32);
    let raw_a = letters.values().filter(|l| *l == "A").count() as u32;

    let (state, t) = run(&set, &key, &letters, Origin::Paper, "2026-12-11T12:00:00Z");
    assert_eq!(state.answered(), 32);
    assert_eq!(set.groups, ["face-01-R0", "face-01-R5", "face-10-R0", "face-10-R5"]);

    assert_eq!((t.overall.n, t.overall.decisive, t.overall.unanswered), (32, 32, 0));
    assert_eq!((wins(&t.overall, "v7"), wins(&t.overall, "v8")), (18, 14));
    for (g, v7, v8) in [("face-01-R0", 6, 2), ("face-01-R5", 4, 4), ("face-10-R0", 6, 2), ("face-10-R5", 2, 6)] {
        let gt = group(&t, g);
        assert_eq!((wins(gt, "v7"), wins(gt, "v8")), (v7, v8), "{g}");
    }
    assert_eq!(picks["per_column"]["face-10-R5"]["v8"], 6);
    assert_eq!(picks["v8_total"], 14);

    let l = t.overall.leader.as_ref().unwrap();
    assert_eq!((l.arm.as_str(), l.wins, l.runner_up_wins), ("v7", 18, 14));
    assert!((t.overall.p_leader_vs_runner_up.unwrap() - 0.29830744792707264).abs() < 1e-12);
    assert!(group(&t, "face-01-R5").leader.is_none());
    assert!((group(&t, "face-01-R0").p_leader_vs_runner_up.unwrap() - 37.0 / 256.0).abs() < 1e-12);

    assert_eq!(t.slots.counts[&'A'], raw_a);
    assert_eq!(t.slots.counts[&'A'] + t.slots.counts[&'B'], 32);

    // WP-012 rule (7 of 8 per column, 24 of 32 overall): not met anywhere.
    let r = t.rule.as_ref().unwrap();
    assert!(r.overall.as_ref().unwrap().met_by.is_empty());
    assert!(r.groups.iter().all(|g| g.met_by.is_empty() && g.n_matches));
}

#[test]
fn step3_v4_vs_v7_picks_2026_12_05() {
    let (set, key) = legacy_set("wp012-step3-v7-blind", &fixture("step3-v7-answer-key.json"));
    let picks = fixture("step3-v7-operator-picks-2026-12-05.json");
    let mut letters = BTreeMap::new();
    for (n, l) in picks["picks"].as_object().unwrap() {
        let n: u32 = n.parse().unwrap();
        let letter = l.as_str().unwrap().to_string();
        let decoded = key.arm_at(n, letter.chars().next().unwrap()).unwrap();
        assert_eq!(decoded, picks["decoded"][n.to_string()].as_str().unwrap(), "item {n}");
        letters.insert(n, letter);
    }
    assert_eq!(letters.len(), 32);

    let (_, t) = run(&set, &key, &letters, Origin::Paper, "2026-12-05T12:00:00Z");
    assert_eq!((wins(&t.overall, "v7"), wins(&t.overall, "v4")), (20, 12));
    assert_eq!(picks["all"]["v7"], 20);
    // The legacy tally's four columns, in key order (labels there are prose, e.g. "face-01 R0 (studio, old prompt)").
    for (g, v7, v4) in [("face-01-R0", 7, 1), ("face-01-R5", 6, 2), ("face-10-R0", 5, 3), ("face-10-R5", 2, 6)] {
        let gt = group(&t, g);
        assert_eq!((wins(gt, "v7"), wins(gt, "v4")), (v7, v4), "{g}");
    }
    assert!((t.overall.p_leader_vs_runner_up.unwrap() - 0.10766357486136258).abs() < 1e-12);
    let r = t.rule.as_ref().unwrap();
    assert!(r.overall.as_ref().unwrap().met_by.is_empty());
    // 7 of 8: face-01-R0 reaches it for v7.
    let met: Vec<(&str, &[String])> = r.groups.iter().map(|g| (g.scope.as_str(), g.met_by.as_slice())).collect();
    assert_eq!(met[0], ("face-01-R0", &["v7".to_string()][..]));
    assert!(met[1..].iter().all(|(_, m)| m.is_empty()));
}
