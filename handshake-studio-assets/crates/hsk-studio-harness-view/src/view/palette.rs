//! The command palette's model (lane SMB-PALETTE-MODEL-1; [STU-SHL-041], MENU-INV-6): every menu leaf and every
//! `palette_only` catalog command as a row, with the menu's own availability record and one matcher. No draw code and
//! no host type: a host's palette surface reads this.
//!
//! Rows. One row per menu leaf (an item of the evaluated bar that is not a data label), with its label path joined as
//! a breadcrumb (`Object > Layer > Duplicate Layer`), and one row per [`PALETTE_ONLY`] command, with its typed reason
//! ([`Unreached`], [STU-SHL-013]) in place of a path. An alias leaf ([`menu_tree::ALIASES`]) is a row of its own with
//! its own breadcrumb and `alias_of`. A recent-file entry (a data label) is a document, not a command, and has no row
//! (`Viewer::ui_catalog` skips it the same way).
//!
//! The static set ([`index`]): the designed tree's leaves ([`menu_tree::template`]) and [`PALETTE_ONLY`], with each
//! row's folded label and character mask, built once in one `OnceLock`. Leaves the shell grafts into the evaluated bar
//! (FILE > Open Recent, WORKSPACE > Panels) are not in the designed tree: [`view`] reads them from the bar, at their
//! place in tree order, and matches them with the same function.
//!
//! Availability (MENU-INV-4): [`view`] takes the bar a host already evaluated (`Viewer::studio_menu`) and hands each
//! leaf row that node's own record. Nothing here evaluates a `requires` clause. A `palette_only` row has no menu node
//! and so no record in this slice (`None`); it is listed and is not run ([`Viewer::run_palette_row_in`] refuses it
//! with `palette_only_not_runnable`).
//!
//! The matcher ([`score`], the definition): the query, lower-cased with white space removed, is a subsequence of the
//! row's lower-cased label. The score is the best alignment's: [`SCORE_MATCH`] per matched character,
//! [`SCORE_CONTIGUOUS`] more when it directly follows the previous matched character, [`SCORE_WORD_START`] more when
//! it starts a word (the label's first character, or one after a character that is not alphanumeric), less
//! [`GAP_COST`] per label character skipped between two matched characters. Hits are ordered by score, highest first;
//! equal scores keep tree order (the bar's depth-first order, then `palette_only` rows in table order). Availability
//! never reorders. The empty query matches every row with score 0.
//!
//! The index is an accelerator of that predicate, never a second definition: each row carries a 64-bit mask of the
//! characters its folded label holds (`a` to `z` on bits 0 to 25, `0` to `9` on bits 26 to 35, every other character
//! on the one shared bit 63). A query whose mask is not covered by a row's mask cannot be a subsequence of it, so the
//! row is skipped without an alignment; every other row runs the definition. [`Palette::search_plain`] runs the
//! definition on every row; `tests/viewer_palette.rs` holds the two equal.
//!
//! Bounds: a query is at most [`MAX_QUERY_BYTES`] bytes and, without white space, [`MAX_QUERY_CHARS`] characters, and
//! holds no control character; anything else is a typed [`PaletteRefusal`]. A label is matched on its first
//! [`MAX_LABEL_CHARS`] folded characters. One alignment is at most `MAX_QUERY_CHARS * 3` by `MAX_LABEL_CHARS` steps.
#![deny(clippy::arithmetic_side_effects)]

use super::Viewer;
use super::menu_tree::{self, MenuRefusal, MenuRun, MenuState, PALETTE_ONLY, Unreached};
use hsk_studio_controls::menu::{Availability, MAX_LABEL_CHARS, MAX_MENU_NODES, MenuBar, MenuNode, MenuNodeKind};
use hsk_studio_harness_core::action;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

/// Most bytes a query holds.
pub const MAX_QUERY_BYTES: usize = 256;
/// Most characters a query holds once its white space is removed.
pub const MAX_QUERY_CHARS: usize = 64;
/// What joins a row's label path into its breadcrumb.
pub const BREADCRUMB_SEPARATOR: &str = " > ";
/// The score of one matched character.
pub const SCORE_MATCH: i64 = 16;
/// Added when a matched character directly follows the previous matched character.
pub const SCORE_CONTIGUOUS: i64 = 12;
/// Added when a matched character starts a word.
pub const SCORE_WORD_START: i64 = 8;
/// Taken off per label character skipped between two matched characters.
pub const GAP_COST: i64 = 1;

