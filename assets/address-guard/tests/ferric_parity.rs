//! `classify` is at least as strict as both private address checks of
//! Ferric_Forager. Their rules are copied here as data, not as code, from the
//! assets repository at revision b7d5df75c7ec78b8a0f2be94bc6d0194518c2af7
//! (both files unchanged since 388f29fb):
//!
//! - NET: Ferric_Forager/product/crates/fforager-net/src/address.rs:69-106
//!   (`public_address`, `public_v4`; blob b49214ba5bb2330caf68d1b114bf95f5f7d0a692).
//! - TRANSPORT: Ferric_Forager/build/crates/fforager-transport/src/policy.rs:978-1022
//!   (`is_allowed_public_v4`, `is_allowed_public_v6`; blob cd9616625cbff0b2dee63910da2f65abefb85b19).
//!
//! Each row keeps the source line and the original expression; the prefix is
//! that expression written as a range. Ferric_Forager itself is not built or
//! changed.

use address_guard::classify;
use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

type V4Row = ([u8; 4], u32, &'static str);
type V6Row = (&'static str, u32, &'static str);

/// address.rs:87-106 `public_v4`: refused when any line matches.
const NET_V4: &[V4Row] = &[
    ([0, 0, 0, 0], 8, "address.rs:89 a == 0"),
    ([10, 0, 0, 0], 8, "address.rs:90 a == 10"),
    ([127, 0, 0, 0], 8, "address.rs:91 a == 127"),
    ([224, 0, 0, 0], 3, "address.rs:92 a >= 224"),
    ([100, 64, 0, 0], 10, "address.rs:93 a == 100 && (64..=127).contains(&b)"),
    ([169, 254, 0, 0], 16, "address.rs:94 a == 169 && b == 254"),
    ([172, 16, 0, 0], 12, "address.rs:95 a == 172 && (16..=31).contains(&b)"),
    ([192, 0, 0, 0], 24, "address.rs:96 a == 192 && b == 0 && c == 0"),
    ([192, 0, 2, 0], 24, "address.rs:97 a == 192 && b == 0 && c == 2"),
    ([192, 88, 99, 0], 24, "address.rs:98 a == 192 && b == 88 && c == 99"),
    ([192, 168, 0, 0], 16, "address.rs:99 a == 192 && b == 168"),
    ([192, 31, 196, 0], 24, "address.rs:100 a == 192 && b == 31 && c == 196"),
    ([192, 52, 193, 0], 24, "address.rs:101 a == 192 && b == 52 && c == 193"),
    ([192, 175, 48, 0], 24, "address.rs:102 a == 192 && b == 175 && c == 48"),
    ([198, 18, 0, 0], 15, "address.rs:103 a == 198 && (b == 18 || b == 19)"),
    ([198, 51, 100, 0], 24, "address.rs:104 a == 198 && b == 51 && c == 100"),
    ([203, 0, 113, 0], 24, "address.rs:105 a == 203 && b == 0 && c == 113"),
];

/// policy.rs:978-999 `is_allowed_public_v4`: refused when any line matches.
const TRANSPORT_V4: &[V4Row] = &[
    ([0, 0, 0, 0], 8, "policy.rs:980 a == 0"),
    ([10, 0, 0, 0], 8, "policy.rs:981 a == 10"),
    ([127, 0, 0, 0], 8, "policy.rs:982 a == 127"),
    ([224, 0, 0, 0], 3, "policy.rs:983 a >= 224"),
    ([100, 64, 0, 0], 10, "policy.rs:984 a == 100 && (64..=127).contains(&b)"),
    ([169, 254, 0, 0], 16, "policy.rs:985 a == 169 && b == 254"),
    ([172, 16, 0, 0], 12, "policy.rs:986 a == 172 && (16..=31).contains(&b)"),
    ([192, 0, 0, 0], 24, "policy.rs:987 a == 192 && b == 0 && c == 0"),
    ([192, 0, 2, 0], 24, "policy.rs:988 a == 192 && b == 0 && c == 2"),
    ([192, 88, 99, 0], 24, "policy.rs:989 a == 192 && b == 88 && c == 99"),
    ([192, 168, 0, 0], 16, "policy.rs:990 a == 192 && b == 168"),
    ([192, 31, 196, 0], 24, "policy.rs:991 a == 192 && b == 31 && c == 196"),
    ([192, 52, 193, 0], 24, "policy.rs:992 a == 192 && b == 52 && c == 193"),
    ([192, 175, 48, 0], 24, "policy.rs:993 a == 192 && b == 175 && c == 48"),
    ([198, 18, 0, 0], 15, "policy.rs:994 a == 198 && (b == 18 || b == 19)"),
    ([198, 51, 100, 0], 24, "policy.rs:995 a == 198 && b == 51 && c == 100"),
    ([203, 0, 113, 0], 24, "policy.rs:996 a == 203 && b == 0 && c == 113"),
    ([255, 255, 255, 255], 32, "policy.rs:997 a == 255 && b == 255 && c == 255 && d == 255"),
];

/// address.rs:72-83 `public_address` for IPv6: an IPv4-mapped address uses
/// NET_V4 (:73-74); otherwise allowed only inside NET_V6_ALLOWED and outside
/// every NET_V6_REFUSED row.
const NET_V6_ALLOWED: V6Row = ("2000::", 3, "address.rs:78 segments[0] & 0xe000 == 0x2000");
const NET_V6_REFUSED: &[V6Row] = &[
    ("2001::", 23, "address.rs:79 segments[0] == 0x2001 && segments[1] <= 0x01ff"),
    ("2001:db8::", 32, "address.rs:80 segments[0] == 0x2001 && segments[1] == 0x0db8"),
    ("2002::", 16, "address.rs:81 segments[0] != 0x2002"),
    ("3ff0::", 12, "address.rs:82 segments[0] & 0xfff0 != 0x3ff0"),
];

/// policy.rs:1001-1022 `is_allowed_public_v6`: refused when any row matches;
/// otherwise an IPv4-mapped address uses TRANSPORT_V4 (:1018-1019); otherwise
/// allowed (:1021).
const TRANSPORT_V6_REFUSED: &[V6Row] = &[
    ("::", 128, "policy.rs:1002 address.is_unspecified()"),
    ("::1", 128, "policy.rs:1002 address.is_loopback()"),
    ("ff00::", 8, "policy.rs:1002 address.is_multicast()"),
    ("fc00::", 7, "policy.rs:1006 segments[0] & 0xfe00 == 0xfc00"),
    ("fe80::", 10, "policy.rs:1007 segments[0] & 0xffc0 == 0xfe80"),
    ("64:ff9b::", 32, "policy.rs:1008 segments[0] == 0x0064 && segments[1] == 0xff9b"),
    ("100::", 32, "policy.rs:1009 segments[0] == 0x0100 && segments[1] == 0"),
    ("2001::", 23, "policy.rs:1010 segments[0] == 0x2001 && segments[1] <= 0x01ff"),
    ("2001:db8::", 32, "policy.rs:1011 segments[0] == 0x2001 && segments[1] == 0x0db8"),
    ("2002::", 16, "policy.rs:1012 segments[0] == 0x2002"),
    ("3ff0::", 12, "policy.rs:1013 segments[0] & 0xfff0 == 0x3ff0"),
    ("5f00::", 16, "policy.rs:1014 segments[0] == 0x5f00"),
];

/// Where `classify` refuses an address that both Ferric checks allow:
/// (address, reason). The union of both Ferric checks and `classify` refuse
/// the same addresses today, so the list is empty; any future entry must be
/// written here with its reason.
const STRICTER_THAN_BOTH: &[(&str, &str)] = &[];

/// Where `classify` (and NET) refuse an address TRANSPORT allows: examples,
/// each with the reason. The test checks every sampled case of this kind is
/// explained by NET's global-unicast requirement.
const STRICTER_THAN_TRANSPORT: &[(&str, &str)] = &[
    ("fec0::1", "site-local fec0::/10 is outside 2000::/3 (address.rs:78)"),
    ("4000::1", "4000::/2 is outside 2000::/3 (address.rs:78)"),
    ("::a00:1", "IPv4-compatible ::/96 is outside 2000::/3 (address.rs:78)"),
    ("64:ff9a::1", "outside 2000::/3 (address.rs:78)"),
    ("1fff:ffff::1", "outside 2000::/3 (address.rs:78)"),
    ("fd00:ec2::254", "cloud metadata; fc00::/7 also refused by policy.rs:1006"),
];

fn in_v4(value: u32, rows: &[V4Row]) -> Option<&'static str> {
    rows.iter()
        .find(|(start, len, _)| {
            let shift = 32 - len;
            u64::from(value) >> shift == u64::from(u32::from_be_bytes(*start)) >> shift
        })
        .map(|row| row.2)
}

