//! `CUIR1` result text: the compact reply for phone, chat and paper picks.
//!
//! ```text
//! CUIR1 <set-id> <fingerprint>
//! 1A 2B 3T 4N 5A
//! n5: eyes too round
//! set: v8 reads older
//! ```
//!
//! - Header optional (`CUIR1 <fingerprint>` or `CUIR1 <set-id> <fingerprint>`); without it the
//!   fingerprint is not checked and `Parsed::warnings` says so.
//! - Pick token `<n><letter>`: `n` is the 1-based display number, the letter is a slot (A..),
//!   `T` tie, `N` none is her; case-insensitive; separated by spaces, commas, semicolons or newlines.
//!   `=` (tie) and `-` (none) always work. In sets with 14 or more arms `N` is a slot letter, and
//!   with 20 or more `T` is one; then only `=` / `-` mean tie / none.
//! - `n<k>: text` is the note of item k, `set: text` the set note; a note runs to the next note
//!   marker or the end of the line.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::events::{Choice, Event, Origin, State};
use crate::set::ReviewSet;

pub const RESULT_HEADER: &str = "CUIR1";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Parsed {
    /// Pick, note and set-note events in text order, ready to append to `picks.jsonl`.
    pub events: Vec<Event>,
    /// True when a `CUIR1` header with a matching fingerprint was present.
    pub fingerprint_checked: bool,
    /// Display numbers the text gave no pick for.
    pub missing: Vec<u32>,
    pub warnings: Vec<String>,
}

/// Lines are 1-based.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "error", rename_all = "snake_case")]
pub enum GrammarError {
    UnknownItem { line: usize, token: String, item: u32, items: u32 },
    LetterBeyondArms { line: usize, token: String, letter: char, last_slot: char },
    Duplicate { line: usize, token: String, item: u32, first_line: usize },
    DuplicateNote { line: usize, item: u32, first_line: usize },
    DuplicateSetNote { line: usize, first_line: usize },
    EmptyNote { line: usize, token: String },
    FingerprintMismatch { expected: String, found: String },
    SetMismatch { expected: String, found: String },
    MissingFingerprint { line: usize },
    HeaderTooLong { line: usize, token: String },
    HeaderNotFirst { line: usize },
    UnsupportedHeader { line: usize, token: String },
    Unrecognised { line: usize, token: String },
    NothingFound,
}

impl fmt::Display for GrammarError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use GrammarError::*;
        match self {
            UnknownItem { line, token, item, items } => {
                write!(f, "line {line}: {token:?}: there is no item {item} (the set has {items})")
            }
            LetterBeyondArms { line, token, letter, last_slot } => {
                write!(f, "line {line}: {token:?}: slot {letter} does not exist (slots run A..{last_slot})")
            }
            Duplicate { line, token, item, first_line } => {
                write!(f, "line {line}: {token:?}: item {item} was already picked on line {first_line}")
            }
            DuplicateNote { line, item, first_line } => {
                write!(f, "line {line}: item {item} already has a note on line {first_line}")
            }
            DuplicateSetNote { line, first_line } => {
                write!(f, "line {line}: the set note was already given on line {first_line}")
            }
            EmptyNote { line, token } => write!(f, "line {line}: {token:?} has no text"),
            FingerprintMismatch { expected, found } => {
                write!(f, "fingerprint {found} does not match this set ({expected}); picks are for another or older set")
            }
            SetMismatch { expected, found } => write!(f, "set {found:?} is not this set ({expected:?})"),
            MissingFingerprint { line } => write!(f, "line {line}: {RESULT_HEADER} header without a fingerprint"),
            HeaderTooLong { line, token } => write!(f, "line {line}: unexpected header word {token:?}"),
            HeaderNotFirst { line } => write!(f, "line {line}: {RESULT_HEADER} must be the first word of the text"),
            UnsupportedHeader { line, token } => write!(f, "line {line}: unsupported header {token:?}"),
            Unrecognised { line, token } => write!(f, "line {line}: {token:?} is not a pick, note or header"),
            NothingFound => write!(f, "the text holds no picks and no notes"),
        }
    }
}

impl std::error::Error for GrammarError {}

fn is_separator(c: char) -> bool {
    c.is_whitespace() || c == ',' || c == ';'
}

/// Byte spans of the words of one line.
fn spans(line: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, c) in line.char_indices() {
        if is_separator(c) {
            if let Some(s) = start.take() {
                out.push((s, i));
            }
        } else if start.is_none() {
            start = Some(i);
        }
    }
    if let Some(s) = start {
        out.push((s, line.len()));
    }
    out
}

