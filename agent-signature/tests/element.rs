/* *********************************************************************
 * This Original Work is copyright of 51 Degrees Mobile Experts Limited.
 * Copyright 2026 51 Degrees Mobile Experts Limited, Davidson House,
 * Forbury Square, Reading, Berkshire, United Kingdom RG1 3EU.
 *
 * This Original Work is licensed under the European Union Public Licence
 * (EUPL) v.1.2 and is subject to its terms as set out below.
 *
 * If a copy of the EUPL was not distributed with this file, You can obtain
 * one at https://opensource.org/licenses/EUPL-1.2.
 *
 * The 'Compatible Licences' set out in the Appendix to the EUPL (as may be
 * amended by the European Commission) shall be deemed incompatible for
 * the purposes of the Work and the provisions of the compatibility
 * clause in Article 5 of the EUPL shall not apply.
 *
 * If using the Work as, or as part of, a network application, by
 * including the attribution notice(s) required under Article 5 of the EUPL
 * in the end user terms of the application under an appropriate heading,
 * such notice(s) shall fulfill the requirements of that article.
 * ********************************************************************* */

//! The element end to end, through a pipeline, with the key directories
//! served from memory.

use fiftyone_agent_signature_test_helpers as common;

use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use chrono::{DateTime, Utc};
use fiftyone_agent_signature::constants::*;
use fiftyone_agent_signature::AgentSignatureElement;
use fiftyone_pipeline_core::{ElementData, FlowElement, PropertyValue};

use common::*;

/// The request line evidence of a GET for `/articles/rust` with no query.
const REQUEST_LINE: [(&str, &str); 3] = [
    ("server.request-method", "GET"),
    ("server.request-path", "/articles/rust"),
    ("server.request-query", ""),
];

/// The eight evidence keys the element accepts, as the specification lists
/// them.
const ACCEPTED_KEYS: [&str; 8] = [
    "header.signature",
    "header.signature-input",
    "header.signature-agent",
    "header.host",
    "header.protocol",
    "server.request-method",
    "server.request-path",
    "server.request-query",
];

/// The same eight names under the query prefix, which the element also
/// accepts where forwarded evidence is trusted.
const FORWARDED_KEYS: [&str; 8] = [
    "query.signature",
    "query.signature-input",
    "query.signature-agent",
    "query.host",
    "query.protocol",
    "query.request-method",
    "query.request-path",
    "query.request-query",
];

/// The keys that settle the scheme, which the element accepts where no fixed
/// scheme is set.
const SCHEME_KEYS: [&str; 4] = [
    "server.request-scheme",
    "header.forwarded",
    "header.x-origin-proto",
    "header.x-forwarded-proto",
];

/// A header none of the accepted keys names, with the value it is signed
/// with.
const X_TEST: (&str, &str) = ("header.x-test", "covered");

/// The `x-test` header as a caller's pipeline forwards it.
const FORWARDED_X_TEST: (&str, &str) = ("query.x-test", "covered");

/// The `content-type` header, which none of the accepted keys names, with
/// the value it is signed with.
const CONTENT_TYPE: (&str, &str) = ("header.content-type", "text/html");

/// The `content-type` header as a caller's pipeline forwards it.
const FORWARDED_CONTENT_TYPE: (&str, &str) = ("query.content-type", "text/html");

/// A signer that also covers the `x-test` header.
fn x_test_signer() -> Signer {
    Signer {
        extra: vec![("\"x-test\"".to_owned(), X_TEST.1.to_owned())],
        ..Signer::default()
    }
}

/// A signer that also covers the `content-type` header.
fn content_type_signer() -> Signer {
    Signer {
        extra: vec![("\"content-type\"".to_owned(), CONTENT_TYPE.1.to_owned())],
        ..Signer::default()
    }
}

/// The outcome of a signature covering a component the element cannot
/// rebuild from the evidence it accepts.
fn component_unavailable() -> (String, String) {
    (
        STATUS_UNVERIFIED.to_owned(),
        REASON_COMPONENT_UNAVAILABLE.to_owned(),
    )
}

/// A signer that also covers the `protocol` header, which is one of the
/// accepted keys.
fn protocol_signer() -> Signer {
    Signer {
        extra: vec![("\"protocol\"".to_owned(), "https".to_owned())],
        ..Signer::default()
    }
}

/// A harness whose element trusts forwarded evidence.
fn trusting_harness() -> Harness {
    Harness::new(
        FakeClient::default().with(
            DIRECTORY_URL,
            FakeResponse::directory(test_key_directory(None)),
        ),
        |builder| builder.set_trust_forwarded_evidence(true),
    )
}

/// The evidence of a signed request arriving at `example.com` over HTTPS,
/// forwarded by a caller's pipeline, which takes the prefix off each key.
fn forwarded_evidence(signed: &Signed) -> Vec<(&str, &str)> {
    let mut evidence = vec![
        ("query.signature", signed.signature.as_str()),
        ("query.signature-input", signed.signature_input.as_str()),
        ("query.host", "example.com"),
        ("query.protocol", "https"),
    ];
    if let Some(agent) = &signed.signature_agent {
        evidence.push(("query.signature-agent", agent.as_str()));
    }
    evidence
}

/// A signer that also covers the method and the path.
fn request_line_signer() -> Signer {
    Signer {
        nonce: Some("n0nce".to_owned()),
        extra: vec![
            ("\"@method\"".to_owned(), "GET".to_owned()),
            ("\"@path\"".to_owned(), "/articles/rust".to_owned()),
        ],
        ..Signer::default()
    }
}

#[test]
fn the_rfc_9421_ed25519_key_with_a_local_directory_is_verified() {
    let harness = Harness::new(
        FakeClient::default().with(
            DIRECTORY_URL,
            FakeResponse::directory(test_key_directory(Some("search"))),
        ),
        |builder| builder,
    );
    let data = harness.process_signed(&request_line_signer().sign(), &REQUEST_LINE);

    assert_eq!(
        outcome(&data),
        (STATUS_VERIFIED.to_owned(), REASON_VERIFIED.to_owned())
    );
    assert_eq!(
        text_or_reason(data.agent_signature_agent()),
        Ok(AGENT.to_owned())
    );
    assert_eq!(
        text_or_reason(data.agent_signature_key_id()),
        Ok(ED25519_THUMBPRINT.to_owned())
    );
    assert_eq!(
        text_or_reason(data.agent_signature_algorithm()),
        Ok(ALGORITHM_ED25519.to_owned())
    );
    assert_eq!(
        data.agent_signature_created().value().ok(),
        DateTime::<Utc>::from_timestamp(CREATED, 0).as_ref()
    );
    assert_eq!(
        data.agent_signature_expires().value().ok(),
        DateTime::<Utc>::from_timestamp(EXPIRES, 0).as_ref()
    );
    assert_eq!(
        text_or_reason(data.agent_signature_nonce()),
        Ok("n0nce".to_owned())
    );
    assert_eq!(
        text_or_reason(data.agent_signature_purpose()),
        Ok("search".to_owned())
    );
    for card in [
        data.agent_signature_name(),
        data.agent_signature_product_token(),
        data.agent_signature_card_url(),
    ] {
        assert_eq!(
            text_or_reason(card),
            Err("No agent card available".to_owned())
        );
    }
    // The times read as text through the property bag.
    assert_eq!(
        data.get("AgentSignatureCreated"),
        Ok(PropertyValue::String(
            "2025-01-01T00:00:00+00:00".to_owned()
        ))
    );
    assert_eq!(harness.client.calls(DIRECTORY_URL), 1);
}

#[test]
fn a_changed_path_is_a_signature_mismatch() {
    let harness = Harness::with_test_key();
    let signed = request_line_signer().sign();
    let changed = [
        ("server.request-method", "GET"),
        ("server.request-path", "/articles/other"),
        ("server.request-query", ""),
    ];
    let data = harness.process_signed(&signed, &changed);
    assert_eq!(
        outcome(&data),
        (
            STATUS_INVALID.to_owned(),
            REASON_SIGNATURE_MISMATCH.to_owned()
        )
    );
    // The directory was read, so the details are still reported.
    assert_eq!(
        text_or_reason(data.agent_signature_algorithm()),
        Ok(ALGORITHM_ED25519.to_owned())
    );
    assert_eq!(
        text_or_reason(data.agent_signature_purpose()),
        Err("The agent does not say what its keys are for".to_owned())
    );
    // The same signature over the path it was made for checks out.
    let data = harness.process_signed(&signed, &REQUEST_LINE);
    assert_eq!(outcome(&data).1, REASON_VERIFIED);
}