/// Where a row lives: at a menu path, or nowhere in the menu with a typed reason ([STU-SHL-013], MENU-INV-1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Home {
    /// A menu leaf: its label path from the title, joined with [`BREADCRUMB_SEPARATOR`].
    Menu { breadcrumb: String },
    /// A catalog command no leaf runs.
    PaletteOnly(Unreached),
}

/// One palette row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaletteRow {
    /// A leaf row: the menu node id. A `palette_only` row: the catalog command id.
    pub id: String,
    /// The text the matcher reads: the leaf's label, or the command's catalog display name.
    pub label: String,
    pub home: Home,
    /// An alias leaf: its primary leaf (MENU-INV-2).
    pub alias_of: Option<String>,
}

impl PaletteRow {
    /// The breadcrumb of a leaf row.
    pub fn breadcrumb(&self) -> Option<&str> {
        match &self.home {
            Home::Menu { breadcrumb } => Some(breadcrumb),
            Home::PaletteOnly(_) => None,
        }
    }

    /// The reason code of a `palette_only` row (`menu_path_pending`, `no_menu_home`).
    pub fn reason_code(&self) -> Option<&'static str> {
        match &self.home {
            Home::Menu { .. } => None,
            Home::PaletteOnly(reason) => Some(reason.code()),
        }
    }
}

/// A refused query: `palette_query_too_long` (detail `limit`: `bytes` or `characters`, and `max`) or
/// `palette_query_control_character`. The detail never holds the query's text.
#[derive(Clone, Debug, PartialEq)]
pub struct PaletteRefusal {
    pub code: &'static str,
    pub detail: Value,
}

/// The one mask bit shared by every character that is not `a` to `z` or `0` to `9`.
const OTHER: u64 = 0x8000_0000_0000_0000;

/// The mask bit of a folded character (module docs).
fn bit(c: char) -> u64 {
    let offset = match c {
        'a'..='z' => u32::from(c).saturating_sub(u32::from('a')),
        '0'..='9' => u32::from(c).saturating_sub(u32::from('0')).saturating_add(26),
        _ => 63,
    };
    1u64.checked_shl(offset).unwrap_or(OTHER)
}

/// A label as the matcher reads it: its lower-cased characters, which of them start a word, and their mask.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Key {
    chars: Vec<char>,
    starts: Vec<bool>,
    mask: u64,
}

impl Key {
    fn of(label: &str) -> Key {
        let mut key = Key::default();
        let mut previous: Option<char> = None;
        'label: for c in label.chars() {
            let mut start = previous.is_none_or(|p| !p.is_alphanumeric());
            previous = Some(c);
            for folded in c.to_lowercase() {
                if key.chars.len() >= MAX_LABEL_CHARS {
                    break 'label;
                }
                key.chars.push(folded);
                key.starts.push(start);
                key.mask |= bit(folded);
                start = false;
            }
        }
        key
    }
}

/// A checked query: its lower-cased characters without white space, and their mask.
struct Query {
    chars: Vec<char>,
    mask: u64,
}

impl Query {
    fn parse(text: &str) -> Result<Query, PaletteRefusal> {
        let too_long = |limit: &str, max: usize| PaletteRefusal { code: "palette_query_too_long", detail: json!({"limit": limit, "max": max}) };
        if text.len() > MAX_QUERY_BYTES {
            return Err(too_long("bytes", MAX_QUERY_BYTES));
        }
        if let Some(at) = text.chars().position(char::is_control) {
            return Err(PaletteRefusal { code: "palette_query_control_character", detail: json!({"at": at}) });
        }
        if text.chars().filter(|c| !c.is_whitespace()).count() > MAX_QUERY_CHARS {
            return Err(too_long("characters", MAX_QUERY_CHARS));
        }
        let chars: Vec<char> = text.chars().filter(|c| !c.is_whitespace()).flat_map(char::to_lowercase).collect();
        let mask = chars.iter().fold(0u64, |m, c| m | bit(*c));
        Ok(Query { chars, mask })
    }
}

/// THE match predicate and its score (module docs): `None` when `query` is not a subsequence of `key`.
fn align(query: &[char], key: &Key) -> Option<i64> {
    if query.is_empty() {
        return Some(0);
    }
    let mut label = key.chars.iter();
    if !query.iter().all(|q| label.any(|h| h == q)) {
        return None;
    }
    // previous[j]: the best score of the query so far with its last character matched at label position j.
    let mut previous: Vec<Option<i64>> = Vec::new();
    for (i, q) in query.iter().enumerate() {
        let mut current: Vec<Option<i64>> = Vec::with_capacity(key.chars.len());
        // The best earlier match seen from position j, less the characters skipped since it.
        let mut carried: Option<i64> = None;
        let mut before: Option<i64> = None;
        for (j, (h, start)) in key.chars.iter().zip(&key.starts).enumerate() {
            if j > 0 {
                carried = carried.map(|c| c.saturating_sub(GAP_COST)).max(before);
            }
            let own = SCORE_MATCH.saturating_add(if *start { SCORE_WORD_START } else { 0 });
            let cell = if h != q {
                None
            } else if i == 0 {
                Some(own)
            } else {
                before.map(|b| b.saturating_add(SCORE_CONTIGUOUS)).max(carried).map(|best| best.saturating_add(own))
            };
            current.push(cell);
            before = previous.get(j).copied().flatten();
        }
        previous = current;
    }
    previous.into_iter().flatten().max()
}

