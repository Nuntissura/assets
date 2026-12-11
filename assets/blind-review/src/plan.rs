//! Contact-sheet cell plan: per item in display order, the reference cell then one cell per slot,
//! with the labels to print. No pixels; the host renders.

use serde::{Deserialize, Serialize};

use crate::key::AnswerKey;
use crate::set::ReviewSet;

/// Label of the reference cell.
pub const REFERENCE_LABEL: &str = "her";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CellKind {
    Reference,
    Slot,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cell {
    pub kind: CellKind,
    /// `her`, `A`, `B`, ...
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<char>,
    /// Reference: the item's reference ref (`None`: the host shows its reference pool).
    /// Slot: `None` in the public plan; the candidate ref in the backend plan (`cell_plan_with_images`).
    pub image: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Row {
    pub n: u32,
    /// Row label to print, the display number (`"13"`).
    pub label: String,
    pub item: String,
    pub group: String,
    pub cells: Vec<Cell>,
}

fn rows(set: &ReviewSet, key: Option<&AnswerKey>) -> Vec<Row> {
    set.items
        .iter()
        .map(|it| {
            let mut cells = Vec::with_capacity(set.slots.len() + 1);
            cells.push(Cell {
                kind: CellKind::Reference,
                label: REFERENCE_LABEL.to_string(),
                slot: None,
                image: it.reference.clone(),
            });
            for &c in &set.slots {
                cells.push(Cell {
                    kind: CellKind::Slot,
                    label: c.to_string(),
                    slot: Some(c),
                    image: key.and_then(|k| k.image_at(it.n, c)).map(str::to_string),
                });
            }
            Row { n: it.n, label: it.n.to_string(), item: it.id.clone(), group: it.group.clone(), cells }
        })
        .collect()
}

/// Public plan: slot cells carry letters only. Safe to send to a GUI before reveal.
pub fn cell_plan(set: &ReviewSet) -> Vec<Row> {
    rows(set, None)
}

/// Backend plan: slot cells also carry the candidate refs from the key, for a host that renders
/// blind strips itself. Labels stay letters; arm names never appear.
pub fn cell_plan_with_images(set: &ReviewSet, key: &AnswerKey) -> Vec<Row> {
    rows(set, Some(key))
}

/// Split rows into pages of `per_page` rows (`per_page` 0 is treated as 1).
pub fn cell_pages(rows: &[Row], per_page: usize) -> Vec<Vec<Row>> {
    rows.chunks(per_page.max(1)).map(<[Row]>::to_vec).collect()
}
