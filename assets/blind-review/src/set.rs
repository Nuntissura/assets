//! Building a review set: display order, seeded slot order per item, fingerprint.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::hash::{fnv64, Fnv64, SplitMix64};
use crate::key::{AnswerKey, KeyItem, KeySlot, KEY_SCHEMA};

/// Schema tag of the public set view (`set.json`).
pub const SET_SCHEMA: &str = "blind-review-set/1";
/// Slot letters run A..Z.
pub const MAX_ARMS: usize = 26;

/// One arm of the comparison (a LoRA version, a checkpoint, ...). Only the answer key holds arms.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Arm {
    pub id: String,
    #[serde(default)]
    pub label: String,
}

/// One candidate picture of an item: which arm made it and the host's opaque reference to it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Candidate {
    pub arm: String,
    pub image: String,
}

/// One comparison as the host lists it: every arm exactly once.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemInput {
    pub id: String,
    pub group: String,
    /// The reference photo for this item (opaque host ref); `None` lets the host show a reference pool.
    #[serde(default)]
    pub reference: Option<String>,
    #[serde(default)]
    pub seed: Option<u64>,
    pub candidates: Vec<Candidate>,
}

/// Display order of the items.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Order {
    /// The order the host listed them in.
    AsListed,
    /// Round-robin across groups (groups in first-listed order, items in listed order within a group).
    #[default]
    Interleave,
    /// Seeded shuffle of all items.
    Random,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetInput {
    /// Set id; no whitespace (it appears in the `CUIR1` header).
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub question: String,
    /// 2..=26 arms; slot letters are assigned per item by the shuffle, not by this order.
    pub arms: Vec<Arm>,
    pub items: Vec<ItemInput>,
    pub shuffle_seed: u64,
    #[serde(default)]
    pub order: Order,
}

/// One comparison as the reviewer sees it. No arm names, no candidate image refs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    /// Display position, 1-based. Picks, strips and result text all use it.
    pub n: u32,
    pub id: String,
    pub group: String,
    #[serde(default)]
    pub reference: Option<String>,
    #[serde(default)]
    pub seed: Option<u64>,
}

/// The public set view (`set.json`). Safe to show before reveal: it holds no arm names and no
/// candidate image refs. The host serves slot pictures through the key (neutral copies).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewSet {
    pub schema: String,
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub question: String,
    /// Slot letters of every item, `A` up to the arm count.
    pub slots: Vec<char>,
    /// Group ids in first-listed order.
    pub groups: Vec<String>,
    pub order: Order,
    pub fingerprint: String,
    pub items: Vec<Item>,
}

impl ReviewSet {
    pub fn item(&self, n: u32) -> Option<&Item> {
        let i = usize::try_from(n).ok()?.checked_sub(1)?;
        self.items.get(i).filter(|it| it.n == n)
    }

    pub fn arm_count(&self) -> usize {
        self.slots.len()
    }

    pub fn has_slot(&self, letter: char) -> bool {
        self.slots.contains(&letter)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BuildError {
    EmptySetId,
    WhitespaceInSetId(String),
    TooFewArms(usize),
    TooManyArms(usize),
    EmptyArmId,
    DuplicateArm(String),
    NoItems,
    EmptyItemId,
    DuplicateItem(String),
    EmptyGroup { item: String },
    UnknownArm { item: String, arm: String },
    DuplicateCandidate { item: String, arm: String },
    MissingArm { item: String, arm: String },
}

impl fmt::Display for BuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BuildError::EmptySetId => write!(f, "the set id is empty"),
            BuildError::WhitespaceInSetId(id) => write!(f, "the set id {id:?} contains whitespace"),
            BuildError::TooFewArms(n) => write!(f, "{n} arm(s); a comparison needs at least 2"),
            BuildError::TooManyArms(n) => write!(f, "{n} arms; slot letters A..Z allow at most {MAX_ARMS}"),
            BuildError::EmptyArmId => write!(f, "an arm id is empty"),
            BuildError::DuplicateArm(a) => write!(f, "arm {a:?} is listed twice"),
            BuildError::NoItems => write!(f, "the set has no items"),
            BuildError::EmptyItemId => write!(f, "an item id is empty"),
            BuildError::DuplicateItem(i) => write!(f, "item {i:?} is listed twice"),
            BuildError::EmptyGroup { item } => write!(f, "item {item:?} has an empty group"),
            BuildError::UnknownArm { item, arm } => write!(f, "item {item:?} names unknown arm {arm:?}"),
            BuildError::DuplicateCandidate { item, arm } => {
                write!(f, "item {item:?} has arm {arm:?} more than once")
            }
            BuildError::MissingArm { item, arm } => write!(f, "item {item:?} has no candidate for arm {arm:?}"),
        }
    }
}