/// The definition, for one label: `Ok(None)` when `query` does not match `label`, else its score. Refused like a
/// search ([`PaletteRefusal`]).
pub fn score(query: &str, label: &str) -> Result<Option<i64>, PaletteRefusal> {
    let query = Query::parse(query)?;
    Ok(align(&query.chars, &Key::of(label)))
}

/// The static row set and its index, built once ([`index`]).
pub struct PaletteIndex {
    rows: Vec<PaletteRow>,
    keys: Vec<Key>,
    by_id: HashMap<String, usize>,
    /// The first `palette_only` row.
    palette_only_from: usize,
}

impl PaletteIndex {
    /// The designed tree's leaves in tree order, then the `palette_only` commands in table order.
    pub fn rows(&self) -> &[PaletteRow] {
        &self.rows
    }

    fn build() -> PaletteIndex {
        let mut rows: Vec<PaletteRow> = Vec::new();
        for walked in menu_tree::template().bar.walk() {
            let node = walked.node;
            if node.kind == MenuNodeKind::Item && !node.data_label {
                rows.push(PaletteRow { id: node.id.clone(), label: node.label.clone(), home: Home::Menu { breadcrumb: walked.path.join(BREADCRUMB_SEPARATOR) }, alias_of: node.alias_of.clone() });
            }
        }
        let palette_only_from = rows.len();
        let catalog = action::ui_seed().ok();
        // A command's display name: its first catalog row's.
        let mut names: HashMap<&str, &str> = HashMap::new();
        for d in catalog.iter().flat_map(|c| c.rows()) {
            if let Some(id) = d.command_id.as_deref() {
                names.entry(id).or_insert(d.display_name.as_str());
            }
        }
        for (command, reason) in PALETTE_ONLY {
            let label = names.get(command).copied().unwrap_or(*command);
            rows.push(PaletteRow { id: (*command).to_owned(), label: label.to_owned(), home: Home::PaletteOnly(*reason), alias_of: None });
        }
        let keys = rows.iter().map(|r| Key::of(&r.label)).collect();
        let mut by_id = HashMap::with_capacity(rows.len());
        for (i, row) in rows.iter().enumerate() {
            by_id.entry(row.id.clone()).or_insert(i);
        }
        PaletteIndex { rows, keys, by_id, palette_only_from }
    }
}

/// The static row set and its index: one `OnceLock`, built on the first call and never again.
pub fn index() -> &'static PaletteIndex {
    static INDEX: OnceLock<PaletteIndex> = OnceLock::new();
    INDEX.get_or_init(PaletteIndex::build)
}

/// A row with the menu's record for it: `None` for a `palette_only` row (module docs).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Entry<'a> {
    pub row: &'a PaletteRow,
    pub availability: Option<&'a Availability>,
}

/// A matched row and its score.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit<'a> {
    pub entry: Entry<'a>,
    pub score: i64,
}

#[derive(Clone, Copy)]
enum At {
    /// A row of [`index`].
    Static(usize),
    /// A leaf the bar holds and the designed tree does not (a shell graft).
    Grafted(usize),
}

struct Slot<'a> {
    at: At,
    availability: Option<&'a Availability>,
}

/// The palette over one evaluated bar ([`view`]): every row in tree order.
pub struct Palette<'a> {
    index: &'static PaletteIndex,
    grafted: Vec<PaletteRow>,
    grafted_keys: Vec<Key>,
    slots: Vec<Slot<'a>>,
}

