/// The seven places a work packet can be. `Review` is shown to the operator as "Your turn".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Status { Planned, Active, Review, Blocked, Parked, Done, Abandoned }

/// Column order on a board.
pub const ORDER: [Status; 7] = [
    Status::Planned, Status::Active, Status::Review, Status::Blocked,
    Status::Parked, Status::Done, Status::Abandoned,
];

impl Status {
    /// Exact lower-case words only; anything else is outside the vocabulary.
    pub fn parse(s: &str) -> Option<Status> {
        ORDER.iter().copied().find(|status| status.as_str() == s)
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Planned => "planned", Status::Active => "active", Status::Review => "review",
            Status::Blocked => "blocked", Status::Parked => "parked", Status::Done => "done",
            Status::Abandoned => "abandoned",
        }
    }
    /// Plain-language column name.
    pub fn label(self) -> &'static str {
        match self {
            Status::Planned => "Planned", Status::Active => "Active", Status::Review => "Your turn",
            Status::Blocked => "Blocked", Status::Parked => "Parked", Status::Done => "Done",
            Status::Abandoned => "Abandoned",
        }
    }
    /// Done and Abandoned carry a verdict; every other status has none.
    pub fn is_closed(self) -> bool { matches!(self, Status::Done | Status::Abandoned) }
}