#[test]
fn a_directory_slower_than_the_wait_budget_is_timeout_and_is_found_later() {
    let slow_agent = "https://slow-agent.test";
    let slow_directory = "https://slow-agent.test/.well-known/http-message-signatures-directory";
    let mut response = FakeResponse::directory(test_key_directory(None));
    response.delay = Duration::from_millis(1500);
    let harness = Harness::new(
        FakeClient::default().with(slow_directory, response),
        |builder| builder.set_wait_budget(Duration::from_millis(100)),
    );
    let signed = Signer {
        agent: Some(slow_agent.to_owned()),
        ..Signer::default()
    }
    .sign();

    let started = Instant::now();
    let data = harness.process_signed(&signed, &[]);
    assert_eq!(
        outcome(&data),
        (
            STATUS_TIMEOUT.to_owned(),
            REASON_DIRECTORY_PENDING.to_owned()
        )
    );
    // The request waited for the budget, not for the fetch.
    assert!(started.elapsed() < Duration::from_millis(1400));
    assert_eq!(
        text_or_reason(data.agent_signature_purpose()),
        Err("The signature was not verified so the directory was not read".to_owned())
    );

    // The fetch carried on, so a later request from the agent finds the
    // keys, and no second fetch was started.
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let data = harness.process_signed(&signed, &[]);
        if outcome(&data).0 == STATUS_VERIFIED {
            break;
        }
        assert_eq!(outcome(&data).1, REASON_DIRECTORY_PENDING);
        assert!(Instant::now() < deadline, "the fetch never finished");
        thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(harness.client.calls(slow_directory), 1);
}

#[test]
fn many_requests_at_once_for_one_agent_cause_one_fetch() {
    let mut response = FakeResponse::directory(test_key_directory(None));
    response.delay = Duration::from_millis(300);
    let harness = Arc::new(Harness::new(
        FakeClient::default().with(DIRECTORY_URL, response),
        |builder| builder.set_wait_budget(Duration::from_secs(20)),
    ));
    let signed = Signer::default().sign();
    let workers: Vec<_> = (0..20)
        .map(|_| {
            let harness = Arc::clone(&harness);
            let signed = signed.clone();
            thread::spawn(move || outcome(&harness.process_signed(&signed, &[])).1)
        })
        .collect();
    for worker in workers {
        assert_eq!(worker.join().unwrap(), REASON_VERIFIED);
    }
    assert_eq!(harness.client.calls(DIRECTORY_URL), 1);
}

#[test]
fn a_request_with_no_signature_says_why_each_detail_has_no_value() {
    let harness = Harness::with_test_key();
    let data = harness.process(&[("header.host", "example.com")]);
    assert_eq!(
        outcome(&data),
        (STATUS_ABSENT.to_owned(), REASON_NO_SIGNATURE.to_owned())
    );
    let absent = "No signature headers were present in the request";
    for name in [
        PROPERTY_AGENT,
        PROPERTY_KEY_ID,
        PROPERTY_ALGORITHM,
        PROPERTY_CREATED,
        PROPERTY_EXPIRES,
        PROPERTY_NONCE,
    ] {
        assert_eq!(data.get(name).unwrap_err().message, absent, "{name}");
    }
    assert_eq!(
        data.get(PROPERTY_PURPOSE).unwrap_err().message,
        "The signature was not verified so the directory was not read"
    );
    for name in [PROPERTY_NAME, PROPERTY_PRODUCT_TOKEN, PROPERTY_CARD_URL] {
        assert_eq!(
            data.get(name).unwrap_err().message,
            "No agent card available",
            "{name}"
        );
    }
    assert_eq!(harness.client.total(), 0);
}

/// Empty signature headers give every property the value, or the message, of
/// a request without them.
#[test]
fn empty_signature_headers_say_what_no_signature_headers_say() {
    let harness = Harness::with_test_key();
    let without = harness.process(&[("header.host", "example.com")]);
    for evidence in [
        [("header.signature", ""), ("header.signature-input", "")],
        [("header.signature", "\t"), ("header.signature-agent", " ")],
        [
            ("header.signature-input", " "),
            ("header.signature-agent", "\t"),
        ],
    ] {
        let data = harness.process(&evidence);
        for name in without.keys() {
            let value = |data: &fiftyone_agent_signature::AgentSignatureData| {
                data.get(&name).map_err(|error| error.message)
            };
            assert_eq!(value(&data), value(&without), "{name} {evidence:?}");
        }
    }
    assert_eq!(harness.client.total(), 0);
}

/// An empty `Signature-Agent` header is the same as none.
#[test]
fn an_empty_signature_agent_is_no_agent() {
    let harness = Harness::with_test_key();
    for agent in [None, Some(""), Some(" "), Some("\t"), Some(" \t ")] {
        let signed = Signed {
            signature_agent: agent.map(str::to_owned),
            ..Signer::default().sign()
        };
        assert_eq!(
            outcome(&harness.process_signed(&signed, &[])),
            (STATUS_UNVERIFIED.to_owned(), REASON_NO_AGENT.to_owned()),
            "{agent:?}"
        );
    }

    // No other white space makes a header empty.
    for agent in ["\n", "\u{b}", "\u{a0}"] {
        let signed = Signed {
            signature_agent: Some(agent.to_owned()),
            ..Signer::default().sign()
        };
        assert_eq!(
            outcome(&harness.process_signed(&signed, &[])),
            (STATUS_INVALID.to_owned(), REASON_MALFORMED.to_owned()),
            "{agent:?}"
        );
    }
}

/// Forwarded signature headers that are empty are as if they weren't sent, so
/// the headers of the request itself are read. One that isn't empty is enough
/// for the forwarded ones to be read.
#[test]
fn empty_forwarded_signature_headers_leave_the_request_its_own() {
    let harness = trusting_harness();
    let signed = Signer::default().sign();
    let input = signed.signature_input.as_str();
    let verified = (STATUS_VERIFIED, REASON_VERIFIED);
    let malformed = (STATUS_INVALID, REASON_MALFORMED);
    for (signature, input, expected) in [
        ("", "", verified),
        ("\t", " ", verified),
        // The rows from here on hold with or without the empty header rule.
        ("", input, malformed),
        (", ", "", malformed),
    ] {
        let mut evidence = signed_evidence(&signed);
        evidence.push(("query.signature", signature));
        evidence.push(("query.signature-input", input));
        assert_eq!(
            outcome(&harness.process(&evidence)),
            (expected.0.to_owned(), expected.1.to_owned()),
            "{signature:?} {input:?}"
        );
    }

    // With no signature headers of its own, the request has none at all.
    let absent = (STATUS_ABSENT.to_owned(), REASON_NO_SIGNATURE.to_owned());
    for evidence in [
        vec![("query.signature", ""), ("query.signature-input", "")],
        vec![("query.signature", "\t")],
        vec![("query.signature-input", "")],
    ] {
        assert_eq!(outcome(&harness.process(&evidence)), absent, "{evidence:?}");
    }

    // An empty forwarded Signature-Agent is the same as none.
    let no_agent = Signed {
        signature_agent: Some("\t".to_owned()),
        ..signed.clone()
    };
    assert_eq!(
        outcome(&harness.process(&forwarded_evidence(&no_agent))),
        (STATUS_UNVERIFIED.to_owned(), REASON_NO_AGENT.to_owned())
    );
}

#[test]
fn one_signature_header_without_the_other_is_malformed() {
    let harness = Harness::with_test_key();
    let signed = Signer::default().sign();
    let data = harness.process(&[("header.signature", signed.signature.as_str())]);
    assert_eq!(
        outcome(&data),
        (STATUS_INVALID.to_owned(), REASON_MALFORMED.to_owned())
    );
    assert_eq!(
        text_or_reason(data.agent_signature_key_id()),
        Err("The signature headers could not be read".to_owned())
    );
    let data = harness.process(&[
        ("header.signature", signed.signature.as_str()),
        ("header.signature-input", "sig1=(\"@authority\""),
    ]);
    assert_eq!(outcome(&data).1, REASON_MALFORMED);
}