/// The palette over `bar`, the evaluation a host rendered (`Viewer::studio_menu`; MENU-INV-4): every leaf of `bar`
/// with that node's record, then every `palette_only` command. A leaf id is listed once; at most [`MAX_MENU_NODES`]
/// leaves are read.
pub fn view(bar: &MenuBar) -> Palette<'_> {
    fn go<'a>(node: &'a MenuNode, path: &mut Vec<&'a str>, seen: &mut HashSet<&'a str>, out: &mut Palette<'a>) {
        path.push(node.label.as_str());
        if node.kind == MenuNodeKind::Item && !node.data_label && out.slots.len() < MAX_MENU_NODES && seen.insert(node.id.as_str()) {
            let index = out.index;
            let at = match index.by_id.get(node.id.as_str()) {
                Some(i) if *i < index.palette_only_from => At::Static(*i),
                _ => {
                    let row = PaletteRow { id: node.id.clone(), label: node.label.clone(), home: Home::Menu { breadcrumb: path.join(BREADCRUMB_SEPARATOR) }, alias_of: node.alias_of.clone() };
                    out.grafted_keys.push(Key::of(&row.label));
                    out.grafted.push(row);
                    At::Grafted(out.grafted.len().saturating_sub(1))
                }
            };
            out.slots.push(Slot { at, availability: Some(&node.availability) });
        }
        for child in &node.children {
            go(child, path, seen, out);
        }
        path.pop();
    }
    let index = index();
    let mut out = Palette { index, grafted: Vec::new(), grafted_keys: Vec::new(), slots: Vec::new() };
    let mut seen = HashSet::new();
    let mut path = Vec::new();
    for title in &bar.titles {
        go(title, &mut path, &mut seen, &mut out);
    }
    for i in index.palette_only_from..index.rows.len() {
        out.slots.push(Slot { at: At::Static(i), availability: None });
    }
    out
}

impl Palette<'_> {
    fn row(&self, at: At) -> Option<(&PaletteRow, &Key)> {
        match at {
            At::Static(i) => self.index.rows.get(i).zip(self.index.keys.get(i)),
            At::Grafted(i) => self.grafted.get(i).zip(self.grafted_keys.get(i)),
        }
    }

    /// The number of rows.
    pub fn len(&self) -> usize {
        self.slots.len()
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// Every row in tree order.
    pub fn entries(&self) -> Vec<Entry<'_>> {
        self.slots.iter().filter_map(|s| self.row(s.at).map(|(row, _)| Entry { row, availability: s.availability })).collect()
    }

    /// The row with `id`.
    pub fn entry(&self, id: &str) -> Option<Entry<'_>> {
        self.slots.iter().find_map(|s| self.row(s.at).filter(|(row, _)| row.id == id).map(|(row, _)| Entry { row, availability: s.availability }))
    }

    fn matched(&self, query: &str, indexed: bool) -> Result<Vec<Hit<'_>>, PaletteRefusal> {
        let query = Query::parse(query)?;
        let mut hits: Vec<Hit<'_>> = Vec::new();
        for slot in &self.slots {
            let Some((row, key)) = self.row(slot.at) else { continue };
            if indexed && (query.mask & !key.mask) != 0 {
                continue;
            }
            if let Some(score) = align(&query.chars, key) {
                hits.push(Hit { entry: Entry { row, availability: slot.availability }, score });
            }
        }
        // A stable sort: equal scores keep tree order.
        hits.sort_by(|a, b| b.score.cmp(&a.score));
        Ok(hits)
    }

    /// The rows `query` matches, best first (module docs), through the index.
    pub fn search(&self, query: &str) -> Result<Vec<Hit<'_>>, PaletteRefusal> {
        self.matched(query, true)
    }

    /// The same answer by the definition alone: every row is aligned, no mask is read.
    pub fn search_plain(&self, query: &str) -> Result<Vec<Hit<'_>>, PaletteRefusal> {
        self.matched(query, false)
    }
}

impl Viewer {
    /// Runs palette row `id` over the evaluation the host rendered. A leaf row runs as its menu leaf
    /// ([`Viewer::run_menu_leaf_in`]: the same command, parameters, undo step and refusals; an alias runs its
    /// primary). A `palette_only` row is refused `palette_only_not_runnable` and runs nothing (this slice lists these
    /// commands; running them is a later lane). Anything else is `palette_row_unknown`.
    pub fn run_palette_row_in(&mut self, bar: &MenuBar, state: &MenuState, id: &str) -> Result<MenuRun, Box<MenuRefusal>> {
        if bar.find(id).is_some_and(|n| n.kind == MenuNodeKind::Item && !n.data_label) {
            return self.run_menu_leaf_in(bar, state, id);
        }
        match PALETTE_ONLY.iter().find(|(command, _)| *command == id) {
            Some((command, reason)) => Err(Box::new(MenuRefusal { code: "palette_only_not_runnable".to_owned(), availability: None, command: Some((*command).to_owned()), detail: json!({"reason": reason.code()}) })),
            None => Err(Box::new(MenuRefusal { code: "palette_row_unknown".to_owned(), availability: None, command: None, detail: Value::Null })),
        }
    }
}