fn in_v6(value: u128, rows: &[V6Row]) -> Option<&'static str> {
    rows.iter()
        .find(|(start, len, _)| {
            let base = u128::from(start.parse::<Ipv6Addr>().unwrap());
            len == &0 || value.checked_shr(128 - len).unwrap_or(0) == base.checked_shr(128 - len).unwrap_or(0)
        })
        .map(|row| row.2)
}

/// NET's reason for refusing `address`, or `None` when NET allows it.
fn net_refuses(address: IpAddr) -> Option<String> {
    match address {
        IpAddr::V4(v4) => in_v4(u32::from(v4), NET_V4).map(str::to_owned),
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return in_v4(u32::from(mapped), NET_V4).map(|r| format!("mapped (address.rs:73) {r}"));
            }
            let value = u128::from(v6);
            if in_v6(value, &[NET_V6_ALLOWED]).is_none() {
                return Some(format!("outside 2000::/3, {}", NET_V6_ALLOWED.2));
            }
            in_v6(value, NET_V6_REFUSED).map(str::to_owned)
        }
    }
}

/// TRANSPORT's reason for refusing `address`, or `None` when it allows it.
fn transport_refuses(address: IpAddr) -> Option<String> {
    match address {
        IpAddr::V4(v4) => in_v4(u32::from(v4), TRANSPORT_V4).map(str::to_owned),
        IpAddr::V6(v6) => {
            if let Some(reason) = in_v6(u128::from(v6), TRANSPORT_V6_REFUSED) {
                return Some(reason.to_owned());
            }
            v6.to_ipv4_mapped()
                .and_then(|mapped| in_v4(u32::from(mapped), TRANSPORT_V4))
                .map(|r| format!("mapped (policy.rs:1018) {r}"))
        }
    }
}

