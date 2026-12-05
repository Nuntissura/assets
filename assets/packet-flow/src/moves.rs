use crate::status::Status;

/// What the caller wants. Text fields are trimmed; blank counts as not given.
#[derive(Debug, Clone)]
pub struct MoveInput<'a> {
    pub to: Status,
    pub to_rank: Option<i64>,
    pub verdict: Option<&'a str>,
    pub reason: Option<&'a str>,
    pub ask: Option<&'a str>,
    pub blocker: Option<&'a str>,
    pub next: Option<&'a str>,
}

impl<'a> MoveInput<'a> {
    /// A plain move with nothing else given.
    pub fn to(to: Status) -> Self {
        MoveInput { to, to_rank: None, verdict: None, reason: None, ask: None, blocker: None, next: None }
    }
}

/// The packet as it is now. `status` is raw text and may be outside the vocabulary.
#[derive(Debug, Clone, Copy, Default)]
pub struct Current<'a> {
    pub status: &'a str,
    pub next: Option<&'a str>,
    pub blocker: Option<&'a str>,
    pub ask: Option<&'a str>,
}

/// One field to write: `None` clears it (null). `rank` is a decimal integer in text.
pub type Edit = (&'static str, Option<String>);

fn given<'a>(value: Option<&'a str>) -> Option<&'a str> {
    value.map(str::trim).filter(|text| !text.is_empty())
}

fn put(edits: &mut Vec<Edit>, key: &'static str, value: Option<String>) {
    match edits.iter_mut().find(|(name, _)| *name == key) {
        Some(edit) => edit.1 = value,
        None => edits.push((key, value)),
    }
}

/// The field edits a move makes, or a refusal in plain words. The caller adds `updated`
/// and never writes anything on a refusal. At most one edit per key.
pub fn check_move(current: &Current, input: &MoveInput) -> Result<Vec<Edit>, String> {
    let to = input.to;
    let from = Status::parse(current.status);
    let next = given(input.next);
    let mut edits: Vec<Edit> = Vec::new();

    if from == Some(to) {
        if let Some(rank) = input.to_rank { put(&mut edits, "rank", Some(rank.to_string())); }
        if let Some(text) = next { put(&mut edits, "next", Some(text.to_string())); }
        if edits.is_empty() { return Err(format!("The card is already in {}.", to.label())); }
        return bounded(edits);
    }

    put(&mut edits, "status", Some(to.as_str().to_string()));
    if from == Some(Status::Review) { put(&mut edits, "ask", None); }
    if from == Some(Status::Blocked) { put(&mut edits, "blocker", None); }
    if from.is_some_and(Status::is_closed) { put(&mut edits, "verdict", None); }
    if let Some(text) = next { put(&mut edits, "next", Some(text.to_string())); }

    match to {
        Status::Planned | Status::Active => {}
        Status::Done => match given(input.verdict) {
            Some(verdict @ ("pass" | "fail")) => put(&mut edits, "verdict", Some(verdict.to_string())),
            _ => return Err("Done needs a verdict: pass or fail.".to_string()),
        },
        Status::Abandoned => {
            let reason = given(input.reason).ok_or_else(|| "Abandoned needs a reason.".to_string())?;
            put(&mut edits, "verdict", Some("fail".to_string()));
            put(&mut edits, "next", Some(format!("Abandoned: {reason}")));
        }
        Status::Review => {
            let ask = given(input.ask).ok_or_else(|| "Your turn needs a question for the operator.".to_string())?;
            put(&mut edits, "ask", Some(ask.to_string()));
        }
        Status::Blocked => {
            let blocker = given(input.blocker).ok_or_else(|| "Blocked needs what is blocking it.".to_string())?;
            put(&mut edits, "blocker", Some(blocker.to_string()));
        }
        Status::Parked => {
            if next.is_none() && given(current.next).is_none() {
                return Err("Parked needs a next step, so it can be picked up later.".to_string());
            }
        }
    }
    if let Some(rank) = input.to_rank { put(&mut edits, "rank", Some(rank.to_string())); }
    bounded(edits)
}

/// Every text a move writes keeps to the taskboard asset's long-text limit.
fn bounded(edits: Vec<Edit>) -> Result<Vec<Edit>, String> {
    for (_, value) in &edits {
        if let Some(text) = value { crate::bridge::check_text(text)?; }
    }
    Ok(edits)
}
