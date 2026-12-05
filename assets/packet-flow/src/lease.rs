use crate::time::{format_rfc3339_utc, parse_rfc3339};

/// The holder name that may release or take over anyone's checkout.
pub const OPERATOR: &str = "operator";
pub const DEFAULT_CHECKOUT_MINUTES: i64 = 60;

/// Who is working on a card right now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lease {
    Free,
    Held { by: String, expires: String },
    /// The checkout ran out (or its end time cannot be read). Shown, never taken silently.
    Stale { by: String, expired: String },
}

/// `now` is seconds since 1970-01-01T00:00:00Z. A holder without a readable end time is stale.
pub fn lease_state(claimed_by: Option<&str>, claim_expires: Option<&str>, now: i64) -> Lease {
    let Some(by) = claimed_by.map(str::trim).filter(|name| !name.is_empty()) else { return Lease::Free };
    let raw = claim_expires.map(str::trim).unwrap_or("");
    match parse_rfc3339(raw) {
        Some(until) if until > now => Lease::Held { by: by.to_string(), expires: raw.to_string() },
        _ => Lease::Stale { by: by.to_string(), expired: raw.to_string() },
    }
}

/// May `by` check the card out (or renew)? A free card: anyone. A held card: only its
/// holder. A stale card: its old holder or the operator.
pub fn check_claim(lease: &Lease, by: &str) -> Result<(), String> {
    let by = by.trim();
    if by.is_empty() { return Err("A checkout needs a name.".to_string()); }
    match lease {
        Lease::Free => Ok(()),
        Lease::Held { by: holder, expires } if holder != by =>
            Err(format!("Checked out by {holder} until {expires}.")),
        Lease::Stale { by: holder, .. } if holder != by && by != OPERATOR =>
            Err(format!("{holder} left this checked out. Only {holder} or the operator can take it over.")),
        _ => Ok(()),
    }
}

/// May `by` hand the card back? Its holder or the operator. Releasing a free card is fine.
pub fn check_release(lease: &Lease, by: &str) -> Result<(), String> {
    let by = by.trim();
    match lease {
        Lease::Free => Ok(()),
        Lease::Held { by: holder, .. } | Lease::Stale { by: holder, .. } if holder != by && by != OPERATOR =>
            Err(format!("Checked out by {holder}. Only {holder} or the operator can release it.")),
        _ => Ok(()),
    }
}

/// End time of a checkout that starts `now`. `minutes` of `None` or below 1 means the default.
pub fn claim_expiry(now: i64, minutes: Option<i64>) -> String {
    let minutes = minutes.filter(|m| *m >= 1).unwrap_or(DEFAULT_CHECKOUT_MINUTES);
    format_rfc3339_utc(now.saturating_add(minutes.saturating_mul(60)))
}