enum Marker {
    Item(u32),
    Set,
}

/// `n5:` / `N5:text` / `set:` / `SET:text`. Returns the marker and the byte length up to and with the colon.
fn note_marker(token: &str) -> Option<(Marker, usize)> {
    let colon = token.find(':')?;
    let head = token[..colon].to_ascii_lowercase();
    if head == "set" {
        return Some((Marker::Set, colon + 1));
    }
    let digits = head.strip_prefix('n')?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok().map(|k| (Marker::Item(k), colon + 1))
}

/// `12B` -> (12, 'B'). The suffix is one ASCII letter, `=` or `-`.
fn pick_token(token: &str) -> Option<(u32, char)> {
    let last = token.chars().last()?;
    let digits = &token[..token.len() - last.len_utf8()];
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if !(last.is_ascii_alphabetic() || last == '=' || last == '-') {
        return None;
    }
    Some((digits.parse().ok()?, last.to_ascii_uppercase()))
}

fn choice_for(set: &ReviewSet, mark: char) -> Option<Choice> {
    match mark {
        '=' => Some(Choice::Tie),
        '-' => Some(Choice::None),
        c if set.has_slot(c) => Some(Choice::Slot(c)),
        'T' => Some(Choice::Tie),
        'N' => Some(Choice::None),
        _ => None,
    }
}

