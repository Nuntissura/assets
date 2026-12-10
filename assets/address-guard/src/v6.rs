//! IPv6 rules: IPv4-mapped addresses are classified as their IPv4 address;
//! everything else is allowed only inside 2000::/3 minus four special ranges.
//! NAT64 (64:ff9b::/96, 64:ff9b:1::/48) and 6to4 (2002::/16) are refused
//! outright and never unwrapped. `Ipv6Addr::to_ipv4` is never used: it maps
//! `::1` to 0.0.0.1.

use std::net::Ipv6Addr;

struct Range {
    start: u128,
    len: u32,
    rule: &'static str,
}

const fn range(segments: [u16; 8], len: u32, rule: &'static str) -> Range {
    let [a, b, c, d, e, f, g, h] = segments;
    Range {
        start: u128::from_be_bytes(Ipv6Addr::new(a, b, c, d, e, f, g, h).octets()),
        len,
        rule,
    }
}

/// Refused ranges inside 2000::/3; they do not overlap.
const GLOBAL_EXCEPTIONS: [Range; 4] = [
    // IETF protocol assignments, Teredo 2001::/32 included.
    range([0x2001, 0, 0, 0, 0, 0, 0, 0], 23, "v6-ietf"),
    range([0x2001, 0x0db8, 0, 0, 0, 0, 0, 0], 32, "v6-documentation"),
    range([0x2002, 0, 0, 0, 0, 0, 0, 0], 16, "v6-6to4"),
    // 3fff::/20 (documentation) is inside.
    range([0x3ff0, 0, 0, 0, 0, 0, 0, 0], 12, "v6-3ff0"),
];

/// The cloud instance metadata address (fd00:ec2::254); it lies outside
/// 2000::/3 and answers its own rule.
const CLOUD_METADATA: Ipv6Addr = Ipv6Addr::new(0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254);

/// The refusing rule for `address`, or `None` when it is allowed.
pub(crate) fn rule(address: Ipv6Addr) -> Option<&'static str> {
    if let Some(mapped) = address.to_ipv4_mapped() {
        return crate::v4::mapped_rule(mapped);
    }
    if address == CLOUD_METADATA {
        return Some("cloud-metadata");
    }
    let value = u128::from(address);
    if value >> 125 != 0b001 {
        return Some("v6-not-global-unicast");
    }
    GLOBAL_EXCEPTIONS
        .iter()
        .find(|range| value >> (128 - range.len) == range.start >> (128 - range.len))
        .map(|range| range.rule)
}