/// xorshift64*: deterministic, no dependency.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }
}

fn samples() -> Vec<IpAddr> {
    let mut out = Vec::new();
    let mut v4_edges = Vec::new();
    for (start, len, _) in NET_V4.iter().chain(TRANSPORT_V4) {
        let first = u32::from_be_bytes(*start);
        let last = first | (u32::MAX.checked_shr(*len).unwrap_or(0));
        for edge in [Some(first), Some(last), first.checked_sub(1), last.checked_add(1)].into_iter().flatten() {
            v4_edges.push(edge);
        }
    }
    v4_edges.push(u32::from(Ipv4Addr::new(169, 254, 169, 254)));
    for edge in &v4_edges {
        let v4 = Ipv4Addr::from(*edge);
        out.push(IpAddr::V4(v4));
        out.push(IpAddr::V6(v4.to_ipv6_mapped()));
    }
    let mut v6_rows: Vec<V6Row> = vec![NET_V6_ALLOWED, ("::ffff:0:0", 96, "mapped block")];
    v6_rows.extend_from_slice(NET_V6_REFUSED);
    v6_rows.extend_from_slice(TRANSPORT_V6_REFUSED);
    for (start, len, _) in &v6_rows {
        let first = u128::from(start.parse::<Ipv6Addr>().unwrap());
        let last = first | u128::MAX.checked_shr(*len).unwrap_or(0);
        for edge in [Some(first), Some(last), first.checked_sub(1), last.checked_add(1)].into_iter().flatten() {
            out.push(IpAddr::V6(Ipv6Addr::from(edge)));
        }
    }
    // Every address case of the F5 proof (decision fixes F5), plus a public literal.
    for text in [
        "127.0.0.2", "127.0.0.1", "10.0.0.1", "172.16.0.1", "192.168.0.1", "169.254.169.254", "100.64.0.1",
        "0.0.0.0", "192.31.196.1", "::1", "::ffff:127.0.0.1", "64:ff9b::a00:1", "2002:7f00:1::1", "fe80::1",
        "fec0::1", "fd00:ec2::254", "93.184.216.34", "2606:4700:4700::1111",
    ] {
        out.push(text.parse().unwrap());
    }
    for (text, _) in STRICTER_THAN_TRANSPORT {
        out.push(text.parse().unwrap());
    }
    // 10,000 pseudo-random addresses of each family; half the IPv6 ones are
    // placed inside a listed prefix so the special ranges are actually hit.
    let mut rng = Rng(0x0A11_D2E5_5000_0367);
    for _ in 0..10_000 {
        out.push(IpAddr::V4(Ipv4Addr::from(rng.next() as u32)));
    }
    for n in 0..10_000 {
        let random = (u128::from(rng.next()) << 64) | u128::from(rng.next());
        let value = if n % 2 == 0 {
            random
        } else {
            let (start, len, _) = v6_rows[(rng.next() % v6_rows.len() as u64) as usize];
            let base = u128::from(start.parse::<Ipv6Addr>().unwrap());
            let host_mask = u128::MAX.checked_shr(len).unwrap_or(0);
            (base & !host_mask) | (random & host_mask)
        };
        out.push(IpAddr::V6(Ipv6Addr::from(value)));
    }
    out
}

