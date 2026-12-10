//! IPv4 table: the union of both Ferric_Forager IPv4 checks (fforager-net
//! `public_v4`, fforager-transport `is_allowed_public_v4`) plus cloud metadata.

use std::net::Ipv4Addr;

struct Range {
    start: u32,
    len: u32,
    rule: &'static str,
    mapped: &'static str,
}

macro_rules! range {
    ([$a:literal, $b:literal, $c:literal, $d:literal] / $len:literal, $rule:literal) => {
        Range {
            start: u32::from_be_bytes([$a, $b, $c, $d]),
            len: $len,
            rule: $rule,
            mapped: concat!("v6-mapped>", $rule),
        }
    };
}

/// The ranges do not overlap, so their order does not matter.
const RANGES: [Range; 17] = [
    range!([0, 0, 0, 0] / 8, "v4-this-network"),
    range!([10, 0, 0, 0] / 8, "v4-private-10"),
    range!([127, 0, 0, 0] / 8, "v4-loopback"),
    // 224.0.0.0 to 255.255.255.255: multicast, reserved and limited broadcast.
    range!([224, 0, 0, 0] / 3, "v4-multicast-reserved"),
    range!([100, 64, 0, 0] / 10, "v4-cgnat"),
    range!([169, 254, 0, 0] / 16, "v4-link-local"),
    range!([172, 16, 0, 0] / 12, "v4-private-172"),
    range!([192, 0, 0, 0] / 24, "v4-ietf"),
    range!([192, 0, 2, 0] / 24, "v4-documentation"),
    range!([192, 31, 196, 0] / 24, "v4-as112"),
    range!([192, 52, 193, 0] / 24, "v4-amt"),
    range!([192, 88, 99, 0] / 24, "v4-relay-6to4"),
    range!([192, 168, 0, 0] / 16, "v4-private-192"),
    range!([192, 175, 48, 0] / 24, "v4-as112-direct"),
    range!([198, 18, 0, 0] / 15, "v4-benchmarking"),
    range!([198, 51, 100, 0] / 24, "v4-documentation"),
    range!([203, 0, 113, 0] / 24, "v4-documentation"),
];

/// The cloud instance metadata address; it lies inside 169.254.0.0/16 and
/// answers its own rule.
const CLOUD_METADATA: Ipv4Addr = Ipv4Addr::new(169, 254, 169, 254);

/// The refusing rule for `address`, or `None` when it is allowed.
pub(crate) fn rule(address: Ipv4Addr) -> Option<&'static str> {
    lookup(address).map(|(rule, _)| rule)
}

/// The rule for `address` seen inside an IPv4-mapped IPv6 address.
pub(crate) fn mapped_rule(address: Ipv4Addr) -> Option<&'static str> {
    lookup(address).map(|(_, mapped)| mapped)
}

fn lookup(address: Ipv4Addr) -> Option<(&'static str, &'static str)> {
    if address == CLOUD_METADATA {
        return Some(("cloud-metadata", "v6-mapped>cloud-metadata"));
    }
    let value = u32::from(address);
    RANGES
        .iter()
        .find(|range| value >> (32 - range.len) == range.start >> (32 - range.len))
        .map(|range| (range.rule, range.mapped))
}
