/* *********************************************************************
 * This Original Work is copyright of 51 Degrees Mobile Experts Limited.
 * Copyright 2027 51 Degrees Mobile Experts Limited, Davidson House,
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

//! The scheme a signature is checked with, and what depends on it. The cases
//! in `fixtures/scheme_cases.tsv` are those of the specification.

use fiftyone_agent_signature_test_helpers as common;

use std::collections::HashMap;

use fiftyone_agent_signature::constants::*;
use fiftyone_agent_signature::AgentSignatureElementBuilder;

use common::*;

const CASES: &str = include_str!("fixtures/scheme_cases.tsv");

const VERIFIED: (&str, &str) = (STATUS_VERIFIED, REASON_VERIFIED);
const MISMATCH: (&str, &str) = (STATUS_INVALID, REASON_SIGNATURE_MISMATCH);
const UNAVAILABLE: (&str, &str) = (STATUS_UNVERIFIED, REASON_COMPONENT_UNAVAILABLE);
const NOT_TRUSTED: (&str, &str) = (STATUS_UNVERIFIED, REASON_FORWARDED_NOT_TRUSTED);
const NO_SIGNATURE: (&str, &str) = (STATUS_ABSENT, REASON_NO_SIGNATURE);

/// The rows of one kind, each as its columns by name.
fn cases(kind: &str) -> Vec<HashMap<&'static str, &'static str>> {
    let mut lines = CASES.lines();
    let columns: Vec<&str> = lines.next().unwrap().split('\t').collect();
    lines
        .map(|line| {
            let values: Vec<&str> = line.split('\t').collect();
            assert_eq!(values.len(), columns.len(), "{line}");
            columns.iter().copied().zip(values).collect()
        })
        .filter(|case: &HashMap<_, _>| case["kind"] == kind)
        .collect()
}

/// The value a column gives, or `None` where the key is missing.
fn written(value: &'static str) -> Option<&'static str> {
    match value {
        "<none>" => None,
        "<empty>" => Some(""),
        value => Some(value),
    }
}

/// A harness whose client serves the test key's directory.
fn harness(
    configure: impl FnOnce(AgentSignatureElementBuilder) -> AgentSignatureElementBuilder,
) -> Harness {
    let client = FakeClient::default().with(
        DIRECTORY_URL,
        FakeResponse::directory(test_key_directory(None)),
    );
    Harness::new(client, configure)
}

/// The harness of a row's two settings.
fn harness_with(fixed: Option<&str>, trusted: bool) -> Harness {
    harness(|builder| {
        let builder = builder.set_trust_forwarded_evidence(trusted);
        match fixed {
            Some(scheme) => builder.set_fixed_scheme(scheme),
            None => builder,
        }
    })
}

/// The evidence of a signed request under `prefix`, with its host and no
/// protocol.
fn signed_under(prefix: &str, signed: &Signed, host: &str) -> Vec<(String, String)> {
    [
        ("signature", signed.signature.as_str()),
        ("signature-input", signed.signature_input.as_str()),
        (
            "signature-agent",
            signed.signature_agent.as_deref().unwrap(),
        ),
        ("host", host),
    ]
    .map(|(name, value)| (format!("{prefix}.{name}"), value.to_owned()))
    .to_vec()
}

fn outcome_of(harness: &Harness, evidence: &[(String, String)]) -> (String, String) {
    let evidence: Vec<(&str, &str)> = evidence
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    outcome(&harness.process(&evidence))
}

fn owned(expected: (&str, &str)) -> (String, String) {
    (expected.0.to_owned(), expected.1.to_owned())
}

/// Signatures made for each scheme, checked against the evidence. Only the one
/// for the expected scheme verifies, and where the scheme is not known neither
/// can be rebuilt.
fn check(harness: &Harness, prefix: &str, evidence: &[(&str, &str)], expected: &str) {
    for scheme in ["http", "https"] {
        let signer = Signer {
            extra: vec![("\"@scheme\"".to_owned(), scheme.to_owned())],
            ..Signer::default()
        };
        let mut all = signed_under(prefix, &signer.sign(), "example.com");
        all.extend(
            evidence
                .iter()
                .map(|(key, value)| ((*key).to_owned(), (*value).to_owned())),
        );
        let expected = match expected {
            "<unknown>" => UNAVAILABLE,
            expected if expected == scheme => VERIFIED,
            _ => MISMATCH,
        };
        assert_eq!(
            outcome_of(harness, &all),
            owned(expected),
            "made for {scheme}, {evidence:?}"
        );
    }
}

#[test]
fn there_are_73_cases() {
    let counts = ["direct", "forwarded", "authority"].map(|kind| cases(kind).len());
    assert_eq!(counts, [52, 6, 15]);
    assert_eq!(CASES.lines().count(), 74);
}

#[test]
fn the_scheme_of_a_request_with_its_own_signature() {
    for case in cases("direct") {
        let keys = [
            "header.forwarded",
            "header.x-origin-proto",
            "header.x-forwarded-proto",
            "server.request-scheme",
            "header.protocol",
        ];
        let evidence: Vec<(&str, &str)> = keys
            .into_iter()
            .filter_map(|key| written(case[key]).map(|value| (key, value)))
            .collect();
        let harness = harness_with(written(case["fixed-scheme"]), case["trusted"] == "yes");
        check(&harness, "header", &evidence, case["scheme"]);
    }
}

/// The long s folds to an s in Unicode and not in ASCII.
#[test]
fn a_scheme_is_read_without_regard_to_its_ascii_case_alone() {
    let harness = harness_with(None, true);
    for key in ["header.x-forwarded-proto", "server.request-scheme"] {
        check(&harness, "header", &[(key, "HTTP\u{17f}")], "<unknown>");
        check(&harness, "header", &[(key, "HTTPS")], "https");
    }
}

#[test]
fn the_scheme_of_a_forwarded_signature() {
    for fixed in [None, Some("http"), Some("https")] {
        let harness = harness_with(fixed, true);
        for case in cases("forwarded") {
            let mut evidence = vec![
                ("server.request-scheme", "http"),
                ("header.protocol", "http"),
                ("header.forwarded", "proto=http"),
                ("query.request-scheme", "http"),
            ];
            evidence.extend(written(case["query.protocol"]).map(|value| ("query.protocol", value)));
            check(&harness, "query", &evidence, case["scheme"]);
        }
    }
}

#[test]
fn the_authority_in_each_scheme() {
    for prefix in ["header", "query"] {
        let harness = harness_with(None, prefix == "query");
        for case in cases("authority") {
            let unavailable = case["authority"] == "<unavailable>";
            let signer = Signer {
                host: if unavailable {
                    "example.com".to_owned()
                } else {
                    case["authority"].to_owned()
                },
                ..Signer::default()
            };
            let mut evidence = signed_under(prefix, &signer.sign(), case["host"]);
            if case["scheme"] != "<unknown>" {
                evidence.push((format!("{prefix}.protocol"), case["scheme"].to_owned()));
            }
            let expected = if unavailable { UNAVAILABLE } else { VERIFIED };
            assert_eq!(
                outcome_of(&harness, &evidence),
                owned(expected),
                "{prefix} {case:?}"
            );
        }
    }
}

#[test]
fn the_target_uri_has_the_same_scheme() {
    let harness = harness_with(None, false);
    for (scheme, made_for, expected) in [
        ("https", "https://example.com/a?b=1", VERIFIED),
        ("https", "http://example.com/a?b=1", MISMATCH),
        ("http", "http://example.com/a?b=1", VERIFIED),
        ("", "https://example.com/a?b=1", UNAVAILABLE),
    ] {
        let signer = Signer {
            cover_authority: false,
            extra: vec![("\"@target-uri\"".to_owned(), made_for.to_owned())],
            ..Signer::default()
        };
        let extra = [
            ("server.request-scheme", scheme),
            ("server.request-method", "GET"),
            ("server.request-path", "/a"),
            ("server.request-query", "b=1"),
        ];
        assert_eq!(
            outcome(&harness.process_signed(&signer.sign(), &extra)),
            owned(expected),
            "{scheme} {made_for}"
        );
    }
}

/// A signature another server passed on is looked for by its text alone, and
/// nothing is fetched for it.
#[test]
fn a_signature_that_was_passed_on_says_so() {
    let signed = Signer::default().sign();
    let there = signed.signature.as_str();
    let tagged = signed.signature_input.as_str();
    let untagged = tagged.replace("web-bot-auth", "another");
    let upper = tagged.replace("web-bot-auth", "Web-Bot-Auth");
    let joined = format!("{untagged}, {tagged}");
    let empty = Some("");
    for (own, signature, input, expected) in [
        (None, Some(there), None, NO_SIGNATURE),
        (None, None, Some(tagged), NO_SIGNATURE),
        (None, Some(there), Some(untagged.as_str()), NO_SIGNATURE),
        (None, empty, Some(tagged), NO_SIGNATURE),
        (None, Some(" \t"), Some(tagged), NO_SIGNATURE),
        (None, Some(there), Some("  "), NO_SIGNATURE),
        (None, Some(there), Some(tagged), NOT_TRUSTED),
        (empty, Some(there), Some(tagged), NOT_TRUSTED),
        (None, Some(there), Some("((( web-bot-auth"), NOT_TRUSTED),
        (None, Some(there), Some(upper.as_str()), NO_SIGNATURE),
        (None, Some(there), Some(joined.as_str()), NOT_TRUSTED),
    ] {
        let harness = harness_with(None, false);
        let mut evidence = vec![("header.host", "example.com"), ("header.protocol", "https")];
        evidence.extend(own.map(|value| ("header.signature", value)));
        evidence.extend(own.map(|value| ("header.signature-input", value)));
        evidence.extend(signature.map(|value| ("query.signature", value)));
        evidence.extend(input.map(|value| ("query.signature-input", value)));
        let data = harness.process(&evidence);
        assert_eq!(outcome(&data), owned(expected), "{evidence:?}");
        assert_eq!(harness.client.total(), 0);
        let detail = text_or_reason(data.agent_signature_agent()).unwrap_err();
        assert_eq!(
            detail.contains("was not in the request headers"),
            expected == NOT_TRUSTED,
            "{detail}"
        );
    }
}

/// The two keys are matched in any letter case.
#[test]
fn a_signature_that_was_passed_on_is_found_in_any_letter_case() {
    let harness = harness_with(None, false);
    let signed = Signer::default().sign();
    let evidence = [
        ("QUERY.Signature", signed.signature.as_str()),
        ("QUERY.Signature-Input", signed.signature_input.as_str()),
    ];
    assert_eq!(outcome(&harness.process(&evidence)), owned(NOT_TRUSTED));
    assert_eq!(harness.client.total(), 0);
}

/// A key component names a member of its own header, though another header
/// has a member of the same name.
#[test]
fn a_key_component_is_read_from_its_own_header() {
    let harness = harness_with(None, false);
    let agent = format!("\"{AGENT}\"");
    for (value, expected) in [("other", VERIFIED), ("agent", MISMATCH)] {
        let signer = Signer {
            extra: vec![
                ("\"signature-agent\";key=\"both\"".to_owned(), agent.clone()),
                (
                    "\"signature\";key=\"both\"".to_owned(),
                    if value == "other" {
                        ":YQ==:".to_owned()
                    } else {
                        agent.clone()
                    },
                ),
            ],
            ..Signer::default()
        };
        let mut signed = signer.sign();
        signed.signature.push_str(", both=:YQ==:");
        signed.signature_input.push_str(", both=()");
        let own = signed.signature_agent.take().unwrap();
        signed.signature_agent = Some(format!("{own}, both={agent}"));
        assert_eq!(
            outcome(&harness.process_signed(&signed, &[])),
            owned(expected),
            "{value}"
        );
    }
}

/// Each header covered whole has its own value.
#[test]
fn headers_covered_whole_each_have_their_own_value() {
    let harness = harness_with(None, false);
    for (host, protocol, expected) in [
        ("example.com", "https", VERIFIED),
        ("example.com", "example.com", MISMATCH),
        ("https", "https", MISMATCH),
    ] {
        let signer = Signer {
            extra: vec![
                ("\"host\"".to_owned(), host.to_owned()),
                ("\"protocol\"".to_owned(), protocol.to_owned()),
            ],
            ..Signer::default()
        };
        assert_eq!(
            outcome(&harness.process_signed(&signer.sign(), &[])),
            owned(expected),
            "{host} {protocol}"
        );
    }
}

/// One signature header of the request's own is enough for the query values
/// to change nothing, and so is a whole signature.
#[test]
fn a_request_with_its_own_signature_header_is_read_from_its_headers() {
    let harness = harness_with(None, false);
    let signed = Signer::default().sign();
    let passed_on = [
        ("query.signature", signed.signature.as_str()),
        ("query.signature-input", signed.signature_input.as_str()),
    ];
    assert_eq!(
        outcome(&harness.process_signed(&signed, &passed_on)),
        owned(VERIFIED)
    );
    let mut evidence = passed_on.to_vec();
    evidence.push(("header.signature", signed.signature.as_str()));
    assert_eq!(
        outcome(&harness.process(&evidence)),
        owned((STATUS_INVALID, REASON_MALFORMED))
    );
}
