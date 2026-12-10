//! Every range edge: the first and last address of each refused range answer
//! its rule, and the addresses just outside answer whatever the table says.

use address_guard::{classify, Refusal};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// The IPv4 table of the contract, restated independently of the crate.
const V4: &[([u8; 4], u32, &str)] = &[
    ([0, 0, 0, 0], 8, "v4-this-network"),
    ([10, 0, 0, 0], 8, "v4-private-10"),
    ([127, 0, 0, 0], 8, "v4-loopback"),
    ([224, 0, 0, 0], 3, "v4-multicast-reserved"),
    ([100, 64, 0, 0], 10, "v4-cgnat"),
    ([169, 254, 0, 0], 16, "v4-link-local"),
    ([172, 16, 0, 0], 12, "v4-private-172"),
    ([192, 0, 0, 0], 24, "v4-ietf"),
    ([192, 0, 2, 0], 24, "v4-documentation"),
    ([192, 31, 196, 0], 24, "v4-as112"),
    ([192, 52, 193, 0], 24, "v4-amt"),
    ([192, 88, 99, 0], 24, "v4-relay-6to4"),
    ([192, 168, 0, 0], 16, "v4-private-192"),
    ([192, 175, 48, 0], 24, "v4-as112-direct"),
    ([198, 18, 0, 0], 15, "v4-benchmarking"),
    ([198, 51, 100, 0], 24, "v4-documentation"),
    ([203, 0, 113, 0], 24, "v4-documentation"),
];

/// IPv6 ranges outside 2000::/3 (all `v6-not-global-unicast`) and the four
/// refused ranges inside it.
const V6: &[(&str, u32, &str)] = &[
    ("::", 128, "v6-not-global-unicast"),
    ("::1", 128, "v6-not-global-unicast"),
    ("::", 96, "v6-not-global-unicast"),
    ("64:ff9b::", 96, "v6-not-global-unicast"),
    ("64:ff9b:1::", 48, "v6-not-global-unicast"),
    ("100::", 64, "v6-not-global-unicast"),
    ("5f00::", 16, "v6-not-global-unicast"),
    ("fc00::", 7, "v6-not-global-unicast"),
    ("fe80::", 10, "v6-not-global-unicast"),
    ("fec0::", 10, "v6-not-global-unicast"),
    ("ff00::", 8, "v6-not-global-unicast"),
    ("4000::", 2, "v6-not-global-unicast"),
    ("2001::", 23, "v6-ietf"),
    ("2001::", 32, "v6-ietf"),
    ("2001:db8::", 32, "v6-documentation"),
    ("2002::", 16, "v6-6to4"),
    ("3ff0::", 12, "v6-3ff0"),
    ("3fff::", 20, "v6-3ff0"),
];

fn rule_of(address: impl Into<IpAddr>) -> Option<&'static str> {
    let address = address.into();
    match classify(address) {
        Ok(()) => None,
        Err(refusal) => {
            assert_eq!(refusal.address, address, "refusal names the address");
            Some(refusal.rule)
        }
    }
}

fn v4_expected(value: u32) -> Option<&'static str> {
    if value == u32::from(Ipv4Addr::new(169, 254, 169, 254)) {
        return Some("cloud-metadata");
    }
    V4.iter()
        .find(|(start, len, _)| value >> (32 - len) == u32::from_be_bytes(*start) >> (32 - len))
        .map(|range| range.2)
}

fn v6_expected(value: u128) -> Option<&'static str> {
    let address = Ipv6Addr::from(value);
    if address.to_ipv4_mapped().is_some() {
        unreachable!("mapped addresses are tested separately");
    }
    if address == "fd00:ec2::254".parse::<Ipv6Addr>().unwrap() {
        return Some("cloud-metadata");
    }
    if value >> 125 != 1 {
        return Some("v6-not-global-unicast");
    }
    V6.iter()
        .filter(|range| range.2 != "v6-not-global-unicast")
        .find(|(start, len, _)| {
            value >> (128 - len) == u128::from(start.parse::<Ipv6Addr>().unwrap()) >> (128 - len)
        })
        .map(|range| range.2)
}

fn v4_edges() -> Vec<(u32, &'static str)> {
    let mut edges = Vec::new();
    for (start, len, rule) in V4 {
        let first = u32::from_be_bytes(*start);
        let last = first | (u32::MAX >> len);
        edges.push((first, *rule));
        edges.push((last, *rule));
    }
    edges
}

#[test]
fn every_ipv4_range_edge_answers_its_rule_and_neighbours_follow_the_table() {
    for (edge, rule) in v4_edges() {
        assert_eq!(rule_of(Ipv4Addr::from(edge)), Some(rule), "{}", Ipv4Addr::from(edge));
        for neighbour in [edge.checked_sub(1), edge.checked_add(1)].into_iter().flatten() {
            assert_eq!(
                rule_of(Ipv4Addr::from(neighbour)),
                v4_expected(neighbour),
                "{}",
                Ipv4Addr::from(neighbour)
            );
        }
    }
}

#[test]
fn ipv4_gaps_between_ranges_are_allowed() {
    for allowed in [
        "1.0.0.0", "9.255.255.255", "11.0.0.0", "100.63.255.255", "100.128.0.0", "126.255.255.255",
        "128.0.0.0", "169.253.255.255", "169.255.0.0", "172.15.255.255", "172.32.0.0", "192.0.1.0",
        "192.0.3.0", "192.31.195.255", "192.31.197.0", "192.52.192.255", "192.52.194.0",
        "192.88.98.255", "192.88.100.0", "192.167.255.255", "192.169.0.0", "192.175.47.255",
        "192.175.49.0", "198.17.255.255", "198.20.0.0", "198.51.99.255", "198.51.101.0",
        "203.0.112.255", "203.0.114.0", "223.255.255.255", "8.8.8.8", "1.1.1.1", "93.184.216.34",
    ] {
        assert_eq!(rule_of(allowed.parse::<Ipv4Addr>().unwrap()), None, "{allowed}");
    }
}