impl std::error::Error for BuildError {}

/// Slot letter of a zero-based slot index (0 -> 'A'). `None` beyond 'Z'.
pub fn slot_letter(index: usize) -> Option<char> {
    if index < MAX_ARMS {
        Some((b'A' + index as u8) as char)
    } else {
        None
    }
}

/// Slot letters for `arms` arms (`A..`). Empty if `arms` > 26.
pub fn slot_letters(arms: usize) -> Vec<char> {
    if arms > MAX_ARMS {
        return Vec::new();
    }
    (0..arms).filter_map(slot_letter).collect()
}

fn validate(input: &SetInput) -> Result<(), BuildError> {
    if input.id.is_empty() {
        return Err(BuildError::EmptySetId);
    }
    if input.id.chars().any(char::is_whitespace) {
        return Err(BuildError::WhitespaceInSetId(input.id.clone()));
    }
    if input.arms.len() < 2 {
        return Err(BuildError::TooFewArms(input.arms.len()));
    }
    if input.arms.len() > MAX_ARMS {
        return Err(BuildError::TooManyArms(input.arms.len()));
    }
    let mut arm_ids = BTreeSet::new();
    for arm in &input.arms {
        if arm.id.is_empty() {
            return Err(BuildError::EmptyArmId);
        }
        if !arm_ids.insert(arm.id.as_str()) {
            return Err(BuildError::DuplicateArm(arm.id.clone()));
        }
    }
    if input.items.is_empty() {
        return Err(BuildError::NoItems);
    }
    let mut item_ids = BTreeSet::new();
    for item in &input.items {
        if item.id.is_empty() {
            return Err(BuildError::EmptyItemId);
        }
        if !item_ids.insert(item.id.as_str()) {
            return Err(BuildError::DuplicateItem(item.id.clone()));
        }
        if item.group.is_empty() {
            return Err(BuildError::EmptyGroup { item: item.id.clone() });
        }
        let mut seen = BTreeSet::new();
        for c in &item.candidates {
            if !arm_ids.contains(c.arm.as_str()) {
                return Err(BuildError::UnknownArm { item: item.id.clone(), arm: c.arm.clone() });
            }
            if !seen.insert(c.arm.as_str()) {
                return Err(BuildError::DuplicateCandidate { item: item.id.clone(), arm: c.arm.clone() });
            }
        }
        for arm in &input.arms {
            if !seen.contains(arm.id.as_str()) {
                return Err(BuildError::MissingArm { item: item.id.clone(), arm: arm.id.clone() });
            }
        }
    }
    Ok(())
}

fn groups_in_order(items: &[ItemInput]) -> Vec<String> {
    let mut groups: Vec<String> = Vec::new();
    for item in items {
        if !groups.contains(&item.group) {
            groups.push(item.group.clone());
        }
    }
    groups
}

/// Indices into `input.items` in display order.
fn display_order(input: &SetInput, groups: &[String]) -> Vec<usize> {
    match input.order {
        Order::AsListed => (0..input.items.len()).collect(),
        Order::Interleave => {
            let mut queues: Vec<Vec<usize>> = groups
                .iter()
                .map(|g| (0..input.items.len()).filter(|&i| &input.items[i].group == g).rev().collect())
                .collect();
            let mut out = Vec::with_capacity(input.items.len());
            while out.len() < input.items.len() {
                for q in queues.iter_mut() {
                    if let Some(i) = q.pop() {
                        out.push(i);
                    }
                }
            }
            out
        }
        Order::Random => {
            let mut order: Vec<usize> = (0..input.items.len()).collect();
            let mut rng = SplitMix64::new(input.shuffle_seed ^ fnv64(b"blind-review/display-order"));
            rng.shuffle(&mut order);
            order
        }
    }
}