/// An empty line of a repeated `Signature` or `Signature-Input` header keeps
/// its comma in the joined value (RFC 9110 section 5.2). A dictionary has no
/// empty member (RFC 9651 section 4.2.2), so the header is Malformed wherever
/// the empty line is. The same lines without it are read.
#[test]
fn an_empty_signature_header_line_is_malformed() {
    let harness = Harness::with_test_key();
    let one = Signer::default().sign();
    let other = Signer {
        label: "sig0".to_owned(),
        tag: Some("other".to_owned()),
        ..Signer::default()
    }
    .sign();
    let two = merge(&[other.clone(), one.clone()]);

    let first = |line: &str| format!(", {line}");
    let last = |line: &str| format!("{line}, ");
    let middle = |before: &str, after: &str| format!("{before}, , {after}");
    let with_signature = |signed: &Signed, signature: String| Signed {
        signature,
        ..signed.clone()
    };
    let with_input = |signed: &Signed, signature_input: String| Signed {
        signature_input,
        ..signed.clone()
    };
    let agent = one.signature_agent.clone().unwrap();
    let with_agent = |agent: String| Signed {
        signature_agent: Some(agent),
        ..one.clone()
    };
    let cases = [
        ("first", with_signature(&one, first(&one.signature))),
        (
            "middle",
            with_signature(&two, middle(&other.signature, &one.signature)),
        ),
        ("last", with_signature(&one, last(&one.signature))),
        ("first input", with_input(&one, first(&one.signature_input))),
        (
            "middle input",
            with_input(&two, middle(&other.signature_input, &one.signature_input)),
        ),
        ("last input", with_input(&one, last(&one.signature_input))),
        ("first agent", with_agent(first(&agent))),
        (
            "middle agent",
            with_agent(middle("other=\"https://other.test\"", &agent)),
        ),
        ("last agent", with_agent(last(&agent))),
    ];
    let malformed = (STATUS_INVALID.to_owned(), REASON_MALFORMED.to_owned());
    let expected: Vec<_> = cases
        .iter()
        .map(|(place, _)| (*place, malformed.clone()))
        .collect();
    let outcomes: Vec<_> = cases
        .iter()
        .map(|(place, signed)| (*place, outcome(&harness.process_signed(signed, &[]))))
        .collect();
    assert_eq!(outcomes, expected);
    assert_eq!(harness.client.total(), 0);

    for signed in [&one, &two] {
        assert_eq!(
            outcome(&harness.process_signed(signed, &[])),
            (STATUS_VERIFIED.to_owned(), REASON_VERIFIED.to_owned())
        );
    }
}

#[test]
fn another_tag_is_a_tag_mismatch() {
    let harness = Harness::with_test_key();
    let signed = Signer {
        tag: Some("other".to_owned()),
        ..Signer::default()
    }
    .sign();
    let data = harness.process_signed(&signed, &[]);
    assert_eq!(
        outcome(&data),
        (STATUS_INVALID.to_owned(), REASON_TAG_MISMATCH.to_owned())
    );
    // The agent header was read, so the agent is reported.
    assert_eq!(
        text_or_reason(data.agent_signature_agent()),
        Ok(AGENT.to_owned())
    );
    assert_eq!(
        text_or_reason(data.agent_signature_key_id()),
        Err("No signature in the request was made for automated agent traffic".to_owned())
    );
    assert_eq!(harness.client.total(), 0);
}

/// RFC 9421 section 2.1 has each component identifier occur only once, so a
/// signature that covers `@authority` twice is Invalid with the reason
/// Malformed. It is refused before its times or its agent are read, so a
/// missing key id doesn't change the reason, and nothing is fetched.
#[test]
fn a_repeated_component_identifier_is_malformed() {
    let harness = Harness::with_test_key();
    for signer in [
        Signer {
            extra: vec![("\"@authority\"".to_owned(), "example.com".to_owned())],
            ..Signer::default()
        },
        Signer {
            extra: vec![("\"@authority\"".to_owned(), "example.com".to_owned())],
            key_id: None,
            ..Signer::default()
        },
    ] {
        assert_eq!(
            outcome(&harness.process_signed(&signer.sign(), &[])),
            (STATUS_INVALID.to_owned(), REASON_MALFORMED.to_owned())
        );
    }
    assert_eq!(harness.client.total(), 0);
}

/// A signer that also covers the host header `count` times, as the distinct
/// identifiers `"host";x=1` to `"host";x=count`.
fn many_hosts_signer(count: usize) -> Signer {
    Signer {
        extra: (1..=count)
            .map(|index| (format!("\"host\";x={index}"), "example.com".to_owned()))
            .collect(),
        ..Signer::default()
    }
}

/// A signature whose covered components are all distinct but whose base
/// would hold more than 64 KB is Unverified with the reason BaseTooLarge,
/// and nothing is fetched for it. One with a base under the limit is checked
/// as before.
#[test]
fn a_signature_base_over_64_kb_is_base_too_large() {
    let harness = Harness::with_test_key();
    let over = many_hosts_signer(3000).sign();
    assert_eq!(
        outcome(&harness.process_signed(&over, &[])),
        (
            STATUS_UNVERIFIED.to_owned(),
            REASON_BASE_TOO_LARGE.to_owned()
        )
    );
    assert_eq!(harness.client.total(), 0);
    let under = many_hosts_signer(100).sign();
    assert_eq!(
        outcome(&harness.process_signed(&under, &[])),
        (STATUS_VERIFIED.to_owned(), REASON_VERIFIED.to_owned())
    );
}

/// A key written as a Token on a covered `signature` or `signature-input`
/// component names no member, so the component can't be rebuilt. The same
/// key as a String is rebuilt, and the base then differs from the one signed.
#[test]
fn a_key_written_as_a_token_on_another_header_is_component_unavailable() {
    let harness = Harness::with_test_key();
    for header in ["signature", "signature-input"] {
        for (key, expected) in [
            ("key=sig1", component_unavailable()),
            (
                "key=\"sig1\"",
                (
                    STATUS_INVALID.to_owned(),
                    REASON_SIGNATURE_MISMATCH.to_owned(),
                ),
            ),
        ] {
            let signed = Signer {
                extra: vec![(format!("\"{header}\";{key}"), "x".to_owned())],
                ..Signer::default()
            }
            .sign();
            assert_eq!(
                outcome(&harness.process_signed(&signed, &[])),
                expected,
                "{header};{key}"
            );
        }
    }
}

/// RFC 9421 section 2.3 defines the tag as a String, so `tag=web-bot-auth`
/// written as a Token is another tag, and the signature is a TagMismatch
/// with nothing fetched.
#[test]
fn a_tag_written_as_a_token_is_a_tag_mismatch() {
    let harness = Harness::with_test_key();
    let signed = Signer {
        tag_as_token: true,
        ..Signer::default()
    }
    .sign();
    assert!(signed.signature_input.contains(";tag=web-bot-auth"));
    assert_eq!(
        outcome(&harness.process_signed(&signed, &[])),
        (STATUS_INVALID.to_owned(), REASON_TAG_MISMATCH.to_owned())
    );
    assert_eq!(harness.client.total(), 0);
}

/// RFC 9421 section 2.3 gives keyid, alg and nonce each "a String value",
/// and section 2.1.2 has a component's key name the member "as a String
/// value". So a keyid written as a Token is missing, an alg or a nonce
/// written as a Token isn't read, and a key written as a Token names no
/// Signature-Agent member.
#[test]
fn signature_parameters_and_a_key_are_read_only_as_strings() {
    let harness = Harness::with_test_key();
    let token = |names: &[&'static str]| {
        Signer {
            nonce: Some("n0nce".to_owned()),
            as_tokens: names.to_vec(),
            ..Signer::default()
        }
        .sign()
    };
    let keyid = token(&["keyid"]);
    assert!(keyid.signature_input.contains(";keyid=poqk"));
    assert_eq!(
        outcome(&harness.process_signed(&keyid, &[])),
        (
            STATUS_INVALID.to_owned(),
            REASON_MISSING_PARAMETER.to_owned()
        )
    );
    let nonce_and_alg = harness.process_signed(&token(&["alg", "nonce"]), &[]);
    assert_eq!(
        outcome(&nonce_and_alg),
        (STATUS_VERIFIED.to_owned(), REASON_VERIFIED.to_owned())
    );
    assert!(text_or_reason(nonce_and_alg.agent_signature_nonce()).is_err());
    let key = token(&["key"]);
    assert!(key.signature_input.contains("key=agent1"));
    assert_eq!(
        outcome(&harness.process_signed(&key, &[])),
        (STATUS_UNVERIFIED.to_owned(), REASON_NO_AGENT.to_owned())
    );
}

#[test]
fn a_missing_key_id_is_a_missing_parameter() {
    let harness = Harness::with_test_key();
    let signed = Signer {
        key_id: None,
        ..Signer::default()
    }
    .sign();
    assert_eq!(
        outcome(&harness.process_signed(&signed, &[])),
        (
            STATUS_INVALID.to_owned(),
            REASON_MISSING_PARAMETER.to_owned()
        )
    );
}