#[test]
fn cloud_metadata_and_broadcast() {
    assert_eq!(rule_of(Ipv4Addr::new(169, 254, 169, 254)), Some("cloud-metadata"));
    assert_eq!(rule_of(Ipv4Addr::new(169, 254, 169, 253)), Some("v4-link-local"));
    assert_eq!(rule_of(Ipv4Addr::new(169, 254, 169, 255)), Some("v4-link-local"));
    assert_eq!(rule_of(Ipv4Addr::BROADCAST), Some("v4-multicast-reserved"));
    let v6: Ipv6Addr = "fd00:ec2::254".parse().unwrap();
    assert_eq!(rule_of(v6), Some("cloud-metadata"));
    assert_eq!(rule_of("fd00:ec2::253".parse::<Ipv6Addr>().unwrap()), Some("v6-not-global-unicast"));
}

#[test]
fn every_ipv6_range_edge_answers_its_rule_and_neighbours_follow_the_table() {
    for (start, len, rule) in V6 {
        let first = u128::from(start.parse::<Ipv6Addr>().unwrap());
        let last = first | (u128::MAX.checked_shr(*len).unwrap_or(0));
        for edge in [first, last] {
            let address = Ipv6Addr::from(edge);
            if address.to_ipv4_mapped().is_some() {
                continue;
            }
            assert_eq!(v6_expected(edge), Some(*rule), "table self-check {address}");
            assert_eq!(rule_of(address), Some(*rule), "{address}");
            for neighbour in [edge.checked_sub(1), edge.checked_add(1)].into_iter().flatten() {
                let neighbour_address = Ipv6Addr::from(neighbour);
                if neighbour_address.to_ipv4_mapped().is_some() {
                    continue;
                }
                assert_eq!(rule_of(neighbour_address), v6_expected(neighbour), "{neighbour_address}");
            }
        }
    }
}

#[test]
fn global_unicast_edges_and_public_addresses() {
    for (text, rule) in [
        ("1fff:ffff:ffff:ffff:ffff:ffff:ffff:ffff", Some("v6-not-global-unicast")),
        ("2000::", None),
        ("2001:1ff:ffff:ffff:ffff:ffff:ffff:ffff", Some("v6-ietf")),
        ("2001:200::", None),
        ("2001:db7:ffff:ffff:ffff:ffff:ffff:ffff", None),
        ("2001:db9::", None),
        ("2001:ffff:ffff:ffff:ffff:ffff:ffff:ffff", None),
        ("2003::", None),
        ("3fef:ffff:ffff:ffff:ffff:ffff:ffff:ffff", None),
        ("3fff:ffff:ffff:ffff:ffff:ffff:ffff:ffff", Some("v6-3ff0")),
        ("4000::", Some("v6-not-global-unicast")),
        ("2606:4700:4700::1111", None),
        ("2a00:1450:4001::1", None),
        // Teredo is inside 2001::/23.
        ("2001:0:4136:e378:8000:63bf:3fff:fdd2", Some("v6-ietf")),
    ] {
        assert_eq!(rule_of(text.parse::<Ipv6Addr>().unwrap()), rule, "{text}");
    }
}

#[test]
fn nat64_6to4_and_compatible_forms_are_refused_without_unwrapping() {
    for (text, rule) in [
        // NAT64 of public 8.8.8.8, well-known and local-use prefixes.
        ("64:ff9b::808:808", "v6-not-global-unicast"),
        ("64:ff9b:1::808:808", "v6-not-global-unicast"),
        ("64:ff9b::a00:1", "v6-not-global-unicast"),
        // 6to4 of public 8.8.8.8 and of loopback.
        ("2002:808:808::1", "v6-6to4"),
        ("2002:7f00:1::1", "v6-6to4"),
        // IPv4-compatible forms: never Ipv6Addr::to_ipv4.
        ("::1", "v6-not-global-unicast"),
        ("::808:808", "v6-not-global-unicast"),
        ("::a00:1", "v6-not-global-unicast"),
        ("::", "v6-not-global-unicast"),
    ] {
        assert_eq!(rule_of(text.parse::<Ipv6Addr>().unwrap()), Some(rule), "{text}");
    }
}

#[test]
fn ipv4_mapped_addresses_are_classified_as_ipv4() {
    for (edge, rule) in v4_edges() {
        let mapped = Ipv4Addr::from(edge).to_ipv6_mapped();
        let expected = format!("v6-mapped>{rule}");
        let refusal: Refusal = classify(IpAddr::V6(mapped)).unwrap_err();
        assert_eq!(refusal.rule, expected, "{mapped}");
        assert_eq!(refusal.address, IpAddr::V6(mapped));
    }
    let metadata = Ipv4Addr::new(169, 254, 169, 254).to_ipv6_mapped();
    assert_eq!(rule_of(metadata), Some("v6-mapped>cloud-metadata"));
    assert_eq!(rule_of(Ipv4Addr::new(8, 8, 8, 8).to_ipv6_mapped()), None);
    assert_eq!(rule_of(Ipv4Addr::new(223, 255, 255, 255).to_ipv6_mapped()), None);
    // Just outside ::ffff:0:0/96.
    assert_eq!(rule_of("::fffe:ffff:ffff".parse::<Ipv6Addr>().unwrap()), Some("v6-not-global-unicast"));
    assert_eq!(rule_of("::1:0:0:0".parse::<Ipv6Addr>().unwrap()), Some("v6-not-global-unicast"));
}
