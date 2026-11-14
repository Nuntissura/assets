//! The command palette's model (lane SMB-PALETTE-MODEL-1; [STU-SHL-041], MENU-INV-6). RED COMMIT: the public shape
//! only, so `tests/viewer_palette.rs` compiles and fails; no row, no matcher, nothing runs. The next commit builds it.
#![deny(clippy::arithmetic_side_effects)]

use super::Viewer;
use super::menu_tree::{MenuRefusal, MenuRun, MenuState, Unreached};
use hsk_studio_controls::menu::{Availability, MenuBar};
use serde_json::Value;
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

/// A refused query.
#[derive(Clone, Debug, PartialEq)]
pub struct PaletteRefusal {
    pub code: &'static str,
    pub detail: Value,
}

/// The definition, for one label. Not built in this commit.
pub fn score(_query: &str, _label: &str) -> Result<Option<i64>, PaletteRefusal> {
    Ok(None)
}

/// The static row set and its index. Not built in this commit: no rows.
pub struct PaletteIndex {
    rows: Vec<PaletteRow>,
}

impl PaletteIndex {
    pub fn rows(&self) -> &[PaletteRow] {
        &self.rows
    }
}

/// The static row set and its index.
pub fn index() -> &'static PaletteIndex {
    static INDEX: OnceLock<PaletteIndex> = OnceLock::new();
    INDEX.get_or_init(|| PaletteIndex { rows: Vec::new() })
}

/// A row with the menu's record for it.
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

/// The palette over one evaluated bar. Not built in this commit: no rows.
pub struct Palette<'a> {
    entries: Vec<Entry<'a>>,
}

/// The palette over `bar`.
pub fn view(_bar: &MenuBar) -> Palette<'_> {
    Palette { entries: Vec::new() }
}

impl Palette<'_> {
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn entries(&self) -> Vec<Entry<'_>> {
        self.entries.clone()
    }

    pub fn entry(&self, id: &str) -> Option<Entry<'_>> {
        self.entries.iter().find(|e| e.row.id == id).copied()
    }

    pub fn search(&self, _query: &str) -> Result<Vec<Hit<'_>>, PaletteRefusal> {
        Ok(Vec::new())
    }

    pub fn search_plain(&self, _query: &str) -> Result<Vec<Hit<'_>>, PaletteRefusal> {
        Ok(Vec::new())
    }
}

impl Viewer {
    /// Runs palette row `id`. Not built in this commit: every id is refused `palette_not_built`.
    pub fn run_palette_row_in(&mut self, _bar: &MenuBar, _state: &MenuState, _id: &str) -> Result<MenuRun, Box<MenuRefusal>> {
        Err(Box::new(MenuRefusal { code: "palette_not_built".to_owned(), availability: None, command: None, detail: Value::Null }))
    }
}
