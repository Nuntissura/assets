//! Append-only pick events (`picks.jsonl`, one JSON event per line) and the fold into the current state.

use std::collections::BTreeMap;
use std::fmt;

use serde::de::{self, Deserializer, Visitor};
use serde::ser::Serializer;
use serde::{Deserialize, Serialize};

use crate::set::ReviewSet;

/// What the reviewer chose for one item.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Choice {
    /// The candidate in this slot is most like her.
    Slot(char),
    /// Equally her / cannot tell.
    Tie,
    /// None of the candidates is her.
    None,
}

impl Choice {
    pub fn slot(&self) -> Option<char> {
        match self {
            Choice::Slot(c) => Some(*c),
            _ => Option::None,
        }
    }
}

// JSON: "A".."Z" for a slot, "tie", "none". Multi-letter words keep tie and none apart from slots T and N.
impl Serialize for Choice {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Choice::Slot(c) => s.serialize_str(&c.to_string()),
            Choice::Tie => s.serialize_str("tie"),
            Choice::None => s.serialize_str("none"),
        }
    }
}

impl<'de> Deserialize<'de> for Choice {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl Visitor<'_> for V {
            type Value = Choice;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a slot letter \"A\"..\"Z\", \"tie\" or \"none\"")
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<Choice, E> {
                match v {
                    "tie" => Ok(Choice::Tie),
                    "none" => Ok(Choice::None),
                    _ => {
                        let mut it = v.chars();
                        match (it.next(), it.next()) {
                            (Some(c), Option::None) if c.is_ascii_uppercase() => Ok(Choice::Slot(c)),
                            _ => Err(E::invalid_value(de::Unexpected::Str(v), &self)),
                        }
                    }
                }
            }
        }
        d.deserialize_str(V)
    }
}

/// Where a pick came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Origin {
    Gui,
    Phone,
    Chat,
    Paper,
    Agent,
}

/// One line of `picks.jsonl`. `at` is an RFC 3339 time supplied by the host (the asset has no clock).
/// `after_reveal` is set by the host for events written after the key was revealed; the fold also
/// treats every event after a `reveal` event as after reveal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Event {
    Pick {
        item: u32,
        choice: Choice,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
        origin: Origin,
        at: String,
        #[serde(default)]
        after_reveal: bool,
    },
    /// A note on one comparison without changing its pick. Empty text clears the note.
    Note {
        item: u32,
        text: String,
        origin: Origin,
        at: String,
        #[serde(default)]
        after_reveal: bool,
    },
    /// The note for the whole set. Empty text clears it.
    SetNote {
        text: String,
        origin: Origin,
        at: String,
        #[serde(default)]
        after_reveal: bool,
    },
    /// Removes the last pick event still in effect (and the note it carried).
    Undo {
        origin: Origin,
        at: String,
        #[serde(default)]
        after_reveal: bool,
    },
    /// The key was revealed. Later events count as after reveal.
    Reveal { origin: Origin, at: String },
}

impl Event {
    pub fn after_reveal(&self) -> bool {
        match self {
            Event::Pick { after_reveal, .. }
            | Event::Note { after_reveal, .. }
            | Event::SetNote { after_reveal, .. }
            | Event::Undo { after_reveal, .. } => *after_reveal,
            Event::Reveal { .. } => false,
        }
    }

    /// Set the after-reveal flag (for a host appending events to a revealed set).
    pub fn mark_after_reveal(&mut self, value: bool) {
        match self {
            Event::Pick { after_reveal, .. }
            | Event::Note { after_reveal, .. }
            | Event::SetNote { after_reveal, .. }
            | Event::Undo { after_reveal, .. } => *after_reveal = value,
            Event::Reveal { .. } => {}
        }
    }
}

/// Current state of one item.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemState {
    /// Latest pick made before reveal; this is what the tally counts.
    pub choice: Option<Choice>,
    pub origin: Option<Origin>,
    pub at: Option<String>,
    /// Latest note (from a pick or a note event, before or after reveal).
    pub note: Option<String>,
    /// Latest pick made after reveal; kept for the record, never counted.
    pub after_reveal_choice: Option<Choice>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    /// Every item of the set by display number, answered or not.
    pub items: BTreeMap<u32, ItemState>,
    pub set_note: Option<String>,
    pub revealed: bool,
    pub revealed_at: Option<String>,
    /// Pick events after reveal that are still in effect (excluded from the tally).
    pub after_reveal_picks: u32,
    /// Undo events with nothing to undo (or an after-reveal undo meeting a pre-reveal pick).
    pub ignored_undos: u32,
    /// Indices (into the event list) of events naming an unknown item or a slot beyond the arm count.
    pub invalid: Vec<usize>,
}

