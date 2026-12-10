# Address guard

`address_guard` decides whether an outbound HTTP client may connect to an IP address. It refuses private, loopback, link-local, carrier-grade NAT, multicast, reserved, documentation, benchmarking, relay, NAT64, 6to4 and cloud-metadata addresses, and it checks a whole DNS answer set for one request. It has no dependencies, does no I/O and performs no lookups: the host resolves names itself and passes the answers in, then connects only to the addresses this crate accepted (no second lookup, so no rebinding window).

It is at least as strict as both private checks in Ferric_Forager (`fforager-net` `public_address`, `fforager-transport` `is_allowed_public_v4` and `is_allowed_public_v6`); `tests/ferric_parity.rs` proves that with their lists copied as test data. Ferric_Forager does not use this crate yet.

Edition 2021, `rust-version = "1.91"`, `#![forbid(unsafe_code)]`, license MIT OR Apache-2.0.

## API

```rust
pub struct Refusal { pub address: std::net::IpAddr, pub rule: &'static str }
pub fn classify(addr: std::net::IpAddr) -> Result<(), Refusal>;

pub struct AnswerPolicy { pub max_answers: usize, pub permit: Vec<std::net::SocketAddr> }
pub fn validate_answers(
    host_literal: Option<std::net::IpAddr>,
    port: u16,
    answers: &[std::net::SocketAddr],
    policy: &AnswerPolicy,
) -> Result<(), Refusal>;
```

`Refusal` and `AnswerPolicy` derive `Debug`, `Clone`, `PartialEq` and `Eq` (`Refusal` also `Copy`). `Refusal.rule` is a stable rule id; hosts may record and match on it.

## classify

`Ok(())` only for an allowed unicast address. Otherwise the rule:

| IPv4 range | rule |
|---|---|
| 0.0.0.0/8 | `v4-this-network` |
| 10.0.0.0/8 | `v4-private-10` |
| 127.0.0.0/8 | `v4-loopback` |
| 224.0.0.0/3 (first octet 224 to 255, 255.255.255.255 included) | `v4-multicast-reserved` |
| 100.64.0.0/10 | `v4-cgnat` |
| 169.254.0.0/16 | `v4-link-local` |
| 169.254.169.254 | `cloud-metadata` |
| 172.16.0.0/12 | `v4-private-172` |
| 192.0.0.0/24 | `v4-ietf` |
| 192.0.2.0/24, 198.51.100.0/24, 203.0.113.0/24 | `v4-documentation` |
| 192.31.196.0/24 | `v4-as112` |
| 192.52.193.0/24 | `v4-amt` |
| 192.88.99.0/24 | `v4-relay-6to4` |
| 192.168.0.0/16 | `v4-private-192` |
| 192.175.48.0/24 | `v4-as112-direct` |
| 198.18.0.0/15 | `v4-benchmarking` |

IPv6, in this order:

1. An IPv4-mapped address (`::ffff:0:0/96`) is classified as its IPv4 address; the rule gets the prefix `v6-mapped>`, for example `v6-mapped>v4-loopback`. Only `Ipv6Addr::to_ipv4_mapped` is used, never `to_ipv4` (which would read `::1` as 0.0.0.1).
2. `fd00:ec2::254` is `cloud-metadata`.
3. Anything outside 2000::/3 is `v6-not-global-unicast`: `::`, `::1`, the IPv4-compatible `::/96`, NAT64 `64:ff9b::/96` and `64:ff9b:1::/48`, `100::/64`, `5f00::/16`, `fc00::/7`, `fe80::/10`, `fec0::/10`, `ff00::/8`, and 4000::/3 upward.
4. Inside 2000::/3: `2001::/23` is `v6-ietf` (Teredo `2001::/32` included), `2001:db8::/32` is `v6-documentation`, `2002::/16` is `v6-6to4`, `3ff0::/12` is `v6-3ff0` (`3fff::/20` included). Everything else is allowed.

NAT64 and 6to4 addresses are refused outright; the embedded IPv4 address is never unwrapped, so a NAT64 or 6to4 form of a public address is refused too.

## validate_answers

Checks the answer set for one request to `port`. Any refusal refuses the whole set:

1. no answers: `no-answer`, address 0.0.0.0;
2. more than `policy.max_answers` answers: `too-many-answers`, address of the first answer past the bound;
3. then, answer by answer, in order:
   - a port other than `port`: `port-mismatch`;
   - when the host was an IP literal (`host_literal` is `Some`), an address other than it: `literal-mismatch` (a mapped form of the literal is a different address);
   - an answer equal to one of `policy.permit` is accepted (exact `SocketAddr` equality: address and port, and for IPv6 also flow info and scope id);
   - any other answer must pass `classify`; its refusal is returned.

`permit` never overrides the port or literal rules. A permit for `127.0.0.1:8080` does not admit `127.0.0.1:8081`, `127.0.0.2:8080`, `[::1]:8080` or `[::ffff:127.0.0.1]:8080`.

## Example

```rust
use address_guard::{classify, validate_answers, AnswerPolicy};
use std::net::{IpAddr, SocketAddr};

let refusal = classify("10.0.0.1".parse().unwrap()).unwrap_err();
assert_eq!(refusal.rule, "v4-private-10");

// A fixture server on loopback, permitted exactly.
let policy = AnswerPolicy { max_answers: 16, permit: vec!["127.0.0.1:8080".parse().unwrap()] };
let literal: IpAddr = "127.0.0.1".parse().unwrap();
let answers: [SocketAddr; 1] = ["127.0.0.1:8080".parse().unwrap()];
assert!(validate_answers(Some(literal), 8080, &answers, &policy).is_ok());
```

A host resolver: if the host is an IP literal, check `[SocketAddr::new(literal, port)]` without a lookup; otherwise resolve, call `validate_answers(None, port, &answers, &policy)`, and connect only to those answers.

## Limits

- Names, schemes, URLs, proxies and redirects are the host's business; this crate sees only addresses and ports.
- The tables are fixed in code; a change of the IANA special-purpose registries needs a new revision of this crate.
- `max_answers` is the host's choice; `0` refuses every non-empty set.

## Proof

From this folder:

```
cargo +1.91.1 test --offline --locked
```

- `tests/ranges.rs`: the first and last address of every range, their neighbours, mapped forms, NAT64, 6to4 and IPv4-compatible forms.
- `tests/answers.rs`: empty set, 16 and 17 answers, port mismatch, literal mismatch, mixed sets, the exact permit, and every address of the VoxVulgi WP-0367 F5 proof.
- `tests/ferric_parity.rs`: Ferric_Forager's two IPv4 lists and two IPv6 rules as data, with file and line; for every range edge of both, the first and last address of every IPv6 special range, 10,000 pseudo-random addresses of each family and the F5 cases, `classify` refuses whenever either Ferric rule refuses. Where `classify` is stricter, the test lists the address and the reason.

Hosts pin the Git revision of this repository (`git = "https://github.com/Nuntissura/assets.git"`, `rev = "<40-hex>"`).