#[test]
fn a_time_outside_the_years_one_to_9999_is_malformed() {
    let harness = Harness::with_test_key();
    let signed = Signer {
        created: Some(253_402_300_800),
        ..Signer::default()
    }
    .sign();
    assert_eq!(
        outcome(&harness.process_signed(&signed, &[])),
        (STATUS_INVALID.to_owned(), REASON_MALFORMED.to_owned())
    );
}

#[test]
fn an_agent_the_signature_does_not_cover_is_no_agent() {
    let harness = Harness::with_test_key();
    let signed = Signer {
        agent: None,
        ..Signer::default()
    }
    .sign();
    // The header is sent, but the signature does not cover it, and anyone
    // can add a header to a request.
    let data = harness.process_signed(
        &signed,
        &[(
            "header.signature-agent",
            "agent1=\"https://signature-agent.test\"",
        )],
    );
    assert_eq!(
        outcome(&data),
        (STATUS_UNVERIFIED.to_owned(), REASON_NO_AGENT.to_owned())
    );
    assert_eq!(harness.client.total(), 0);
}

#[test]
fn the_whole_header_covered_names_its_only_agent() {
    let harness = Harness::with_test_key();
    // The older bare string form, covered whole.
    let legacy = Signer {
        agent_label: None,
        ..Signer::default()
    }
    .sign();
    assert_eq!(
        outcome(&harness.process_signed(&legacy, &[])).1,
        REASON_VERIFIED
    );
    // With two members there is no telling which one signed.
    let two = Signed {
        signature_agent: Some(format!("a=\"{AGENT}\", b=\"https://other.test\"")),
        ..legacy.clone()
    };
    assert_eq!(
        outcome(&harness.process_signed(&two, &[])).1,
        REASON_NO_AGENT
    );
    // The older form is refused where it is turned off.
    let strict = Harness::new(FakeClient::default(), |builder| {
        builder.set_allow_legacy_signature_agent(false)
    });
    assert_eq!(
        outcome(&strict.process_signed(&legacy, &[])).1,
        REASON_MALFORMED
    );
}

#[test]
fn a_signature_covering_neither_authority_nor_target_uri_is_unbound() {
    let harness = Harness::with_test_key();
    let signed = Signer {
        cover_authority: false,
        ..Signer::default()
    }
    .sign();
    assert_eq!(
        outcome(&harness.process_signed(&signed, &[])),
        (
            STATUS_INVALID.to_owned(),
            REASON_UNBOUND_SIGNATURE.to_owned()
        )
    );
    assert_eq!(harness.client.total(), 0);
}

#[test]
fn request_line_components_without_the_evidence_are_unavailable() {
    let harness = Harness::with_test_key();
    let data = harness.process_signed(&request_line_signer().sign(), &[]);
    assert_eq!(
        outcome(&data),
        (
            STATUS_UNVERIFIED.to_owned(),
            REASON_COMPONENT_UNAVAILABLE.to_owned()
        )
    );
}

#[test]
fn a_signature_covering_the_target_uri_and_query_verifies() {
    let harness = Harness::with_test_key();
    let signed = Signer {
        cover_authority: false,
        extra: vec![
            (
                "\"@target-uri\"".to_owned(),
                "https://example.com/search?q=a%20b&x".to_owned(),
            ),
            ("\"@query\"".to_owned(), "?q=a%20b&x".to_owned()),
            ("\"@scheme\"".to_owned(), "https".to_owned()),
        ],
        ..Signer::default()
    }
    .sign();
    let line = [
        ("server.request-method", "GET"),
        ("server.request-path", "/search"),
        ("server.request-query", "q=a%20b&x"),
    ];
    assert_eq!(
        outcome(&harness.process_signed(&signed, &line)).1,
        REASON_VERIFIED
    );
    let changed = [
        ("server.request-method", "GET"),
        ("server.request-path", "/search"),
        ("server.request-query", "q=a+b&x"),
    ];
    assert_eq!(
        outcome(&harness.process_signed(&signed, &changed)).1,
        REASON_SIGNATURE_MISMATCH
    );
}

#[test]
fn an_inline_key_set_is_refused_unless_allowed() {
    let inline = format!(
        "data:application/http-message-signatures-directory+json;base64,{}",
        base64::Engine::encode(
            &base64::engine::general_purpose::STANDARD,
            test_key_directory(None)
        )
    );
    let signed = Signer {
        agent: Some(inline),
        ..Signer::default()
    }
    .sign();
    let refused = Harness::new(FakeClient::default(), |builder| builder);
    let data = refused.process_signed(&signed, &[]);
    assert_eq!(
        outcome(&data),
        (
            STATUS_UNVERIFIED.to_owned(),
            REASON_INLINE_DIRECTORY.to_owned()
        )
    );
    assert_eq!(
        text_or_reason(data.agent_signature_nonce()),
        Err(
            "The agent sent its key with the request rather than publishing it, which \
             this element does not accept."
                .to_owned()
        )
    );
    let allowed = Harness::new(FakeClient::default(), |builder| {
        builder.set_allow_inline_directory(true)
    });
    assert_eq!(
        outcome(&allowed.process_signed(&signed, &[])).1,
        REASON_VERIFIED
    );
    assert_eq!(allowed.client.total(), 0);
}

#[test]
fn a_directory_without_the_named_key_is_an_unknown_key() {
    let harness = Harness::with_test_key();
    let signed = Signer {
        key_id: Some("withdrawn".to_owned()),
        ..Signer::default()
    }
    .sign();
    assert_eq!(
        outcome(&harness.process_signed(&signed, &[])),
        (STATUS_INVALID.to_owned(), REASON_UNKNOWN_KEY.to_owned())
    );
}

#[test]
fn a_key_that_expired_before_the_signature_was_made_is_key_expired() {
    let directory = format!(
        "{{\"keys\":[{{\"kty\":\"OKP\",\"crv\":\"Ed25519\",\"x\":\"{ED25519_X}\",\
         \"exp\":{}}}]}}",
        CREATED - 1
    );
    let harness = Harness::new(
        FakeClient::default().with(DIRECTORY_URL, FakeResponse::directory(directory)),
        |builder| builder,
    );
    assert_eq!(
        outcome(&harness.process_signed(&Signer::default().sign(), &[])),
        (STATUS_INVALID.to_owned(), REASON_KEY_EXPIRED.to_owned())
    );
}

#[test]
fn a_shared_secret_key_is_an_unsupported_algorithm() {
    let directory = format!(
        "{{\"keys\":[{{\"kty\":\"oct\",\"kid\":\"{ED25519_THUMBPRINT}\",\"k\":\"c2VjcmV0\"}}]}}"
    );
    let harness = Harness::new(
        FakeClient::default().with(DIRECTORY_URL, FakeResponse::directory(directory)),
        |builder| builder,
    );
    let signed = Signer {
        algorithm: None,
        ..Signer::default()
    }
    .sign();
    let data = harness.process_signed(&signed, &[]);
    assert_eq!(
        outcome(&data),
        (
            STATUS_UNVERIFIED.to_owned(),
            REASON_UNSUPPORTED_ALGORITHM.to_owned()
        )
    );
    assert_eq!(
        text_or_reason(data.agent_signature_algorithm()),
        Ok(ALGORITHM_HMAC_SHA256.to_owned())
    );
}

/// A component carrying `sf`, `bs`, or `tr` can't be rebuilt, whether it is a
/// derived component, a header, or a named member of one. Each request is
/// signed over the value the component has without the parameter, and the same
/// request with a component that has none of them is verified.
#[test]
fn a_component_with_sf_bs_or_tr_cannot_be_rebuilt() {
    let member = format!("\"{AGENT}\"");
    for (component, value) in [
        ("\"@authority\"", "example.com"),
        ("\"@scheme\"", "https"),
        ("\"@method\"", "GET"),
        ("\"@path\"", "/articles/rust"),
        ("\"@query\"", "?"),
        ("\"@target-uri\"", "https://example.com/articles/rust"),
        ("\"protocol\"", "https"),
        ("\"signature-agent\";key=\"agent1\"", member.as_str()),
    ] {
        for (parameter, expected) in [
            (";x", (STATUS_VERIFIED, REASON_VERIFIED)),
            (";sf", (STATUS_UNVERIFIED, REASON_COMPONENT_UNAVAILABLE)),
            (";bs", (STATUS_UNVERIFIED, REASON_COMPONENT_UNAVAILABLE)),
            (";tr", (STATUS_UNVERIFIED, REASON_COMPONENT_UNAVAILABLE)),
        ] {
            let identifier = format!("{component}{parameter}");
            let signed = Signer {
                extra: vec![(identifier.clone(), value.to_owned())],
                ..Signer::default()
            }
            .sign();
            let data = Harness::with_test_key().process_signed(&signed, &REQUEST_LINE);
            assert_eq!(
                outcome(&data),
                (expected.0.to_owned(), expected.1.to_owned()),
                "{identifier}"
            );
        }
    }
}