/// Parse a pasted or transcribed result. All-or-nothing: any error rejects the whole text, so a
/// partial import never lands in `picks.jsonl`.
pub fn parse_result_text(set: &ReviewSet, text: &str, origin: Origin, at: &str) -> Result<Parsed, Vec<GrammarError>> {
    let total = set.items.len() as u32;
    let last_slot = set.slots.last().copied().unwrap_or('A');
    let mut errors = Vec::new();
    let mut events = Vec::new();
    let mut picked: BTreeMap<u32, usize> = BTreeMap::new();
    let mut noted: BTreeMap<u32, usize> = BTreeMap::new();
    let mut set_noted: Option<usize> = None;
    let mut header_seen = false;
    let mut fingerprint_checked = false;
    let mut first_word = true;

    for (li, line) in text.lines().enumerate() {
        let line_no = li + 1;
        let words = spans(line);
        let mut w = 0;
        while w < words.len() {
            let (s, e) = words[w];
            let token = &line[s..e];
            let is_first = first_word;
            first_word = false;

            if token.get(..4).is_some_and(|h| h.eq_ignore_ascii_case("CUIR")) {
                if !token.eq_ignore_ascii_case(RESULT_HEADER) {
                    errors.push(GrammarError::UnsupportedHeader { line: line_no, token: token.to_string() });
                    w += 1;
                    continue;
                }
                if !is_first || header_seen {
                    errors.push(GrammarError::HeaderNotFirst { line: line_no });
                    w += 1;
                    continue;
                }
                header_seen = true;
                let mut header = Vec::new();
                w += 1;
                while w < words.len() {
                    let t = &line[words[w].0..words[w].1];
                    // A fingerprint is 8 hex digits and may end in a letter ("2688070d"), which also reads as a
                    // pick ("item 2688070, choice D"); in the header it is the fingerprint (no set has that many items).
                    let fingerprint_like = t.len() == 8 && t.bytes().all(|b| b.is_ascii_hexdigit());
                    if !(header.len() < 2 && fingerprint_like) && (pick_token(t).is_some() || note_marker(t).is_some()) {
                        break;
                    }
                    header.push(t);
                    w += 1;
                }
                match header.as_slice() {
                    [] => errors.push(GrammarError::MissingFingerprint { line: line_no }),
                    [fp] | [_, fp] => {
                        if let [id, _] = header.as_slice() {
                            if *id != set.id {
                                errors.push(GrammarError::SetMismatch { expected: set.id.clone(), found: id.to_string() });
                            }
                        }
                        if fp.eq_ignore_ascii_case(&set.fingerprint) {
                            fingerprint_checked = true;
                        } else {
                            errors.push(GrammarError::FingerprintMismatch {
                                expected: set.fingerprint.clone(),
                                found: fp.to_string(),
                            });
                        }
                    }
                    [_, _, extra, ..] => {
                        errors.push(GrammarError::HeaderTooLong { line: line_no, token: extra.to_string() })
                    }
                }
                continue;
            }

            if let Some((marker, colon_len)) = note_marker(token) {
                let mut next = w + 1;
                while next < words.len() && note_marker(&line[words[next].0..words[next].1]).is_none() {
                    next += 1;
                }
                let end = if next < words.len() { words[next].0 } else { line.len() };
                let body = line[s + colon_len..end].trim().trim_end_matches([',', ';']).trim();
                if body.is_empty() {
                    errors.push(GrammarError::EmptyNote { line: line_no, token: token.to_string() });
                } else {
                    match marker {
                        Marker::Item(k) => {
                            if set.item(k).is_none() {
                                errors.push(GrammarError::UnknownItem { line: line_no, token: token.to_string(), item: k, items: total });
                            } else if let Some(&first_line) = noted.get(&k) {
                                errors.push(GrammarError::DuplicateNote { line: line_no, item: k, first_line });
                            } else {
                                noted.insert(k, line_no);
                                events.push(Event::Note {
                                    item: k,
                                    text: body.to_string(),
                                    origin,
                                    at: at.to_string(),
                                    after_reveal: false,
                                });
                            }
                        }
                        Marker::Set => {
                            if let Some(first_line) = set_noted {
                                errors.push(GrammarError::DuplicateSetNote { line: line_no, first_line });
                            } else {
                                set_noted = Some(line_no);
                                events.push(Event::SetNote {
                                    text: body.to_string(),
                                    origin,
                                    at: at.to_string(),
                                    after_reveal: false,
                                });
                            }
                        }
                    }
                }
                w = next;
                continue;
            }

            if let Some((k, mark)) = pick_token(token) {
                if set.item(k).is_none() {
                    errors.push(GrammarError::UnknownItem { line: line_no, token: token.to_string(), item: k, items: total });
                } else {
                    match choice_for(set, mark) {
                        None => errors.push(GrammarError::LetterBeyondArms {
                            line: line_no,
                            token: token.to_string(),
                            letter: mark,
                            last_slot,
                        }),
                        Some(choice) => {
                            if let Some(&first_line) = picked.get(&k) {
                                errors.push(GrammarError::Duplicate { line: line_no, token: token.to_string(), item: k, first_line });
                            } else {
                                picked.insert(k, line_no);
                                events.push(Event::Pick {
                                    item: k,
                                    choice,
                                    note: None,
                                    origin,
                                    at: at.to_string(),
                                    after_reveal: false,
                                });
                            }
                        }
                    }
                }
                w += 1;
                continue;
            }

            errors.push(GrammarError::Unrecognised { line: line_no, token: token.to_string() });
            w += 1;
        }
    }

    if errors.is_empty() && events.is_empty() {
        errors.push(GrammarError::NothingFound);
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    let mut warnings = Vec::new();
    if !header_seen {
        warnings.push(format!("no {RESULT_HEADER} header: the fingerprint was not checked"));
    }
    let missing: Vec<u32> = set.items.iter().map(|it| it.n).filter(|n| !picked.contains_key(n)).collect();
    if !missing.is_empty() {
        warnings.push(format!("{} of {} items have no pick", missing.len(), total));
    }
    Ok(Parsed { events, fingerprint_checked, missing, warnings })
}

fn token_for(set: &ReviewSet, choice: Choice) -> String {
    match choice {
        Choice::Slot(c) => c.to_string(),
        Choice::Tie if set.has_slot('T') => "=".to_string(),
        Choice::Tie => "T".to_string(),
        Choice::None if set.has_slot('N') => "-".to_string(),
        Choice::None => "N".to_string(),
    }
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Write the state in the same grammar (header, picks ten per line, item notes, set note). Counts
/// only pre-reveal picks. Parsing the output gives the same picks and notes back.
pub fn result_text(set: &ReviewSet, state: &State) -> String {
    let mut out = format!("{RESULT_HEADER} {} {}\n", set.id, set.fingerprint);
    let picks: Vec<String> = set
        .items
        .iter()
        .filter_map(|it| state.choice(it.n).map(|c| format!("{}{}", it.n, token_for(set, c))))
        .collect();
    for chunk in picks.chunks(10) {
        out.push_str(&chunk.join(" "));
        out.push('\n');
    }
    for it in &set.items {
        if let Some(note) = state.items.get(&it.n).and_then(|s| s.note.as_deref()) {
            out.push_str(&format!("n{}: {}\n", it.n, one_line(note)));
        }
    }
    if let Some(note) = &state.set_note {
        out.push_str(&format!("set: {}\n", one_line(note)));
    }
    out
}
