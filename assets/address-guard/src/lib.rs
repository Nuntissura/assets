//! Address guard for outbound HTTP clients: classifies an IP address as an
//! allowed public unicast address or refuses it with a stable rule id, and
//! validates a whole DNS answer set for one request.
//!
//! It is at least as strict as both private checks of Ferric_Forager
//! (fforager-net `public_address`, fforager-transport `is_allowed_public_*`);
//! `tests/ferric_parity.rs` proves that against their lists. No dependencies,
//! no I/O, no lookups: the host resolves names and passes the answers in.
//! README.md is the manual.

#![forbid(unsafe_code)]

mod answers;
mod v4;
mod v6;

pub use answers::{validate_answers, AnswerPolicy};

use std::net::IpAddr;

/// Why an address or answer set was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Refusal {
    /// The address that was refused.
    pub address: IpAddr,
    /// The stable rule id, for example `v4-loopback` or `v6-mapped>v4-private-10`.
    pub rule: &'static str,
}

/// `Ok` only for an allowed unicast address; otherwise the refusing rule.
///
/// IPv4: refused in 0/8, 10/8, 127/8, 224/3, 100.64/10, 169.254/16
/// (169.254.169.254 answers `cloud-metadata`), 172.16/12, 192.0.0/24,
/// 192.0.2/24, 192.31.196/24, 192.52.193/24, 192.88.99/24, 192.168/16,
/// 192.175.48/24, 198.18/15, 198.51.100/24 and 203.0.113/24.
///
/// IPv6: an IPv4-mapped address (::ffff:0:0/96) is classified as its IPv4
/// address with the rule prefixed `v6-mapped>`; fd00:ec2::254 answers
/// `cloud-metadata`; anything outside 2000::/3 is `v6-not-global-unicast`;
/// inside it 2001::/23, 2001:db8::/32, 2002::/16 and 3ff0::/12 are refused.
pub fn classify(addr: IpAddr) -> Result<(), Refusal> {
    let rule = match addr {
        IpAddr::V4(address) => v4::rule(address),
        IpAddr::V6(address) => v6::rule(address),
    };
    match rule {
        None => Ok(()),
        Some(rule) => Err(Refusal {
            address: addr,
            rule,
        }),
    }
}
