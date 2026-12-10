//! validate_answers: empty, too many, port mismatch, literal mismatch, mixed
//! sets and the exact permit list.

use address_guard::{validate_answers, AnswerPolicy, Refusal};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

fn sa(text: &str) -> SocketAddr {
    text.parse().unwrap()
}

fn ip(text: &str) -> IpAddr {
    text.parse().unwrap()
}

fn policy(permit: &[&str]) -> AnswerPolicy {
    AnswerPolicy {
        max_answers: 16,
        permit: permit.iter().map(|text| sa(text)).collect(),
    }
}

fn refused(result: Result<(), Refusal>) -> (IpAddr, &'static str) {
    let refusal = result.expect_err("refused");
    (refusal.address, refusal.rule)
}

#[test]
fn empty_answer_set_is_refused() {
    assert_eq!(
        refused(validate_answers(None, 443, &[], &policy(&[]))),
        (IpAddr::V4(Ipv4Addr::UNSPECIFIED), "no-answer")
    );
}

#[test]
fn sixteen_answers_pass_and_seventeen_are_refused() {
    let answers: Vec<SocketAddr> = (1..=17).map(|n| sa(&format!("93.184.216.{n}:443"))).collect();
    assert_eq!(validate_answers(None, 443, &answers[..16], &policy(&[])), Ok(()));
    assert_eq!(
        refused(validate_answers(None, 443, &answers, &policy(&[]))),
        (ip("93.184.216.17"), "too-many-answers")
    );
    let none_allowed = AnswerPolicy {
        max_answers: 0,
        permit: Vec::new(),
    };
    assert_eq!(
        refused(validate_answers(None, 443, &answers[..1], &none_allowed)),
        (ip("93.184.216.1"), "too-many-answers")
    );
}

#[test]
fn an_answer_on_another_port_is_refused() {
    let answers = [sa("93.184.216.34:443"), sa("93.184.216.35:80")];
    assert_eq!(
        refused(validate_answers(None, 443, &answers, &policy(&[]))),
        (ip("93.184.216.35"), "port-mismatch")
    );
}

#[test]
fn an_answer_other_than_the_literal_host_is_refused() {
    let literal = Some(ip("93.184.216.34"));
    assert_eq!(validate_answers(literal, 443, &[sa("93.184.216.34:443")], &policy(&[])), Ok(()));
    assert_eq!(
        refused(validate_answers(literal, 443, &[sa("93.184.216.35:443")], &policy(&[]))),
        (ip("93.184.216.35"), "literal-mismatch")
    );
    // A mapped form of the literal is a different address.
    assert_eq!(
        refused(validate_answers(literal, 443, &[sa("[::ffff:93.184.216.34]:443")], &policy(&[]))),
        (ip("::ffff:93.184.216.34"), "literal-mismatch")
    );
}

#[test]
fn one_refused_answer_refuses_a_mixed_set() {
    for answers in [
        [sa("93.184.216.34:443"), sa("127.0.0.1:443")],
        [sa("127.0.0.1:443"), sa("93.184.216.34:443")],
    ] {
        assert_eq!(
            refused(validate_answers(None, 443, &answers, &policy(&[]))),
            (ip("127.0.0.1"), "v4-loopback")
        );
    }
    let answers = [sa("[2606:4700:4700::1111]:443"), sa("[fe80::1]:443"), sa("8.8.8.8:443")];
    assert_eq!(
        refused(validate_answers(None, 443, &answers, &policy(&[]))),
        (ip("fe80::1"), "v6-not-global-unicast")
    );
    let public = [sa("[2606:4700:4700::1111]:443"), sa("8.8.8.8:443")];
    assert_eq!(validate_answers(None, 443, &public, &policy(&[])), Ok(()));
}

#[test]
fn only_the_exact_permitted_socket_address_passes() {
    let fixture = policy(&["127.0.0.1:8080"]);
    let literal = Some(ip("127.0.0.1"));
    assert_eq!(validate_answers(literal, 8080, &[sa("127.0.0.1:8080")], &fixture), Ok(()));
    assert_eq!(validate_answers(None, 8080, &[sa("127.0.0.1:8080")], &fixture), Ok(()));
    // Another port of the same address.
    assert_eq!(
        refused(validate_answers(None, 8081, &[sa("127.0.0.1:8081")], &fixture)),
        (ip("127.0.0.1"), "v4-loopback")
    );
    // Another loopback address on the permitted port.
    assert_eq!(
        refused(validate_answers(None, 8080, &[sa("127.0.0.2:8080")], &fixture)),
        (ip("127.0.0.2"), "v4-loopback")
    );
    assert_eq!(
        refused(validate_answers(None, 8080, &[sa("[::1]:8080")], &fixture)),
        (ip("::1"), "v6-not-global-unicast")
    );
    assert_eq!(
        refused(validate_answers(None, 8080, &[sa("[::ffff:127.0.0.1]:8080")], &fixture)),
        (ip("::ffff:127.0.0.1"), "v6-mapped>v4-loopback")
    );
    // The permit never bypasses the port or literal rules.
    assert_eq!(
        refused(validate_answers(None, 8081, &[sa("127.0.0.1:8080")], &fixture)),
        (ip("127.0.0.1"), "port-mismatch")
    );
    assert_eq!(
        refused(validate_answers(Some(ip("127.0.0.2")), 8080, &[sa("127.0.0.1:8080")], &fixture)),
        (ip("127.0.0.1"), "literal-mismatch")
    );
}

#[test]
fn the_f5_addresses_are_refused_even_with_a_fixture_permit() {
    let fixture = policy(&["127.0.0.1:8080"]);
    for (address, rule) in [
        ("127.0.0.2", "v4-loopback"),
        ("10.0.0.1", "v4-private-10"),
        ("172.16.0.1", "v4-private-172"),
        ("192.168.0.1", "v4-private-192"),
        ("169.254.169.254", "cloud-metadata"),
        ("100.64.0.1", "v4-cgnat"),
        ("0.0.0.0", "v4-this-network"),
        ("192.31.196.1", "v4-as112"),
        ("::1", "v6-not-global-unicast"),
        ("::ffff:127.0.0.1", "v6-mapped>v4-loopback"),
        ("64:ff9b::a00:1", "v6-not-global-unicast"),
        ("2002:7f00:1::1", "v6-6to4"),
        ("fe80::1", "v6-not-global-unicast"),
        ("fec0::1", "v6-not-global-unicast"),
        ("fd00:ec2::254", "cloud-metadata"),
    ] {
        let answer = SocketAddr::new(ip(address), 8080);
        assert_eq!(
            refused(validate_answers(Some(ip(address)), 8080, &[answer], &fixture)),
            (ip(address), rule),
            "{address}"
        );
    }
    // A fixture port not listed.
    assert_eq!(
        refused(validate_answers(None, 9090, &[sa("127.0.0.1:9090")], &fixture)),
        (ip("127.0.0.1"), "v4-loopback")
    );
    // A public literal passes the guard (the host decides whether live fetching is on).
    assert_eq!(validate_answers(Some(ip("93.184.216.34")), 443, &[sa("93.184.216.34:443")], &fixture), Ok(()));
}
