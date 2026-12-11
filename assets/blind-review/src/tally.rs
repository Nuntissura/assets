//! Tally after reveal: wins per arm per group and overall, ties, nones, the leader, binomial p,
//! slot bias and an optional rule the host stated before the review.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::events::{Choice, State};
use crate::key::AnswerKey;
use crate::set::ReviewSet;

pub const TALLY_SCHEMA: &str = "blind-review-tally/1";

/// "At least `wins` of `of`", e.g. 24 of 32.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Threshold {
    pub wins: u32,
    pub of: u32,
}

/// A decision rule stated before the review (copied from the work packet; never invented here).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_wins_overall: Option<Threshold>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_wins_per_group: Option<Threshold>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleCheck {
    /// `overall` or a group id.
    pub scope: String,
    pub needed: u32,
    /// The denominator the rule was stated for.
    pub of: u32,
    /// Items actually in this scope.
    pub n: u32,
    /// False when the scope does not hold `of` items (the rule was stated for another set size).
    pub n_matches: bool,
    /// Arms with at least `needed` wins in this scope (empty: the threshold is not reached).
    pub met_by: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleResult {
    pub rule: Rule,
    pub overall: Option<RuleCheck>,
    pub groups: Vec<RuleCheck>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArmWins {
    pub arm: String,
    pub wins: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Leader {
    pub arm: String,
    pub wins: u32,
    /// wins / decisive.
    pub share: f64,
    pub runner_up: String,
    pub runner_up_wins: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GroupTally {
    /// Group id, or `overall`.
    pub id: String,
    pub n: u32,
    pub answered: u32,
    pub unanswered: u32,
    /// In arm order.
    pub wins: Vec<ArmWins>,
    pub tie: u32,
    pub none: u32,
    /// Picks of a slot (not tie, not none).
    pub decisive: u32,
    /// The arm with strictly the most wins; `None` when two or more share the top.
    pub leader: Option<Leader>,
    /// Arms sharing the top win count (one arm when there is a leader).
    pub top: Vec<String>,
    /// One-sided binomial p, P(X >= top wins) with X ~ Bin(top wins + second wins, 1/2). In a
    /// two-arm set this is the sign test of the leader against the other arm over the decisive
    /// picks. With more arms it is the same test restricted to the picks that went to the top two
    /// arms, chosen after seeing the data, so it is descriptive and not corrected for that choice.
    pub p_leader_vs_runner_up: Option<f64>,
    /// "None is her" in at least half of the answered items: a finding about the prompt, not a loss.
    pub none_at_least_half: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SlotBias {
    /// How often each slot letter was picked (decisive pre-reveal picks).
    pub counts: BTreeMap<char, u32>,
    pub decisive: u32,
    /// 1 / slots.
    pub expected_share: f64,
    /// Two-arm sets only: two-sided binomial p of the A count against 1/2.
    pub p_two_sided: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemNote {
    pub n: u32,
    pub id: String,
    pub group: String,
    pub choice: Option<Choice>,
    pub picked_arm: Option<String>,
    pub note: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tally {
    pub schema: String,
    pub set: String,
    pub fingerprint: String,
    pub arms: Vec<String>,
    /// 1 / arms: the share a random pick among the arms would give each arm.
    pub chance_share: f64,
    pub revealed: bool,
    pub overall: GroupTally,
    pub groups: Vec<GroupTally>,
    pub slots: SlotBias,
    /// Picks made after reveal; stored, never counted.
    pub after_reveal_picks: u32,
    pub rule: Option<RuleResult>,
    pub notes: Vec<ItemNote>,
    pub set_note: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TallyError {
    /// The key is not the key of this set (id or fingerprint differ, or one of them was edited).
    KeyMismatch { set: String, set_fingerprint: String, key_set: String, key_fingerprint: String },
    MissingKeyItem(u32),
    TooFewArms(usize),
    SlotNotInKey { item: u32, slot: char },
}

impl fmt::Display for TallyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TallyError::KeyMismatch { set, set_fingerprint, key_set, key_fingerprint } => write!(
                f,
                "the key ({key_set} {key_fingerprint}) does not belong to set {set} {set_fingerprint}"
            ),
            TallyError::MissingKeyItem(n) => write!(f, "the key has no item {n}"),
            TallyError::TooFewArms(n) => write!(f, "the key lists {n} arm(s); a tally needs at least 2"),
            TallyError::SlotNotInKey { item, slot } => write!(f, "the key has no slot {slot} for item {item}"),
        }
    }
}

impl std::error::Error for TallyError {}

fn ln_factorials(n: u32) -> Vec<f64> {
    let mut t = Vec::with_capacity(n as usize + 1);
    t.push(0.0);
    let mut acc = 0.0f64;
    for i in 1..=n {
        acc += f64::from(i).ln();
        t.push(acc);
    }
    t
}

/// P(X >= k) for X ~ Bin(n, p).
pub fn binomial_upper_tail(k: u32, n: u32, p: f64) -> f64 {
    if k == 0 {
        return 1.0;
    }
    if k > n {
        return 0.0;
    }
    if p <= 0.0 {
        return 0.0;
    }
    if p >= 1.0 {
        return 1.0;
    }
    let lf = ln_factorials(n);
    let (lp, lq) = (p.ln(), (1.0 - p).ln());
    let mut sum = 0.0;
    for i in k..=n {
        let ln_pmf = lf[n as usize] - lf[i as usize] - lf[(n - i) as usize] + f64::from(i) * lp + f64::from(n - i) * lq;
        sum += ln_pmf.exp();
    }
    sum.min(1.0)
}

/// Two-sided binomial p of k successes in n against 1/2: min(1, 2 * min(P(X <= k), P(X >= k))).
pub fn binomial_two_sided(k: u32, n: u32) -> f64 {
    if n == 0 {
        return 1.0;
    }
    let upper = binomial_upper_tail(k, n, 0.5);
    let lower = binomial_upper_tail(n - k.min(n), n, 0.5);
    (2.0 * upper.min(lower)).min(1.0)
}

struct Counter<'a> {
    arms: &'a [String],
    n: u32,
    answered: u32,
    wins: Vec<u32>,
    tie: u32,
    none: u32,
}

impl<'a> Counter<'a> {
    fn new(arms: &'a [String]) -> Self {
        Counter { arms, n: 0, answered: 0, wins: vec![0; arms.len()], tie: 0, none: 0 }
    }

    fn add(&mut self, choice: Option<Choice>, arm: Option<&str>) {
        self.n += 1;
        match choice {
            None => {}
            Some(Choice::Tie) => {
                self.answered += 1;
                self.tie += 1;
            }
            Some(Choice::None) => {
                self.answered += 1;
                self.none += 1;
            }
            Some(Choice::Slot(_)) => {
                self.answered += 1;
                if let Some(i) = arm.and_then(|a| self.arms.iter().position(|x| x == a)) {
                    self.wins[i] += 1;
                }
            }
        }
    }

    fn finish(&self, id: &str) -> GroupTally {
        let decisive: u32 = self.wins.iter().sum();
        let mut ranked: Vec<(u32, usize)> = self.wins.iter().enumerate().map(|(i, w)| (*w, i)).collect();
        ranked.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        let (top_wins, top_i) = ranked[0];
        let (second_wins, second_i) = ranked[1];
        let top: Vec<String> = ranked
            .iter()
            .filter(|(w, _)| *w == top_wins)
            .map(|(_, i)| self.arms[*i].clone())
            .collect();
        let leader = (top_wins > second_wins).then(|| Leader {
            arm: self.arms[top_i].clone(),
            wins: top_wins,
            share: f64::from(top_wins) / f64::from(decisive),
            runner_up: self.arms[second_i].clone(),
            runner_up_wins: second_wins,
        });
        let pair = top_wins + second_wins;
        GroupTally {
            id: id.to_string(),
            n: self.n,
            answered: self.answered,
            unanswered: self.n - self.answered,
            wins: self
                .arms
                .iter()
                .zip(&self.wins)
                .map(|(a, w)| ArmWins { arm: a.clone(), wins: *w })
                .collect(),
            tie: self.tie,
            none: self.none,
            decisive,
            leader,
            top: if decisive == 0 { Vec::new() } else { top },
            p_leader_vs_runner_up: (pair > 0).then(|| binomial_upper_tail(top_wins, pair, 0.5)),
            none_at_least_half: self.answered > 0 && self.none * 2 >= self.answered,
        }
    }
}

fn check(scope: &str, t: Threshold, g: &GroupTally) -> RuleCheck {
    RuleCheck {
        scope: scope.to_string(),
        needed: t.wins,
        of: t.of,
        n: g.n,
        n_matches: g.n == t.of,
        met_by: g.wins.iter().filter(|w| w.wins >= t.wins).map(|w| w.arm.clone()).collect(),
    }
}

/// Count the state's pre-reveal picks through the key. The caller decides when to reveal; this
/// function only refuses a key that does not belong to the set.
pub fn tally(set: &ReviewSet, key: &AnswerKey, state: &State, rule: Option<&Rule>) -> Result<Tally, TallyError> {
    if !key.matches(set) {
        return Err(TallyError::KeyMismatch {
            set: set.id.clone(),
            set_fingerprint: set.fingerprint.clone(),
            key_set: key.set.clone(),
            key_fingerprint: key.fingerprint.clone(),
        });
    }
    if key.arms.len() < 2 {
        return Err(TallyError::TooFewArms(key.arms.len()));
    }
    let arms: Vec<String> = key.arms.iter().map(|a| a.id.clone()).collect();
    let mut overall = Counter::new(&arms);
    let mut groups: Vec<(String, Counter)> = set.groups.iter().map(|g| (g.clone(), Counter::new(&arms))).collect();
    let mut slot_counts: BTreeMap<char, u32> = set.slots.iter().map(|c| (*c, 0)).collect();
    let mut notes = Vec::new();

    for item in &set.items {
        let k = key.item(item.n).ok_or(TallyError::MissingKeyItem(item.n))?;
        let choice = state.choice(item.n);
        let arm = match choice {
            Some(Choice::Slot(c)) => {
                *slot_counts.entry(c).or_insert(0) += 1;
                Some(
                    k.slots
                        .get(&c)
                        .map(|s| s.arm.as_str())
                        .ok_or(TallyError::SlotNotInKey { item: item.n, slot: c })?,
                )
            }
            _ => None,
        };
        overall.add(choice, arm);
        if let Some((_, g)) = groups.iter_mut().find(|(id, _)| *id == item.group) {
            g.add(choice, arm);
        }
        if let Some(note) = state.items.get(&item.n).and_then(|s| s.note.clone()) {
            notes.push(ItemNote {
                n: item.n,
                id: item.id.clone(),
                group: item.group.clone(),
                choice,
                picked_arm: arm.map(str::to_string),
                note,
            });
        }
    }

    let overall = overall.finish("overall");
    let groups: Vec<GroupTally> = groups.iter().map(|(id, c)| c.finish(id)).collect();
    let decisive_slots: u32 = slot_counts.values().sum();
    let slots = SlotBias {
        p_two_sided: (set.slots.len() == 2 && decisive_slots > 0)
            .then(|| binomial_two_sided(slot_counts.get(&'A').copied().unwrap_or(0), decisive_slots)),
        counts: slot_counts,
        decisive: decisive_slots,
        expected_share: 1.0 / set.slots.len() as f64,
    };
    let rule = rule.map(|r| RuleResult {
        rule: r.clone(),
        overall: r.min_wins_overall.map(|t| check("overall", t, &overall)),
        groups: match r.min_wins_per_group {
            Some(t) => groups.iter().map(|g| check(&g.id, t, g)).collect(),
            None => Vec::new(),
        },
    });

    Ok(Tally {
        schema: TALLY_SCHEMA.to_string(),
        set: set.id.clone(),
        fingerprint: set.fingerprint.clone(),
        chance_share: 1.0 / arms.len() as f64,
        arms,
        revealed: state.revealed,
        overall,
        groups,
        slots,
        after_reveal_picks: state.after_reveal_picks,
        rule,
        notes,
        set_note: state.set_note.clone(),
    })
}