impl State {
    pub fn answered(&self) -> u32 {
        self.items.values().filter(|s| s.choice.is_some()).count() as u32
    }

    pub fn choice(&self, n: u32) -> Option<Choice> {
        self.items.get(&n).and_then(|s| s.choice)
    }
}

fn valid_for(set: &ReviewSet, item: u32, choice: Option<Choice>) -> bool {
    if set.item(item).is_none() {
        return false;
    }
    match choice {
        Some(Choice::Slot(c)) => set.has_slot(c),
        _ => true,
    }
}

fn note_value(text: &str) -> Option<String> {
    let t = text.trim();
    if t.is_empty() {
        None
    } else {
        Some(t.to_string())
    }
}

/// Fold an append-only event list into the current state.
///
/// - Latest pick per item wins.
/// - `Undo` removes the last pick event still in effect, together with its note. An undo made
///   after reveal only removes picks made after reveal, so it cannot change the tally.
/// - Events flagged `after_reveal`, or following a `Reveal` event, are kept but their picks go to
///   `after_reveal_choice` and are excluded from the tally.
/// - Events naming an unknown item or a slot letter beyond the arm count are listed in `invalid`
///   and otherwise ignored.
pub fn fold(set: &ReviewSet, events: &[Event]) -> State {
    let mut state = State {
        items: set.items.iter().map(|it| (it.n, ItemState::default())).collect(),
        ..State::default()
    };

    // Pass 1: after-reveal flags, validity and which pick events survive undo.
    let mut after = vec![false; events.len()];
    let mut undone = vec![false; events.len()];
    let mut stack: Vec<usize> = Vec::new();
    let mut revealed = false;
    for (i, e) in events.iter().enumerate() {
        after[i] = revealed || e.after_reveal();
        match e {
            Event::Reveal { at, .. } => {
                if !revealed {
                    state.revealed_at = Some(at.clone());
                }
                revealed = true;
                state.revealed = true;
            }
            Event::Pick { item, choice, .. } => {
                if valid_for(set, *item, Some(*choice)) {
                    stack.push(i);
                } else {
                    state.invalid.push(i);
                }
            }
            Event::Note { item, .. } => {
                if !valid_for(set, *item, None) {
                    state.invalid.push(i);
                }
            }
            Event::Undo { .. } => match stack.last() {
                Some(&top) if !after[i] || after[top] => {
                    stack.pop();
                    undone[top] = true;
                }
                _ => state.ignored_undos += 1,
            },
            Event::SetNote { .. } => {}
        }
        if after[i] {
            state.revealed = true;
        }
    }

    // Pass 2: apply surviving events in order.
    for (i, e) in events.iter().enumerate() {
        if undone[i] || state.invalid.contains(&i) {
            continue;
        }
        match e {
            Event::Pick { item, choice, note, origin, at, .. } => {
                let s = state.items.entry(*item).or_default();
                if after[i] {
                    s.after_reveal_choice = Some(*choice);
                } else {
                    s.choice = Some(*choice);
                    s.origin = Some(*origin);
                    s.at = Some(at.clone());
                }
                if let Some(text) = note {
                    s.note = note_value(text);
                }
            }
            Event::Note { item, text, .. } => {
                state.items.entry(*item).or_default().note = note_value(text);
            }
            Event::SetNote { text, .. } => state.set_note = note_value(text),
            Event::Undo { .. } | Event::Reveal { .. } => {}
        }
    }
    state.after_reveal_picks = stack.iter().filter(|&&i| after[i]).count() as u32;
    state
}

/// Progress without any arm information.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    pub total: u32,
    pub answered: u32,
    /// Display numbers of unanswered items, ascending.
    pub open: Vec<u32>,
    pub revealed: bool,
}

pub fn status(set: &ReviewSet, state: &State) -> Status {
    let open: Vec<u32> = set.items.iter().map(|it| it.n).filter(|n| state.choice(*n).is_none()).collect();
    Status {
        total: set.items.len() as u32,
        answered: set.items.len() as u32 - open.len() as u32,
        open,
        revealed: state.revealed,
    }
}
