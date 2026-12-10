//! Validation of a whole DNS answer set for one request.

use crate::{classify, Refusal};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

/// Bounds and exceptions for [`validate_answers`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnswerPolicy {
    /// The largest answer set accepted; a larger set is refused whole.
    pub max_answers: usize,
    /// Exact socket addresses (address and port, and for IPv6 also flow info
    /// and scope id) accepted even though [`classify`] refuses their address.
    pub permit: Vec<SocketAddr>,
}

/// Checks every answer for a request to `port`; any refusal refuses the set.
///
/// In order: an empty set is `no-answer` (address 0.0.0.0); more than
/// `policy.max_answers` answers is `too-many-answers` (address of the first
/// answer past the bound). Then, answer by answer: a port other than `port` is
/// `port-mismatch`; an address other than `host_literal`, when the host was an
/// IP literal, is `literal-mismatch`; an answer exactly in `policy.permit` is
/// accepted; any other answer must pass [`classify`].
pub fn validate_answers(
    host_literal: Option<IpAddr>,
    port: u16,
    answers: &[SocketAddr],
    policy: &AnswerPolicy,
) -> Result<(), Refusal> {
    if answers.is_empty() {
        return Err(Refusal {
            address: IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            rule: "no-answer",
        });
    }
    if answers.len() > policy.max_answers {
        return Err(Refusal {
            address: answers[policy.max_answers].ip(),
            rule: "too-many-answers",
        });
    }
    for answer in answers {
        let refuse = |rule| Refusal {
            address: answer.ip(),
            rule,
        };
        if answer.port() != port {
            return Err(refuse("port-mismatch"));
        }
        if host_literal.is_some_and(|literal| literal != answer.ip()) {
            return Err(refuse("literal-mismatch"));
        }
        if !policy.permit.contains(answer) {
            classify(answer.ip())?;
        }
    }
    Ok(())
}