/// A `Signature-Agent` member's type is a String or a Token. A type of any
/// other kind makes the header unreadable, though the request is signed.
#[test]
fn an_agent_type_that_is_not_a_name_is_malformed() {
    for (parameters, expected) in [
        ("", (STATUS_VERIFIED, REASON_VERIFIED)),
        (";type=directory", (STATUS_VERIFIED, REASON_VERIFIED)),
        (";type=\"directory\"", (STATUS_VERIFIED, REASON_VERIFIED)),
        (";type", (STATUS_INVALID, REASON_MALFORMED)),
        (";type=?0", (STATUS_INVALID, REASON_MALFORMED)),
        (";type=1", (STATUS_INVALID, REASON_MALFORMED)),
        (";type=1.5", (STATUS_INVALID, REASON_MALFORMED)),
        (";type=:YQ==:", (STATUS_INVALID, REASON_MALFORMED)),
    ] {
        let signed = Signer {
            agent_parameters: parameters.to_owned(),
            ..Signer::default()
        }
        .sign();
        let data = Harness::with_test_key().process_signed(&signed, &[]);
        assert_eq!(
            outcome(&data),
            (expected.0.to_owned(), expected.1.to_owned()),
            "{parameters}"
        );
    }
}

/// A signed request whose agent address isn't written as an `https` origin is
/// Malformed. One whose host is a name the client can't look up is read, and
/// its directory is unavailable.
#[test]
fn an_agent_address_is_read_as_it_is_written() {
    let malformed = (STATUS_INVALID, REASON_MALFORMED);
    for (address, expected) in [
        (
            "https://signature-agent.test/",
            (STATUS_VERIFIED, REASON_VERIFIED),
        ),
        ("https:signature-agent.test", malformed),
        (" https://signature-agent.test", malformed),
        ("https://signature-agent.test ", malformed),
        ("https://signature-agent.test/.", malformed),
        ("https://@signature-agent.test", malformed),
        ("https://:@signature-agent.test", malformed),
        ("https://signature%2dagent.test", malformed),
        (
            "https://xn--a.signature-agent.test",
            (STATUS_UNVERIFIED, REASON_DIRECTORY_UNAVAILABLE),
        ),
    ] {
        let signed = Signer {
            agent: Some(address.to_owned()),
            ..Signer::default()
        }
        .sign();
        let data = Harness::with_test_key().process_signed(&signed, &[]);
        assert_eq!(
            outcome(&data),
            (expected.0.to_owned(), expected.1.to_owned()),
            "{address:?}"
        );
    }
}

/// A key whose `kty` or `crv` isn't the registered name checks nothing, so a
/// signature that names it by its `kid` is Invalid with SignatureMismatch, and
/// its algorithm is still reported.
#[test]
fn a_key_with_an_unregistered_name_is_a_signature_mismatch() {
    let keys = test_key_directory(None);
    let signed = Signer {
        key_id: Some("test-key-ed25519".to_owned()),
        ..Signer::default()
    }
    .sign();
    let mismatch = (STATUS_INVALID, REASON_SIGNATURE_MISMATCH);
    for (written, changed, expected) in [
        ("\"OKP\"", "\"OKP\"", (STATUS_VERIFIED, REASON_VERIFIED)),
        ("\"OKP\"", "\"okp\"", mismatch),
        ("\"Ed25519\"", "\"ed25519\"", mismatch),
        ("\"crv\"", "\"not-crv\"", mismatch),
    ] {
        assert!(keys.contains(written), "{keys}");
        let directory = FakeResponse::directory(keys.replace(written, changed));
        let harness = Harness::new(
            FakeClient::default().with(DIRECTORY_URL, directory),
            |builder| builder,
        );
        let data = harness.process_signed(&signed, &[]);
        assert_eq!(
            outcome(&data),
            (expected.0.to_owned(), expected.1.to_owned()),
            "{changed}"
        );
        assert_eq!(
            data.agent_signature_algorithm().value().unwrap(),
            ALGORITHM_ED25519,
            "{changed}"
        );
    }
}

/// An EC key with its curve in another case than `P-256` can't be read, so the
/// signature is Invalid with SignatureMismatch. A key on another curve is for
/// an algorithm the element doesn't support.
#[test]
fn a_p256_curve_in_another_case_is_a_signature_mismatch() {
    let signed = Signer {
        key_id: Some("k".to_owned()),
        algorithm: Some(ALGORITHM_ECDSA_P256_SHA256.to_owned()),
        ..Signer::default()
    }
    .sign();
    let mismatch = (STATUS_INVALID, REASON_SIGNATURE_MISMATCH);
    let unsupported = (STATUS_UNVERIFIED, REASON_UNSUPPORTED_ALGORITHM);
    for (curve, expected) in [
        ("P-256", mismatch),
        ("p-256", mismatch),
        ("P-384", unsupported),
        ("p-384", unsupported),
    ] {
        let keys = format!(
            r#"{{"keys":[{{"kty":"EC","crv":"{curve}","kid":"k",
            "x":"DIbIFztEMPD1C7DV2C-ACWnA_qELyoQZi8wj7r1dUUk",
            "y":"6OvRC6QScFkweId2jgM8dI5S4mo6l6VTxY0VyC3l6gA"}}]}}"#
        );
        let harness = Harness::new(
            FakeClient::default().with(DIRECTORY_URL, FakeResponse::directory(keys)),
            |builder| builder,
        );
        let data = harness.process_signed(&signed, &[]);
        assert_eq!(
            outcome(&data),
            (expected.0.to_owned(), expected.1.to_owned()),
            "{curve}"
        );
        assert_eq!(
            data.agent_signature_algorithm().value().unwrap(),
            ALGORITHM_ECDSA_P256_SHA256,
            "{curve}"
        );
    }
}

/// A Host header of only white space holds no host, so `@authority` can't be
/// rebuilt from it. The request is signed over an empty authority.
#[test]
fn a_host_of_only_white_space_gives_no_authority() {
    let signed = Signer {
        host: String::new(),
        ..Signer::default()
    }
    .sign();
    for host in ["", " ", " \t "] {
        let mut evidence = signed_evidence(&signed);
        evidence.retain(|(key, _)| *key != "header.host");
        evidence.push(("header.host", host));
        assert_eq!(
            outcome(&Harness::with_test_key().process(&evidence)),
            component_unavailable(),
            "{host:?}"
        );
    }
}

/// `@authority` and `@target-uri` leave out an empty port and the default port
/// of the scheme. A Host header that starts with a colon names no host, so
/// neither can be rebuilt from it. Each request is signed over the host in the
/// second column.
#[test]
fn the_authority_has_a_host_and_no_empty_or_default_port() {
    let verified = || (STATUS_VERIFIED.to_owned(), REASON_VERIFIED.to_owned());
    for (scheme, host, signed_host, expected) in [
        ("https", "example.com:", "example.com", verified()),
        ("https", "example.com: ", "example.com", verified()),
        ("https", "example.com:\t", "example.com", verified()),
        ("https", "[::1]:", "[::1]", verified()),
        ("http", "example.com:", "example.com", verified()),
        ("http", "[::1]:", "[::1]", verified()),
        // The rows from here on hold with or without the empty port rule.
        ("https", "example.com:443", "example.com", verified()),
        ("https", "[::1]:443", "[::1]", verified()),
        ("http", "example.com:80", "example.com", verified()),
        ("http", "example.com:443", "example.com:443", verified()),
        ("https", "example.com::", "example.com::", verified()),
        ("https", ":443", "", component_unavailable()),
        ("https", ":", ":", component_unavailable()),
        ("https", " :8443", ":8443", component_unavailable()),
        ("https", "::1", "::1", component_unavailable()),
    ] {
        let target = |host: &str| format!("{scheme}://{host}/articles/rust");
        let authority = Signer {
            host: signed_host.to_owned(),
            ..Signer::default()
        };
        let target_uri = Signer {
            cover_authority: false,
            extra: vec![("\"@target-uri\"".to_owned(), target(signed_host))],
            ..Signer::default()
        };
        for signer in [authority, target_uri] {
            let signed = signer.sign();
            let mut evidence = signed_evidence(&signed);
            evidence.retain(|(key, _)| !["header.host", "header.protocol"].contains(key));
            evidence.push(("header.host", host));
            evidence.push(("header.protocol", scheme));
            evidence.extend(REQUEST_LINE);
            assert_eq!(
                outcome(&Harness::with_test_key().process(&evidence)),
                expected,
                "{scheme} {host:?} for {}",
                signed.signature_input
            );
        }
    }
}