/// Seeded slot order of one item: arm indices in slot order (slot A first). Depends only on the
/// shuffle seed, the item id and the arm count, not on the item's position in the list.
fn slot_order(shuffle_seed: u64, item_id: &str, arms: usize) -> Vec<usize> {
    let mut rng = SplitMix64::new(shuffle_seed ^ fnv64(item_id.as_bytes()));
    let mut order: Vec<usize> = (0..arms).collect();
    rng.shuffle(&mut order);
    order
}

/// Build the public set and its answer key. Deterministic: the same input gives the same set, key
/// and fingerprint.
pub fn build(input: &SetInput) -> Result<(ReviewSet, AnswerKey), BuildError> {
    validate(input)?;
    let groups = groups_in_order(&input.items);
    let slots = slot_letters(input.arms.len());
    let mut items = Vec::with_capacity(input.items.len());
    let mut key_items = Vec::with_capacity(input.items.len());
    for (pos, &i) in display_order(input, &groups).iter().enumerate() {
        let src = &input.items[i];
        let n = pos as u32 + 1;
        items.push(Item {
            n,
            id: src.id.clone(),
            group: src.group.clone(),
            reference: src.reference.clone(),
            seed: src.seed,
        });
        let mut map = BTreeMap::new();
        for (slot_index, arm_index) in slot_order(input.shuffle_seed, &src.id, input.arms.len()).into_iter().enumerate() {
            let arm = &input.arms[arm_index].id;
            let image = src
                .candidates
                .iter()
                .find(|c| &c.arm == arm)
                .map(|c| c.image.clone())
                .unwrap_or_default();
            map.insert(slots[slot_index], KeySlot { arm: arm.clone(), image });
        }
        key_items.push(KeyItem { n, id: src.id.clone(), slots: map });
    }
    let mut set = ReviewSet {
        schema: SET_SCHEMA.to_string(),
        id: input.id.clone(),
        title: input.title.clone(),
        question: input.question.clone(),
        slots,
        groups,
        order: input.order,
        fingerprint: String::new(),
        items,
    };
    let mut key = AnswerKey {
        schema: KEY_SCHEMA.to_string(),
        set: input.id.clone(),
        fingerprint: String::new(),
        shuffle_seed: input.shuffle_seed,
        arms: input.arms.clone(),
        items: key_items,
    };
    let fp = fingerprint(&set, &key);
    set.fingerprint = fp.clone();
    key.fingerprint = fp;
    Ok((set, key))
}

/// Eight lowercase hex digits over the set id, slot letters and every item in display order (n, id,
/// group, reference, seed) with its slot -> (arm, image) assignment. Title, question and the
/// fingerprint fields themselves are not covered, so wording edits keep picks valid while a new
/// shuffle, item list or picture change gives a new fingerprint.
pub fn fingerprint(set: &ReviewSet, key: &AnswerKey) -> String {
    let mut h = Fnv64::new();
    h.field(1, SET_SCHEMA.as_bytes());
    h.field(2, set.id.as_bytes());
    let letters: String = set.slots.iter().collect();
    h.field(3, letters.as_bytes());
    for item in &set.items {
        h.field(10, &item.n.to_le_bytes());
        h.field(11, item.id.as_bytes());
        h.field(12, item.group.as_bytes());
        match &item.reference {
            Some(r) => h.field(13, r.as_bytes()),
            None => h.field(14, &[]),
        }
        match item.seed {
            Some(s) => h.field(15, &s.to_le_bytes()),
            None => h.field(16, &[]),
        }
        if let Some(k) = key.item(item.n) {
            for (letter, slot) in &k.slots {
                h.field(20, letter.to_string().as_bytes());
                h.field(21, slot.arm.as_bytes());
                h.field(22, slot.image.as_bytes());
            }
        }
    }
    let x = h.finish();
    format!("{:08x}", (x ^ (x >> 32)) & 0xffff_ffff)
}
