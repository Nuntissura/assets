//! The answer key (`answer-key-do-not-open.json`): item -> slot letter -> arm. Kept apart from the
//! public set; only the host backend and the tally read it.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::set::{fingerprint, Arm, ReviewSet};

pub const KEY_SCHEMA: &str = "blind-review-key/1";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeySlot {
    pub arm: String,
    /// The host's opaque reference to the candidate picture.
    pub image: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyItem {
    pub n: u32,
    pub id: String,
    pub slots: BTreeMap<char, KeySlot>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnswerKey {
    pub schema: String,
    pub set: String,
    pub fingerprint: String,
    pub shuffle_seed: u64,
    pub arms: Vec<Arm>,
    pub items: Vec<KeyItem>,
}

impl AnswerKey {
    pub fn item(&self, n: u32) -> Option<&KeyItem> {
        let i = usize::try_from(n).ok()?.checked_sub(1)?;
        match self.items.get(i) {
            Some(k) if k.n == n => Some(k),
            _ => self.items.iter().find(|k| k.n == n),
        }
    }

    /// The arm behind slot `letter` of item `n`.
    pub fn arm_at(&self, n: u32, letter: char) -> Option<&str> {
        self.item(n)?.slots.get(&letter).map(|s| s.arm.as_str())
    }

    /// The candidate picture behind slot `letter` of item `n` (for a host serving neutral copies).
    pub fn image_at(&self, n: u32, letter: char) -> Option<&str> {
        self.item(n)?.slots.get(&letter).map(|s| s.image.as_str())
    }

    /// True when this key belongs to `set`: same set id, same stored fingerprint, and the
    /// fingerprint recomputed from both still matches (nothing was edited by hand).
    pub fn matches(&self, set: &ReviewSet) -> bool {
        self.set == set.id && self.fingerprint == set.fingerprint && fingerprint(set, self) == set.fingerprint
    }
}