/// A covered value that holds a character outside ASCII can't be rebuilt. Each
/// request is signed over the value with a question mark for the character, or
/// with the ASCII letter the character has as its lower case.
#[test]
fn a_covered_value_outside_ascii_cannot_be_rebuilt() {
    let covers = |component: &str, value: &str| Signer {
        extra: vec![(component.to_owned(), value.to_owned())],
        ..Signer::default()
    };
    let host = |host: &str| Signer {
        host: host.to_owned(),
        ..Signer::default()
    };
    for (key, received, signer) in [
        ("header.host", "caf\u{e9}.example", host("caf?.example")),
        // The Kelvin sign, whose lower case is the letter k.
        ("header.host", "\u{212a}.example", host("k.example")),
        (
            "header.protocol",
            "https\u{e9}",
            covers("\"@scheme\"", "https?"),
        ),
        (
            "header.protocol",
            "https\u{e9}",
            covers("\"protocol\"", "https?"),
        ),
        (
            "server.request-path",
            "/caf\u{e9}",
            covers("\"@path\"", "/caf?"),
        ),
        (
            "server.request-query",
            "caf\u{e9}",
            covers("\"@query\"", "?caf?"),
        ),
        (
            "server.request-method",
            "G\u{c9}T",
            covers("\"@method\"", "G?T"),
        ),
    ] {
        let signed = signer.sign();
        let mut evidence = signed_evidence(&signed);
        evidence.retain(|(held, _)| *held != key);
        evidence.push((key, received));
        assert_eq!(
            outcome(&Harness::with_test_key().process(&evidence)),
            component_unavailable(),
            "{key} {received:?} for {:?}",
            signer.extra
        );
    }
}

/// Spaces and tabs around a covered value are not part of it, and any other
/// white space is, so a vertical tab leaves a signature made without it
/// Invalid. A no-break space isn't ASCII, so the value can't be rebuilt.
#[test]
fn only_spaces_and_tabs_are_trimmed_from_a_covered_value() {
    let scheme_signer = Signer {
        extra: vec![("\"@scheme\"".to_owned(), "https".to_owned())],
        ..Signer::default()
    };
    for (key, value, signer) in [
        ("header.protocol", "https", scheme_signer),
        ("header.protocol", "https", protocol_signer()),
        ("header.host", "example.com", Signer::default()),
    ] {
        let harness = Harness::with_test_key();
        let signed = signer.sign();
        for (received, expected) in [
            (format!(" \t{value}\t "), (STATUS_VERIFIED, REASON_VERIFIED)),
            (
                format!("{value}\u{b}"),
                if signer.extra.iter().any(|(name, _)| name == "\"@scheme\"") {
                    // Neither http nor https, so the scheme is not known.
                    (STATUS_UNVERIFIED, REASON_COMPONENT_UNAVAILABLE)
                } else {
                    (STATUS_INVALID, REASON_SIGNATURE_MISMATCH)
                },
            ),
            (
                format!("{value}\u{a0}"),
                (STATUS_UNVERIFIED, REASON_COMPONENT_UNAVAILABLE),
            ),
        ] {
            let mut evidence = signed_evidence(&signed);
            evidence.retain(|(held, _)| *held != key);
            evidence.push((key, received.as_str()));
            assert_eq!(
                outcome(&harness.process(&evidence)),
                (expected.0.to_owned(), expected.1.to_owned()),
                "{key} {received:?} for {:?}",
                signer.extra
            );
        }
    }
}

/// A key directory or an agent card with 64 levels of objects and arrays, the
/// outermost one included, is read, and one with 65 isn't.
#[test]
fn a_directory_or_a_card_is_read_to_64_levels() {
    const CARD: &str = "https://signature-agent.test/card";
    for (levels, expected) in [
        (64, (STATUS_VERIFIED, REASON_VERIFIED)),
        (65, (STATUS_UNVERIFIED, REASON_DIRECTORY_UNAVAILABLE)),
    ] {
        // The document's own object is the first level.
        let nested = levels - 1;
        for (open, close) in [("[", "]"), ("{\"a\":", "}")] {
            let deep = format!("{}1{}", open.repeat(nested), close.repeat(nested));
            let keys = test_key_directory(None);
            let directory = format!("{{\"deep\":{deep},{}", &keys[1..]);
            let card = format!("{{\"client_id\":\"{CARD}\",\"jwks\":{keys},\"deep\":{deep}}}");
            let card_signer = Signer {
                agent: Some(CARD.to_owned()),
                agent_parameters: ";type=cimd".to_owned(),
                ..Signer::default()
            };
            for (url, document, signer) in [
                (
                    DIRECTORY_URL,
                    FakeResponse::directory(directory),
                    Signer::default(),
                ),
                (CARD, FakeResponse::json(card), card_signer),
            ] {
                let harness =
                    Harness::new(FakeClient::default().with(url, document), |builder| builder);
                let data = harness.process_signed(&signer.sign(), &[]);
                assert_eq!(
                    outcome(&data),
                    (expected.0.to_owned(), expected.1.to_owned()),
                    "{url} with {levels} levels of {open}"
                );
            }
        }
    }
}

/// The exponent of an RSA key decides whether the key is used. The exponents
/// 3 and 65537 verify the signature made with their key. An exponent over 31
/// bits, and 65537 written with a leading zero byte, are not used, so the
/// signature made with the key reads Invalid SignatureMismatch. So does one
/// made with a key of 2047 bits, and one whose key has its modulus written
/// with a leading zero byte.
#[test]
fn an_rsa_key_is_used_only_with_a_modulus_and_an_exponent_in_range() {
    let vectors: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/rsapss_request.json"))
            .expect("the RSA vectors should be JSON");
    let verified = (STATUS_VERIFIED, REASON_VERIFIED);
    let mismatch = (STATUS_INVALID, REASON_SIGNATURE_MISMATCH);
    let as_made = |_: &str, text: &str| text.to_owned();
    let padded = |padded: &'static str| {
        move |name: &str, text: &str| {
            if name != padded {
                return text.to_owned();
            }
            let mut bytes = URL_SAFE_NO_PAD.decode(text).expect("base64url");
            bytes.insert(0, 0);
            URL_SAFE_NO_PAD.encode(bytes)
        }
    };
    type Written = Box<dyn Fn(&str, &str) -> String>;
    let cases: [(u64, u64, &str, Written, _); 6] = [
        (2048, 3, "as made", Box::new(as_made), verified),
        (2048, 65_537, "as made", Box::new(as_made), verified),
        (2048, 65_537, "e padded", Box::new(padded("e")), mismatch),
        (2048, 65_537, "n padded", Box::new(padded("n")), mismatch),
        (2048, 4_294_967_297, "as made", Box::new(as_made), mismatch),
        (2047, 65_537, "as made", Box::new(as_made), mismatch),
    ];
    for (bits, exponent, form, written, expected) in cases {
        let vector = vectors
            .as_array()
            .and_then(|all| {
                all.iter()
                    .find(|one| one["bits"] == bits && one["exponent"] == exponent)
            })
            .expect("the RSA vector should be there");
        let text = |name: &str| vector[name].as_str().expect("a string");
        let directory = format!(
            "{{\"keys\":[{{\"kty\":\"RSA\",\"kid\":\"rsa-key\",\"n\":\"{}\",\"e\":\"{}\"}}]}}",
            written("n", text("n")),
            written("e", text("e"))
        );
        let harness = Harness::new(
            FakeClient::default().with(DIRECTORY_URL, FakeResponse::directory(directory)),
            |builder| builder,
        );
        let signed = Signed {
            signature: format!("sig1=:{}:", text("signature")),
            ..Signer {
                key_id: Some("rsa-key".to_owned()),
                algorithm: Some(ALGORITHM_RSA_PSS_SHA512.to_owned()),
                ..Signer::default()
            }
            .sign()
        };
        assert_eq!(
            outcome(&harness.process_signed(&signed, &[])),
            (expected.0.to_owned(), expected.1.to_owned()),
            "{bits} bits, the exponent {exponent}, {form}"
        );
    }
}