#[test]
fn classify_refuses_whatever_either_ferric_check_refuses() {
    let samples = samples();
    assert!(samples.len() > 20_000 + 300, "{} samples", samples.len());
    let mut stricter_than_both = BTreeMap::new();
    let mut stricter_than_transport = 0usize;
    for address in &samples {
        let net = net_refuses(*address);
        let transport = transport_refuses(*address);
        let ours = classify(*address);
        if net.is_some() || transport.is_some() {
            assert!(
                ours.is_err(),
                "{address}: Ferric refuses (net {net:?}, transport {transport:?}) but classify allows it"
            );
        }
        if let Err(refusal) = ours {
            if net.is_none() && transport.is_none() {
                stricter_than_both.insert(address.to_string(), refusal.rule);
            } else if transport.is_none() {
                stricter_than_transport += 1;
                let reason = net.expect("refused by NET");
                assert!(
                    reason.starts_with("outside 2000::/3"),
                    "{address}: stricter than TRANSPORT for an unexpected reason: {reason}"
                );
            }
        }
    }
    let declared: BTreeMap<String, &str> =
        STRICTER_THAN_BOTH.iter().map(|(a, r)| (a.parse::<IpAddr>().unwrap().to_string(), *r)).collect();
    assert_eq!(
        stricter_than_both.keys().collect::<Vec<_>>(),
        declared.keys().collect::<Vec<_>>(),
        "addresses classify refuses while both Ferric checks allow them"
    );
    assert!(stricter_than_transport > 0, "the TRANSPORT-only gap was sampled");
    println!(
        "{} samples; stricter than both: {}; stricter than TRANSPORT alone (all outside 2000::/3): {}",
        samples.len(),
        stricter_than_both.len(),
        stricter_than_transport
    );
}

#[test]
fn listed_stricter_cases_hold_with_their_reasons() {
    for (text, reason) in STRICTER_THAN_TRANSPORT {
        let address: IpAddr = text.parse().unwrap();
        assert!(classify(address).is_err(), "{text}: {reason}");
        assert!(net_refuses(address).is_some(), "{text}: {reason}");
        if *text != "fd00:ec2::254" {
            assert!(transport_refuses(address).is_none(), "{text} is a TRANSPORT gap: {reason}");
        }
    }
}

#[test]
fn ferric_data_matches_known_ferric_answers() {
    // Spot checks that the copied data reads like the original expressions.
    assert!(net_refuses("192.31.196.7".parse().unwrap()).is_some());
    assert!(net_refuses("255.255.255.255".parse().unwrap()).is_some());
    assert!(net_refuses("223.255.255.255".parse().unwrap()).is_none());
    assert!(net_refuses("2001:200::1".parse().unwrap()).is_none());
    assert!(net_refuses("2001:1ff::1".parse().unwrap()).is_some());
    assert!(net_refuses("::ffff:10.1.2.3".parse().unwrap()).is_some());
    assert!(transport_refuses("64:ff9b:ffff::1".parse().unwrap()).is_some());
    assert!(transport_refuses("64:ff9c::1".parse().unwrap()).is_none());
    assert!(transport_refuses("100::ffff".parse().unwrap()).is_some());
    assert!(transport_refuses("100:1::".parse().unwrap()).is_none());
    assert!(transport_refuses("fe80::1".parse().unwrap()).is_some());
    assert!(transport_refuses("febf:ffff::1".parse().unwrap()).is_some());
    assert!(transport_refuses("fec0::1".parse().unwrap()).is_none());
    assert!(transport_refuses("::ffff:192.168.1.1".parse().unwrap()).is_some());
    assert!(transport_refuses("::ffff:8.8.8.8".parse().unwrap()).is_none());
}
