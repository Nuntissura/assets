use std::cmp::Ordering;

/// Gap between neighbouring cards after a renumber.
pub const RANK_STEP: i64 = 1000;

/// A rank strictly between two neighbours (`above` is the card over the drop place).
/// `None` means no gap is left: renumber the column with [`renumber`] and ask again.
pub fn rank_between(above: Option<i64>, below: Option<i64>) -> Option<i64> {
    match (above, below) {
        (None, None) => Some(RANK_STEP),
        (Some(a), None) => a.checked_add(RANK_STEP),
        (None, Some(b)) => { let mid = b / 2; (b > 0 && mid > 0 && mid < b).then_some(mid) }
        (Some(a), Some(b)) => {
            if a >= b { return None; }
            let mid = a + (b - a) / 2;
            (mid > a).then_some(mid)
        }
    }
}

/// Fresh ranks for a column of `count` cards, top to bottom: 1000, 2000, ...
pub fn renumber(count: usize) -> Vec<i64> {
    (1..=count as i64).map(|place| place * RANK_STEP).collect()
}

/// Order inside a column: ranked cards first, lowest rank on top; unranked cards after
/// them, newest `updated` first. Equal cards keep their given order when sorted stably.
pub fn column_order(a: (Option<i64>, Option<&str>), b: (Option<i64>, Option<&str>)) -> Ordering {
    match (a.0, b.0) {
        (Some(x), Some(y)) => x.cmp(&y),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => b.1.unwrap_or("").cmp(a.1.unwrap_or("")),
    }
}