#[test]
fn a_directory_served_as_plain_json_is_unavailable() {
    let mut response = FakeResponse::directory(test_key_directory(None));
    response.content_type = Some("application/json".to_owned());
    let harness = Harness::new(
        FakeClient::default().with(DIRECTORY_URL, response),
        |builder| builder,
    );
    assert_eq!(
        outcome(&harness.process_signed(&Signer::default().sign(), &[])),
        (
            STATUS_UNVERIFIED.to_owned(),
            REASON_DIRECTORY_UNAVAILABLE.to_owned()
        )
    );
}

#[test]
fn a_directory_longer_than_the_limit_is_unavailable() {
    let harness = Harness::new(
        FakeClient::default().with(
            DIRECTORY_URL,
            FakeResponse::directory(test_key_directory(None)),
        ),
        |builder| builder.set_max_response_bytes(50),
    );
    assert_eq!(
        outcome(&harness.process_signed(&Signer::default().sign(), &[])).1,
        REASON_DIRECTORY_UNAVAILABLE
    );
}

#[test]
fn an_agent_card_gives_the_keys_and_the_card_properties() {
    let card_url = "https://signature-agent.test/card";
    let card = format!(
        "{{\"client_id\":\"{card_url}\",\"client_name\":\"Test Agent\",\
         \"jwks\":{},\"web_bot_auth\":{{\"rfc9309-product-token\":\"TestBot\",\
         \"purpose\":\"research\"}}}}",
        test_key_directory(None)
    );
    let mut response = FakeResponse::directory(card);
    response.content_type = Some("application/json".to_owned());
    let harness = Harness::new(FakeClient::default().with(card_url, response), |builder| {
        builder
    });
    let signed = Signer {
        agent: Some(card_url.to_owned()),
        agent_parameters: ";type=cimd".to_owned(),
        ..Signer::default()
    }
    .sign();
    let data = harness.process_signed(&signed, &[]);
    assert_eq!(outcome(&data).1, REASON_VERIFIED);
    assert_eq!(
        text_or_reason(data.agent_signature_name()),
        Ok("Test Agent".to_owned())
    );
    assert_eq!(
        text_or_reason(data.agent_signature_product_token()),
        Ok("TestBot".to_owned())
    );
    assert_eq!(
        text_or_reason(data.agent_signature_card_url()),
        Ok(card_url.to_owned())
    );
    assert_eq!(
        text_or_reason(data.agent_signature_purpose()),
        Ok("research".to_owned())
    );
}

#[test]
fn a_query_string_cannot_stand_in_for_the_request() {
    let harness = Harness::with_test_key();
    let signed = Signer::default().sign();
    let agent = signed.signature_agent.clone().unwrap();
    let evidence = [
        ("query.signature", signed.signature.as_str()),
        ("query.signature-input", signed.signature_input.as_str()),
        ("query.signature-agent", agent.as_str()),
        ("query.host", "example.com"),
        ("header.host", "example.com"),
    ];
    assert_eq!(
        outcome(&harness.process(&evidence)),
        (
            STATUS_UNVERIFIED.to_owned(),
            REASON_FORWARDED_NOT_TRUSTED.to_owned()
        )
    );
    assert_eq!(harness.client.total(), 0);

    let trusted = Harness::new(
        FakeClient::default().with(
            DIRECTORY_URL,
            FakeResponse::directory(test_key_directory(None)),
        ),
        |builder| builder.set_trust_forwarded_evidence(true),
    );
    assert_eq!(outcome(&trusted.process(&evidence)).1, REASON_VERIFIED);
}

#[test]
fn the_element_names_its_eight_keys_and_accepts_six_more() {
    let element = AgentSignatureElement::builder()
        .set_http_client(Arc::new(FakeClient::default()))
        .build()
        .unwrap();
    let filter = element.evidence_key_filter();
    for key in ACCEPTED_KEYS
        .iter()
        .chain(&SCHEME_KEYS)
        .chain(&FORWARDED_KEYS[..2])
    {
        assert!(filter.include(key), "{key}");
        assert!(filter.include(&key.to_uppercase()), "{key}");
    }
    for key in [
        "header.x-test",
        "header.content-type",
        "header.user-agent",
        "server.http-request",
        "server.client-ip",
        "cookie.signature",
        "query.request-scheme",
        "query.forwarded",
        "server.forwarded",
        "header.request-scheme",
    ]
    .iter()
    .chain(&FORWARDED_KEYS[2..])
    {
        assert!(!filter.include(key), "{key}");
        assert_eq!(filter.order(key), None, "{key}");
    }
    let mut named = filter.named_keys().unwrap();
    named.sort();
    assert!(filter.unlisted_vary_keys().is_empty());
    let mut expected: Vec<String> = ACCEPTED_KEYS.iter().map(|key| key.to_string()).collect();
    expected.sort();
    assert_eq!(named, expected);
    let names: Vec<&str> = element
        .properties()
        .iter()
        .map(|property| property.name.as_str())
        .collect();
    assert_eq!(names.len(), 12);
    assert_eq!(names[0], PROPERTY_STATUS);
    assert_eq!(element.data_key(), DEFAULT_ELEMENT_DATA_KEY);
}

#[test]
fn trusting_forwarded_evidence_adds_the_eight_names_under_query_and_no_others() {
    let element = AgentSignatureElement::builder()
        .set_http_client(Arc::new(FakeClient::default()))
        .set_trust_forwarded_evidence(true)
        .build()
        .unwrap();
    let filter = element.evidence_key_filter();
    for key in ACCEPTED_KEYS
        .iter()
        .chain(&FORWARDED_KEYS)
        .chain(&SCHEME_KEYS)
    {
        assert!(filter.include(key), "{key}");
        assert!(filter.include(&key.to_uppercase()), "{key}");
    }
    // An ordinary query string parameter is not accepted, so it never
    // reaches a cache key or the ETag.
    for key in [
        FORWARDED_X_TEST.0,
        "query.content-type",
        "query.page",
        X_TEST.0,
        "server.http-request",
    ] {
        assert!(!filter.include(key), "{key}");
    }
    let mut named = filter.named_keys().unwrap();
    named.sort();
    assert_eq!(filter.unlisted_vary_keys(), SCHEME_KEYS[1..]);
    // A caller learns from the names what to send, so none is a query key.
    let mut expected: Vec<String> = ACCEPTED_KEYS.iter().map(|key| key.to_string()).collect();
    expected.sort();
    assert_eq!(named, expected);
}

/// A fixed scheme needs none of the four keys, so they stay out of the cache
/// keys and the ETag.
#[test]
fn a_fixed_scheme_leaves_out_the_keys_that_settle_the_scheme() {
    for trusted in [false, true] {
        let element = AgentSignatureElement::builder()
            .set_http_client(Arc::new(FakeClient::default()))
            .set_trust_forwarded_evidence(trusted)
            .set_fixed_scheme("https")
            .build()
            .unwrap();
        let filter = element.evidence_key_filter();
        for key in SCHEME_KEYS {
            assert!(!filter.include(key), "{key}");
        }
        for key in ACCEPTED_KEYS {
            assert!(filter.include(key), "{key}");
        }
        assert!(filter.unlisted_vary_keys().is_empty());
    }
}

/// A signature reads a covered header from the eight keys alone, so a header
/// that settles the scheme is not one it can cover.
#[test]
fn a_covered_header_that_settles_the_scheme_is_refused() {
    for (name, value) in [
        ("forwarded", "proto=https"),
        ("x-origin-proto", "https"),
        ("x-forwarded-proto", "https"),
    ] {
        let signed = Signer {
            extra: vec![(format!("\"{name}\""), value.to_owned())],
            ..Signer::default()
        }
        .sign();
        let key = format!("header.{name}");
        for harness in [Harness::with_test_key(), trusting_harness()] {
            assert_eq!(
                outcome(&harness.process_signed(&signed, &[(&key, value)])),
                component_unavailable(),
                "{name}"
            );
        }
    }
}

#[test]
fn the_pipeline_does_not_accept_a_header_only_a_signature_covers() {
    let harness = Harness::with_test_key();
    let filter = harness.pipeline.evidence_key_filter();
    assert!(!filter.include(X_TEST.0));
    assert!(!filter.include("server.http-request"));
    for key in ACCEPTED_KEYS {
        assert!(filter.include(key), "{key}");
    }
}

#[test]
fn a_signature_covering_content_type_is_refused() {
    let harness = Harness::with_test_key();
    assert!(!harness
        .pipeline
        .evidence_key_filter()
        .include(CONTENT_TYPE.0));
    // The header is in the evidence and in the web request a web
    // integration gives as `server.http-request`.
    let data = process_signed_with_request(
        &harness.pipeline,
        &content_type_signer().sign(),
        &[CONTENT_TYPE],
        &[CONTENT_TYPE],
    );
    assert_eq!(outcome(&data), component_unavailable());
    // The signature base is rebuilt before the key directory is looked up.
    assert_eq!(harness.client.total(), 0);
}

#[test]
fn a_forwarded_signature_covering_content_type_is_refused() {
    let harness = trusting_harness();
    assert!(!harness
        .pipeline
        .evidence_key_filter()
        .include(FORWARDED_CONTENT_TYPE.0));
    let signed = content_type_signer().sign();
    let mut evidence = forwarded_evidence(&signed);
    evidence.push(FORWARDED_CONTENT_TYPE);
    let data = process_with_request(&harness.pipeline, &evidence, &evidence);
    assert_eq!(outcome(&data), component_unavailable());
    assert_eq!(harness.client.total(), 0);
}

#[test]
fn a_covered_header_in_the_evidence_is_refused() {
    let harness = Harness::with_test_key();
    let data = harness.process_signed(&x_test_signer().sign(), &[X_TEST]);
    assert_eq!(outcome(&data), component_unavailable());
    assert_eq!(harness.client.total(), 0);
}

#[test]
fn a_covered_header_only_in_the_web_request_is_refused() {
    let harness = Harness::with_test_key();
    let data =
        process_signed_with_request(&harness.pipeline, &x_test_signer().sign(), &[], &[X_TEST]);
    assert_eq!(outcome(&data), component_unavailable());
}

#[test]
fn a_covered_header_in_neither_place_is_unavailable() {
    let harness = Harness::with_test_key();
    let signed = x_test_signer().sign();
    let unavailable = (
        STATUS_UNVERIFIED.to_owned(),
        REASON_COMPONENT_UNAVAILABLE.to_owned(),
    );
    assert_eq!(outcome(&harness.process_signed(&signed, &[])), unavailable);
    assert_eq!(
        outcome(&process_signed_with_request(
            &harness.pipeline,
            &signed,
            &[],
            &[("header.x-other", "covered")],
        )),
        unavailable
    );
    // The signature base is rebuilt before the key directory is looked up.
    assert_eq!(harness.client.total(), 0);
}

#[test]
fn a_covered_header_is_refused_whichever_value_each_place_holds() {
    let harness = Harness::with_test_key();
    let signed = x_test_signer().sign();
    let other = (X_TEST.0, "other");
    for (evidence, request) in [(X_TEST, other), (other, X_TEST)] {
        let data = process_signed_with_request(&harness.pipeline, &signed, &[evidence], &[request]);
        assert_eq!(outcome(&data), component_unavailable());
    }
}

#[test]
fn the_authority_is_not_rebuilt_from_the_web_request() {
    let harness = Harness::with_test_key();
    let signed = Signer::default().sign();
    let agent = signed.signature_agent.clone().unwrap();
    let mut evidence = vec![
        ("header.signature", signed.signature.as_str()),
        ("header.signature-input", signed.signature_input.as_str()),
        ("header.signature-agent", agent.as_str()),
        ("header.protocol", "https"),
    ];
    let mut request = evidence.clone();
    request.push(("header.host", "example.com"));
    let data = process_with_request(&harness.pipeline, &evidence, &request);
    assert_eq!(
        outcome(&data),
        (
            STATUS_UNVERIFIED.to_owned(),
            REASON_COMPONENT_UNAVAILABLE.to_owned()
        )
    );
    evidence.push(("header.host", "example.com"));
    let data = process_with_request(&harness.pipeline, &evidence, &request);
    assert_eq!(outcome(&data).1, REASON_VERIFIED);
}

#[test]
fn a_covered_accepted_key_is_not_read_from_the_web_request() {
    let unavailable = (
        STATUS_UNVERIFIED.to_owned(),
        REASON_COMPONENT_UNAVAILABLE.to_owned(),
    );
    let signed = protocol_signer().sign();

    // A direct request, with `header.protocol` only in the web request.
    let harness = Harness::with_test_key();
    let agent = signed.signature_agent.clone().unwrap();
    let evidence = vec![
        ("header.signature", signed.signature.as_str()),
        ("header.signature-input", signed.signature_input.as_str()),
        ("header.signature-agent", agent.as_str()),
        ("header.host", "example.com"),
    ];
    let mut request = evidence.clone();
    request.push(("header.protocol", "https"));
    let data = process_with_request(&harness.pipeline, &evidence, &request);
    assert_eq!(outcome(&data), unavailable);
    let data = process_with_request(&harness.pipeline, &request, &request);
    assert_eq!(outcome(&data).1, REASON_VERIFIED);

    // A forwarded request, with `query.protocol` only in the web request.
    let trusting = trusting_harness();
    let request = forwarded_evidence(&signed);
    let evidence: Vec<(&str, &str)> = request
        .iter()
        .filter(|(key, _)| *key != "query.protocol")
        .copied()
        .collect();
    let data = process_with_request(&trusting.pipeline, &evidence, &request);
    assert_eq!(outcome(&data), unavailable);
    let data = process_with_request(&trusting.pipeline, &request, &request);
    assert_eq!(outcome(&data).1, REASON_VERIFIED);
}

#[test]
fn a_forwarded_covered_header_is_refused_from_the_evidence_and_the_web_request() {
    let harness = trusting_harness();
    assert!(!harness
        .pipeline
        .evidence_key_filter()
        .include(FORWARDED_X_TEST.0));
    let signed = x_test_signer().sign();
    let forwarded = forwarded_evidence(&signed);
    let mut with_header = forwarded.clone();
    with_header.push(FORWARDED_X_TEST);
    let mut other = forwarded.clone();
    other.push((FORWARDED_X_TEST.0, "other"));

    assert_eq!(
        outcome(&harness.process(&with_header)),
        component_unavailable()
    );
    for (evidence, request) in [
        (&with_header, &with_header),
        (&forwarded, &with_header),
        (&other, &with_header),
        (&forwarded, &forwarded),
    ] {
        let data = process_with_request(&harness.pipeline, evidence, request);
        assert_eq!(outcome(&data), component_unavailable());
    }
    assert_eq!(harness.client.total(), 0);
}

#[test]
fn a_forwarded_signature_reads_no_header_key() {
    let harness = trusting_harness();
    let signed = x_test_signer().sign();
    let forwarded = forwarded_evidence(&signed);
    let mut with_header = forwarded.clone();
    with_header.push(X_TEST);
    let unavailable = (
        STATUS_UNVERIFIED.to_owned(),
        REASON_COMPONENT_UNAVAILABLE.to_owned(),
    );
    assert_eq!(outcome(&harness.process(&with_header)), unavailable);
    let data = process_with_request(&harness.pipeline, &forwarded, &with_header);
    assert_eq!(outcome(&data), unavailable);
}

#[test]
fn a_period_longer_than_a_year_is_refused_when_the_element_is_built() {
    let client = Arc::new(FakeClient::default());
    let too_long = Duration::from_secs(366 * 24 * 60 * 60);
    assert!(AgentSignatureElement::builder()
        .set_http_client(client.clone())
        .set_wait_budget(too_long)
        .build()
        .is_err());
    assert!(AgentSignatureElement::builder()
        .set_http_client(client.clone())
        .set_cache_size(0)
        .build()
        .is_err());
    assert!(AgentSignatureElement::builder()
        .set_http_client(client)
        .set_cache_lifetime(MAXIMUM_PERIOD)
        .build()
        .is_ok());
}

/// Element data is read only once its element has finished, as the
/// thread-safety specification's Element Data section requires.
#[test]
fn its_element_data_is_read_only_once_processed() {
    let harness = Harness::with_test_key();
    let mut data = harness.pipeline.create_flow_data();
    data.process().unwrap();
    assert!(
        data.get(AgentSignatureElement::KEY).is_some(),
        "no data under '{}'",
        AgentSignatureElement::KEY.name()
    );
    match data.get_or_add(AgentSignatureElement::KEY, || {
        unreachable!("the element added its data")
    }) {
        Err(fiftyone_pipeline_core::Error::PipelineConfiguration { message }) => {
            assert!(message.contains("cannot be written"), "{message}")
        }
        Err(other) => panic!("not a configuration error: {other}"),
        Ok(_) => panic!(
            "the data under '{}' was written after processing",
            AgentSignatureElement::KEY.name()
        ),
    }
}
