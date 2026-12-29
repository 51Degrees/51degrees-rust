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

//! Live integration test: obtains a real 51Did from the 51Degrees cloud and
//! checks that it parses into a [`FodId`].
//!
//! The tests run once for each of the resource keys that is set, read from
//! `_51DEGREES_RESOURCE_KEY_51DID`, `_51DEGREES_RESOURCE_KEY_BESPOKE` and
//! `_51DEGREES_RESOURCE_KEY_BASIC`. Each must be a key whose properties
//! include `fodid.*`. Create one with the 51Degrees configuration page
//! sharing link <https://51degrees.com/configure/N57Wygby> (the free tier now
//! includes 51Did).
//!
//! This is a live test that needs the key plus network access, so it is marked
//! `#[ignore]` and is skipped by a plain `cargo test`. Run it explicitly with
//! `--include-ignored`:
//!
//! ```text
//! # set a key as an environment variable, then run:
//! #   PowerShell: $env:_51DEGREES_RESOURCE_KEY_BASIC = '<key>'
//! #   bash:       export _51DEGREES_RESOURCE_KEY_BASIC=<key>
//! cargo test -p fodid --test cloud_51did -- --include-ignored
//!
//! # or supply it inline for a single run:
//! _51DEGREES_RESOURCE_KEY_BASIC=<key> cargo test -p fodid --test cloud_51did -- --include-ignored
//! ```
//!
//! Run with none of them set, each test says so and checks nothing.
//!
//! For each key the test checks the cloud `id.usage` levels. `non-marketing` is
//! available on any key that includes `fodid.*`, so it is required. `standard`
//! and `personalized` are marketing usages that paid keys are expected to grant
//! in due course; they are validated when the key returns them and reported
//! when it does not, so this test starts covering them automatically once a
//! paid key is expanded for marketing.
//!
//! A call with a Resource Key is the browser's route. Each pass first asks
//! the cloud's `accessibleproperties` whether the key lists
//! `derived.HumanConfidence`, and says which it found. Where the key lists
//! HumanConfidence, the cloud holds the 51Did on the first call and hands
//! out the browser tests, so the 51Did can carry their result. That first
//! answer must carry no 51Did, give the browser test answers as the reason,
//! and carry a sealed `derived.humanconfidence`. The 51Did comes on a second
//! call with the same evidence plus `51D_BTDone`, the sealed HumanConfidence
//! the browser tests send back once they have run, and is checked there.
//! Where the key does not list HumanConfidence, there is nothing to wait
//! for. The first answer must carry no sealed HumanConfidence and must not
//! give the browser test answers as the reason, and the 51Did is checked on
//! that first answer.
//! The usages are also checked on a call with the License Key in
//! `_51DEGREES_LICENSE_KEY_51DID` alone, naming only the 51Did properties,
//! which is not handed the browser tests.

use fodid::{FodId, IdType, Usage};

use fodid_test_layout as layout;

/// The names of the resource keys the tests run with, one pass for each that
/// is set.
const RESOURCE_KEY_ENVS: [&str; 3] = [
    "_51DEGREES_RESOURCE_KEY_51DID",
    "_51DEGREES_RESOURCE_KEY_BESPOKE",
    "_51DEGREES_RESOURCE_KEY_BASIC",
];

/// The public cloud API base, used when `_51DEGREES_CLOUD_ENDPOINT` is not
/// set.
const DEFAULT_ENDPOINT: &str = "https://cloud.51degrees.com/api/v4/";

/// The cloud JSON endpoint under the API base `endpoint` gives, or under
/// [`DEFAULT_ENDPOINT`] when it gives none or only spaces.
fn json_url_under(endpoint: Option<String>) -> String {
    url_under(endpoint, "json")
}

/// The cloud endpoint `path` under the API base `endpoint` gives, or under
/// [`DEFAULT_ENDPOINT`] when it gives none or only spaces.
fn url_under(endpoint: Option<String>, path: &str) -> String {
    let base = endpoint
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_ENDPOINT.to_owned());
    format!("{}/{path}", base.trim_end_matches('/'))
}

/// The cloud JSON endpoint the tests ask, under the API base
/// `_51DEGREES_CLOUD_ENDPOINT` names, as the cloud request engine reads it.
fn cloud_json_url() -> String {
    json_url_under(std::env::var("_51DEGREES_CLOUD_ENDPOINT").ok())
}

/// The cloud `accessibleproperties` endpoint, under the same API base as
/// [`cloud_json_url`].
fn accessible_properties_url() -> String {
    url_under(
        std::env::var("_51DEGREES_CLOUD_ENDPOINT").ok(),
        "accessibleproperties",
    )
}

#[test]
fn the_endpoint_is_the_one_named_or_the_public_one() {
    assert_eq!(
        json_url_under(None),
        "https://cloud.51degrees.com/api/v4/json"
    );
    assert_eq!(
        json_url_under(Some("  ".to_owned())),
        "https://cloud.51degrees.com/api/v4/json"
    );
    assert_eq!(
        json_url_under(Some(" https://other.example.test/api/v4/ ".to_owned())),
        "https://other.example.test/api/v4/json"
    );
    assert_eq!(
        json_url_under(Some("https://other.example.test/api/v4".to_owned())),
        "https://other.example.test/api/v4/json"
    );
    assert_eq!(
        url_under(None, "accessibleproperties"),
        "https://cloud.51degrees.com/api/v4/accessibleproperties"
    );
}

/// A representative mobile User-Agent. The cloud needs Device Detection
/// evidence plus a client IP to derive a 51Did.
const USER_AGENT: &str = "Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X) \
    AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.0 Mobile/15E148 Safari/604.1";

/// A client IP for the request. 203.0.113.0/24 is the TEST-NET-3 range
/// reserved for documentation (RFC 5737).
const CLIENT_IP: &str = "203.0.113.42";

/// A cloud `id.usage` level, whether every resource key must return a 51Did
/// for it, and what the identifier must then say about itself.
struct UsageCase {
    /// The `id.usage` request value.
    name: &'static str,
    /// Whether a 51Did is required for this usage. Only `non-marketing` is
    /// required today; the marketing usages are validated when returned.
    required: bool,
    /// The usage the reader must answer with.
    expected: Usage,
    /// The terms address the identifier must carry, or `None` where it must
    /// state none. A non-marketing identifier may not reach a demand source
    /// at all, so there is nothing for a receiver to agree to.
    terms: Option<&'static str>,
}

/// The versioned Model Terms for Marketing document a marketing 51Did is
/// created under.
///
/// Written out here rather than read from the crate, because a test that
/// asked the crate what it expects would agree with itself whatever the
/// crate said. The literal is what a receiver has to be able to fetch.
const MODEL_TERMS_FOR_MARKETING_2: &str = "https://m4ow.uk/mtm/2.txt";

/// IAB TCF v2 consent strings, and the usage the service must derive from
/// each without the caller stating one.
///
/// The first sets all twelve purposes, which is personalized. The second
/// sets the Appendix 1 standard set, being purposes 1, 2, 7, 8 and 11, which
/// is standard. Both are the strings the cloud's own IabTcfElement tests use,
/// repeated here rather than shared, for the same reason as the address
/// above.
const CONSENT_STRINGS: &[(&str, Usage)] = &[
    ("AAAAAAAAAAAAAAAAAAAAAAAAAP_w", Usage::Personalized),
    ("AAAAAAAAAAAAAAAAAAAAAAAAAMMg", Usage::Standard),
];

/// The usage levels checked for the resource key. Ordered with the required
/// `non-marketing` usage first.
const USAGES: &[UsageCase] = &[
    UsageCase {
        name: "non-marketing",
        required: true,
        expected: Usage::NonMarketing,
        terms: None,
    },
    UsageCase {
        name: "standard",
        required: false,
        expected: Usage::Standard,
        terms: Some(MODEL_TERMS_FOR_MARKETING_2),
    },
    UsageCase {
        name: "personalized",
        required: false,
        expected: Usage::Personalized,
        terms: Some(MODEL_TERMS_FOR_MARKETING_2),
    },
];

/// Each of [`RESOURCE_KEY_ENVS`] that `lookup` holds a value for, with that
/// value trimmed, in the order of the list. A name with no value, or only
/// spaces, is left out.
fn keys_set(lookup: impl Fn(&str) -> Option<String>) -> Vec<(&'static str, String)> {
    RESOURCE_KEY_ENVS
        .into_iter()
        .filter_map(|name| {
            let value = lookup(name)?.trim().to_owned();
            (!value.is_empty()).then_some((name, value))
        })
        .collect()
}

/// The resource keys set in the environment, each with its name. When none
/// is set this says so, and the caller's loop checks nothing.
fn resource_keys() -> Vec<(&'static str, String)> {
    let keys = keys_set(|name| std::env::var(name).ok());
    if keys.is_empty() {
        eprintln!(
            "NOTHING CHECKED: none of {} is set. Set one to a 51Degrees \
             resource key whose properties include `fodid.*`. A free key that \
             includes 51Did comes from https://51degrees.com/configure/N57Wygby",
            RESOURCE_KEY_ENVS.join(", ")
        );
    }
    keys
}

#[test]
fn each_key_that_is_set_gets_a_pass_under_its_own_name() {
    let set = |name: &str| match name {
        "_51DEGREES_RESOURCE_KEY_51DID" => Some(" first ".to_owned()),
        "_51DEGREES_RESOURCE_KEY_BESPOKE" => Some("   ".to_owned()),
        "_51DEGREES_RESOURCE_KEY_BASIC" => Some("third".to_owned()),
        // A key under any other name is not one of the tests' keys.
        _ => Some("another".to_owned()),
    };
    assert_eq!(
        keys_set(set),
        vec![
            ("_51DEGREES_RESOURCE_KEY_51DID", "first".to_owned()),
            ("_51DEGREES_RESOURCE_KEY_BASIC", "third".to_owned()),
        ]
    );
    assert!(keys_set(|_| None).is_empty());
}

/// Calls the cloud JSON endpoint for the given `id.usage` as a browser does
/// and returns the parsed body that carries the 51Did. See
/// [`request_as_browser`].
fn request_usage(
    resource_key: &str,
    lists_human_confidence: bool,
    usage: &str,
) -> serde_json::Value {
    request_as_browser(resource_key, lists_human_confidence, "id.usage", usage)
}

/// The member of `element` named `name` in any letter case.
fn member_any_case<'a>(
    element: &'a serde_json::Value,
    name: &str,
) -> Option<&'a serde_json::Value> {
    element
        .as_object()?
        .iter()
        .find(|(member, _)| member.eq_ignore_ascii_case(name))
        .map(|(_, value)| value)
}

/// Whether an `accessibleproperties` answer lists `derived.HumanConfidence`,
/// matched in any letter case, or `None` when the answer has no `Products`
/// object, or a `derived` product with no `Properties` array, to read it
/// from.
fn lists_human_confidence(answer: &serde_json::Value) -> Option<bool> {
    let products = member_any_case(answer, "Products")?.as_object()?;
    let mut listed = false;
    for (_, product) in products
        .iter()
        .filter(|(product, _)| product.eq_ignore_ascii_case("derived"))
    {
        listed |= member_any_case(product, "Properties")?
            .as_array()?
            .iter()
            .any(|property| {
                member_any_case(property, "Name")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|name| name.eq_ignore_ascii_case("HumanConfidence"))
            });
    }
    Some(listed)
}

#[test]
fn human_confidence_is_listed_only_as_a_derived_property() {
    for (body, listed) in [
        (
            r#"{"Products":{"derived":{"Properties":[{"Name":"HumanConfidence"}]}}}"#,
            Some(true),
        ),
        (
            r#"{"products":{"Derived":{"properties":[{"name":"humanconfidence"}]}}}"#,
            Some(true),
        ),
        (
            r#"{"Products":{"derived":{"Properties":[{"Name":"HumanConfidenceSource"}]}}}"#,
            Some(false),
        ),
        (
            r#"{"Products":{"device":{"Properties":[{"Name":"HumanConfidence"}]}}}"#,
            Some(false),
        ),
        (
            r#"{"Products":{"FODid":{"Properties":[{"Name":"IdProbGlobal"}]}}}"#,
            Some(false),
        ),
        (r#"{"Products":{}}"#, Some(false)),
        (
            r#"{"Products":{"derived":{"Properties":"HumanConfidence"}}}"#,
            None,
        ),
        (r#"{"errors":["not a valid resource key"]}"#, None),
    ] {
        let answer: serde_json::Value = serde_json::from_str(body).unwrap();
        assert_eq!(lists_human_confidence(&answer), listed, "{body}");
    }
}

/// Asks the cloud's `accessibleproperties` whether `resource_key` lists
/// `derived.HumanConfidence`, and says which branch the pass under
/// `key_name` takes. An answer that cannot be read fails, so a key is never
/// put on either branch by default. Nothing printed names the key.
fn key_lists_human_confidence(key_name: &str, resource_key: &str) -> bool {
    let without_key = |text: &str| text.replace(resource_key, "[redacted]");
    let body = body_of(
        ureq::get(&accessible_properties_url()).query("resource", resource_key),
        &format!("{key_name}: accessibleproperties"),
        resource_key,
    );
    let answer: serde_json::Value = serde_json::from_str(&body).unwrap_or_else(|_| {
        panic!(
            "{key_name}: the accessibleproperties response should be JSON: {}",
            without_key(&body)
        )
    });
    let listed = lists_human_confidence(&answer).unwrap_or_else(|| {
        panic!(
            "{key_name}: the accessibleproperties response has no Products: {}",
            without_key(&body)
        )
    });
    if listed {
        eprintln!(
            "{key_name} lists derived.HumanConfidence, so its first call must be \
             held for the browser tests."
        );
    } else {
        eprintln!(
            "{key_name} does not list derived.HumanConfidence, so its first call \
             must not be held and carries no sealed HumanConfidence."
        );
    }
    listed
}

/// Calls the cloud JSON endpoint as a browser does, with one extra query
/// parameter, and returns the parsed body that carries the 51Did. Where the
/// key lists HumanConfidence that is the call with the browser test answers,
/// made after the first call was checked to be held for them. Where it does
/// not, it is the first call, checked not to be held.
fn request_as_browser(
    resource_key: &str,
    lists_human_confidence: bool,
    name: &str,
    value: &str,
) -> serde_json::Value {
    if lists_human_confidence {
        return request_with_browser_test_answers(resource_key, name, value);
    }
    let first = request_with(resource_key, name, value, None);
    assert_not_held(&format!("{name}={value}"), &first);
    first
}

/// Asserts that `first`, the first answer for a key that does not list
/// HumanConfidence, carries no sealed HumanConfidence and is not held for
/// the browser tests, and that any 51Did it carries has no null reason.
/// Each failure gives the cloud's reason for no 51Did.
fn assert_not_held(label: &str, first: &serde_json::Value) {
    let human_confidence = first
        .get("derived")
        .and_then(|derived| string_field(derived, "humanconfidence"))
        .unwrap_or_default();
    let fodid = first.get("fodid");
    let reason = fodid
        .and_then(|fodid| string_field(fodid, "idprobglobalnullreason"))
        .unwrap_or("none");
    assert!(
        !is_sealed(human_confidence),
        "{label}: the key does not list HumanConfidence, so the first answer \
         carries no sealed HumanConfidence, and it carries one of {} characters. \
         The reason given for no 51Did: '{reason}'",
        human_confidence.len()
    );
    assert!(
        !reason.starts_with(HELD_REASON),
        "{label}: the key does not list HumanConfidence, so the first answer is \
         not held for the browser tests, and it gives the reason '{reason}'"
    );
    let mut returned = Vec::new();
    if let Some(fodid) = fodid {
        for field in ["idprobglobal", "idproblic"] {
            if string_field(fodid, field).is_some() {
                assert_no_null_reason(label, fodid, field);
                returned.push(field);
            }
        }
    }
    eprintln!(
        "{label}: no hold and no sealed HumanConfidence on the first call, as \
         expected. 51Did members returned: [{}]. Reason given for no 51Did: \
         '{reason}'",
        returned.join(", ")
    );
}

/// The message a failed assertion carries.
fn panic_message(failure: &(dyn std::any::Any + Send)) -> String {
    failure
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| failure.downcast_ref::<&str>().map(|s| (*s).to_owned()))
        .unwrap_or_default()
}

#[test]
fn a_first_answer_for_a_key_without_human_confidence_must_not_be_held() {
    let sealed = "A-_z9".repeat(10);
    let unheld = serde_json::json!({
        "derived": {"humanconfidence": null},
        "fodid": {"idprobglobal": "made", "idproblic": "made"}
    });
    assert_not_held("unheld", &unheld);

    for (label, answer, says) in [
        (
            "held",
            serde_json::json!({"fodid": {
                "idprobglobal": null,
                "idprobglobalnullreason": format!("{HELD_REASON}, so no 51Did is created.")
            }}),
            "not held for the browser tests, and it gives the reason 'Can not form \
             IdProbGlobal. The browser test answers have not come back yet",
        ),
        (
            "sealed",
            serde_json::json!({
                "derived": {"humanconfidence": sealed},
                "fodid": {"idprobglobal": null, "idprobglobalnullreason": "the cloud's own words"}
            }),
            "carries no sealed HumanConfidence, and it carries one of 50 characters. \
             The reason given for no 51Did: 'the cloud's own words'",
        ),
        (
            "a 51Did with a reason",
            serde_json::json!({"fodid": {
                "idprobglobal": "made",
                "idprobglobalnullreason": "the cloud's own words"
            }}),
            "a 51Did with a null reason",
        ),
    ] {
        let failure = std::panic::catch_unwind(|| assert_not_held(label, &answer))
            .expect_err("the answer fails the check");
        let message = panic_message(failure.as_ref());
        assert!(
            message.contains(says),
            "{label}: the message said: {message}"
        );
    }
}

/// The start of the reason the cloud gives for holding the 51Did on a
/// browser's first call. The rest of the text is not pinned.
const HELD_REASON: &str =
    "Can not form IdProbGlobal. The browser test answers have not come back yet";

/// True if `value` has the shape of a sealed HumanConfidence, being 40 or
/// more base64url characters.
fn is_sealed(value: &str) -> bool {
    value.len() >= 40
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

#[test]
fn a_sealed_value_is_forty_or_more_base64url_characters() {
    assert!(is_sealed(&"A-_z9".repeat(8)));
    assert!(!is_sealed(&"A".repeat(39)));
    assert!(!is_sealed(&format!("{}=", "A".repeat(40))));
    assert!(!is_sealed(&format!("{}+", "A".repeat(40))));
}

/// Calls the cloud JSON endpoint as a browser does, with one extra query
/// parameter. The first call must carry a sealed HumanConfidence and be
/// held for the browser tests, and the
/// parsed body of the second, with the same evidence plus their answer as
/// `51D_BTDone`, is returned.
fn request_with_browser_test_answers(
    resource_key: &str,
    name: &str,
    value: &str,
) -> serde_json::Value {
    let label = format!("{name}={value}");
    let first = request_with(resource_key, name, value, None);
    let sealed = first
        .get("derived")
        .and_then(|derived| string_field(derived, "humanconfidence"))
        .unwrap_or_default();
    assert!(
        is_sealed(sealed),
        "{label}: the first answer carries a sealed HumanConfidence in \
         derived.humanconfidence, so the key must list HumanConfidence. \
         It got {} characters. The reason given for no 51Did: '{}'",
        sealed.len(),
        first
            .get("fodid")
            .and_then(|fodid| string_field(fodid, "idprobglobalnullreason"))
            .unwrap_or("none")
    );
    assert!(
        handed_browser_tests(&first),
        "{label}: a Resource Key call's first answer hands out the browser tests"
    );
    let fodid = first
        .get("fodid")
        .unwrap_or_else(|| panic!("{label}: the first answer carries the fodid member"));
    for field in ["idprobglobal", "idproblic"] {
        assert!(
            string_field(fodid, field).is_none(),
            "{label}: a Resource Key call's first answer carries no 51Did, and \
             {field} was returned"
        );
    }
    let reason = string_field(fodid, "idprobglobalnullreason").unwrap_or_default();
    assert!(
        reason.starts_with(HELD_REASON),
        "{label}: the first answer gives the reason '{reason}' for no 51Did, and \
         it should begin '{HELD_REASON}'"
    );
    eprintln!(
        "{label}: the browser tests, no 51Did and a sealed HumanConfidence of {} \
         characters on the first call, as expected",
        sealed.len()
    );
    request_with(resource_key, name, value, Some(sealed))
}

/// Asserts that the 51Did in `name` of `fodid` comes with no null reason.
fn assert_no_null_reason(label: &str, fodid: &serde_json::Value, name: &str) {
    assert!(
        string_field(fodid, &format!("{name}nullreason")).is_none(),
        "{label}: a 51Did with a null reason: {fodid}"
    );
}

/// The 51Did properties every call names.
const FODID_VALUES: &str = "fodid.idprobglobal,fodid.idproblic";

/// Calls the cloud JSON endpoint with one extra query parameter, naming the
/// 51Did properties, and returns the parsed response body. `answers` is the
/// sealed HumanConfidence the browser tests send back as `51D_BTDone`, or
/// `None` for the first call.
fn request_with(
    resource_key: &str,
    name: &str,
    value: &str,
    answers: Option<&str>,
) -> serde_json::Value {
    let mut request = ureq::get(&cloud_json_url())
        .query("resource", resource_key)
        .query("values", FODID_VALUES)
        .query("user-agent", USER_AGENT)
        .query("client-ip", CLIENT_IP)
        .query(name, value);
    if let Some(answers) = answers {
        request = request.query("51D_BTDone", answers);
    }
    let body = body_of(
        request,
        &format!("cloud request for {name}={value}"),
        resource_key,
    );
    serde_json::from_str(&body).expect("cloud response should be JSON")
}

/// Makes `request` and returns the body of its answer. An answer other than
/// 200 fails with its status and its body, with `resource_key` taken out of
/// the body. A request that gets no answer fails with the kind of error
/// alone. A ureq error's own text carries the URL, and the URL carries the
/// key, so that text is never reported.
fn body_of(request: ureq::Request, what: &str, resource_key: &str) -> String {
    match request.call() {
        Ok(response) => response
            .into_string()
            .unwrap_or_else(|e| panic!("{what}: the answer could not be read: {}", e.kind())),
        Err(ureq::Error::Status(status, response)) => panic!(
            "{what} answered {status}: {}",
            response
                .into_string()
                .unwrap_or_default()
                .replace(resource_key, "[redacted]")
        ),
        Err(e) => panic!("{what} failed: {}", e.kind()),
    }
}

/// A key-shaped value that no service accepts.
const FAKE_RESOURCE_KEY: &str = "AQ-NOT-A-REAL-KEY-000000";

/// Answers one request on loopback with 400 and a body that names
/// [`FAKE_RESOURCE_KEY`], as the cloud's error text names the key it was
/// given, and returns the URL to ask.
fn serve_400_naming_the_key() -> (String, std::thread::JoinHandle<()>) {
    use std::io::{Read, Write};

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a loopback port");
    let url = format!(
        "http://{}/json",
        listener.local_addr().expect("the address")
    );
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("one connection");
        let mut buffer = [0u8; 2048];
        let _ = stream.read(&mut buffer);
        let body = format!(
            "{{\"errors\":[\"\\u0027{FAKE_RESOURCE_KEY}\\u0027 could not be read as a valid resource key.\"]}}"
        );
        let answer = format!(
            "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = stream.write_all(answer.as_bytes());
        let _ = stream.flush();
    });
    (url, handle)
}

#[test]
fn a_failed_call_names_no_key() {
    let (url, handle) = serve_400_naming_the_key();
    let failure = std::panic::catch_unwind(|| {
        body_of(
            ureq::get(&url).query("resource", FAKE_RESOURCE_KEY),
            "status call",
            FAKE_RESOURCE_KEY,
        )
    })
    .expect_err("a 400 makes the call fail");
    let _ = handle.join();
    let message = panic_message(failure.as_ref());
    assert!(
        !message.contains(FAKE_RESOURCE_KEY) && !message.contains("127.0.0.1"),
        "the message names no key and no URL, and said: {message}"
    );
    assert!(
        message.contains("status call answered 400")
            && message.contains("could not be read as a valid resource key"),
        "the message gives the status and the cloud's words, and said: {message}"
    );

    // The client end of an open connection holds its port, so nothing else
    // can listen on it and a connection to it is refused.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a loopback port");
    let client_end = listener
        .local_addr()
        .and_then(std::net::TcpStream::connect)
        .expect("a connection");
    let closed = client_end.local_addr().expect("its address");
    let failure = std::panic::catch_unwind(|| {
        body_of(
            ureq::get(&format!("http://{closed}/json")).query("resource", FAKE_RESOURCE_KEY),
            "transport call",
            FAKE_RESOURCE_KEY,
        )
    })
    .expect_err("a refused connection makes the call fail");
    let message = panic_message(failure.as_ref());
    assert!(
        !message.contains(FAKE_RESOURCE_KEY) && !message.contains("127.0.0.1"),
        "the message names no key and no URL, and said: {message}"
    );
    assert!(
        message.starts_with("transport call failed: "),
        "the message says what failed, and said: {message}"
    );
}

/// The License Key a 51Did is made with, for the usages and the consent
/// strings, sent alone.
const LICENSE_KEY_ENV: &str = "_51DEGREES_LICENSE_KEY_51DID";

/// The request header the cloud reads a License Key from, so the key never
/// goes in the URL.
const LICENSE_KEY_HEADER: &str = "X-51D-License-Key";

/// As [`request_with`], with the License Key alone in place of a Resource
/// Key, naming the 51Did properties.
fn request_with_license(license: &str, name: &str, value: &str) -> serde_json::Value {
    let body = ureq::get(&cloud_json_url())
        .set(LICENSE_KEY_HEADER, license)
        .query("values", FODID_VALUES)
        .query("user-agent", USER_AGENT)
        .query("client-ip", CLIENT_IP)
        .query(name, value)
        .call()
        .unwrap_or_else(|e| panic!("cloud request for {name}={value} should succeed: {e}"))
        .into_string()
        .expect("cloud response should be readable");
    serde_json::from_str(&body).expect("cloud response should be JSON")
}

/// A consent management platform sends an IAB TCF consent string and no usage
/// of its own. The service decodes the string, decides the usage from the
/// purposes it grants, and records in the identifier that it did so, which is
/// bit 3 of the flags byte.
///
/// This is the half a caller cannot state for itself. An identifier whose
/// usage was stated in the request and one whose usage was decoded from a
/// consent string are both legitimate, and they are different assertions
/// about how the permission was obtained, so a receiver has to be able to
/// tell them apart. The service signs the answer, and this proves the two
/// ends agree about which bit it is and which way round it reads.
///
/// Marked `#[ignore]` for the same reason as the test above.
#[test]
#[ignore = "live cloud test: set a resource key and run with `--include-ignored` (see module docs)"]
fn consent_string_sets_the_usage_is_indirect_bit() {
    let keys = resource_keys();
    let mut proven = 0;
    for (key_name, resource_key) in &keys {
        eprintln!("Consent strings with {key_name}.");
        let listed = key_lists_human_confidence(key_name, resource_key);
        proven += consent_string_sets_the_usage_is_indirect_bit_with(|name, value| {
            request_as_browser(resource_key, listed, name, value)
        });
    }
    assert!(
        keys.is_empty() || proven > 0,
        "no resource key returned an identifier for either consent string"
    );
}

/// The consent string check for one key, sending each request with
/// `request`, and the number of identifiers whose bit it read.
fn consent_string_sets_the_usage_is_indirect_bit_with(
    request: impl Fn(&str, &str) -> serde_json::Value,
) -> usize {
    let mut proven = 0;
    for (tc_string, expected) in CONSENT_STRINGS {
        // No id.usage is sent. A stated usage wins over a consent string, so
        // sending one would leave the bit clear and this would prove the
        // opposite of what it says.
        let response = request("tcstring", tc_string);

        let Some(fodid) = response.get("fodid") else {
            eprintln!(
                "consent string granting {expected:?}: no 'fodid' element \
                 returned, so this key is not entitled to that marketing usage"
            );
            continue;
        };

        for name in ["idprobglobal", "idproblic"] {
            if let Some(value) = string_field(fodid, name) {
                assert_no_null_reason(&format!("consent/{expected:?}/{name}"), fodid, name);
                // A consent string granting a marketing usage produces a
                // marketing identifier, so the terms travel with it too.
                assert_valid_51did(
                    &format!("consent/{expected:?}/{name}"),
                    value,
                    Some(MODEL_TERMS_FOR_MARKETING_2),
                    *expected,
                    true,
                );
                proven += 1;
            }
        }
    }

    // Rust has no inconclusive result, so this says plainly what the run did
    // rather than leaving a pass to be read as proof.
    if proven == 0 {
        eprintln!(
            "NOTHING PROVEN: this key returned no identifier for either \
             consent string, so the usage is indirect bit was never read. \
             Use a key entitled to the standard or personalized usage."
        );
    } else {
        eprintln!("Usage is indirect read on {proven} identifier(s).");
    }
    proven
}

/// Asserts that `base64` is a real 51Did: a signed OWID envelope whose payload
/// carries the three 51Did fields, including the 32-byte probabilistic hash.
fn assert_valid_51did(
    label: &str,
    base64: &str,
    expected_terms: Option<&str>,
    expected_usage: Usage,
    indirect: bool,
) {
    assert!(!base64.is_empty(), "{label} should not be empty");

    let fod_id = FodId::from_base64(base64)
        .unwrap_or_else(|e| panic!("{label} should parse as a 51Did: {e}"));

    // A 51Did wraps a payload of at least PAYLOAD_LENGTH bytes carrying a
    // MATCH_KEY_LENGTH byte probabilistic value, inside a domain bearing envelope.
    assert_eq!(
        fod_id.match_key().len(),
        layout::MATCH_KEY_LENGTH,
        "{label}: hash length"
    );
    assert!(
        fod_id.payload().len() >= layout::PAYLOAD_LENGTH,
        "{label}: payload length {} is below the {} byte minimum",
        fod_id.payload().len(),
        layout::PAYLOAD_LENGTH
    );
    assert!(
        !fod_id.domain().is_empty(),
        "{label}: domain should not be empty"
    );

    // The identifier round trips byte for byte and re-parses to the same
    // probabilistic value.
    let round_trip = fod_id.as_base64().expect("should re-encode");
    let reparsed = FodId::from_base64(&round_trip).expect("should re-parse");
    assert_eq!(
        fod_id.match_key(),
        reparsed.match_key(),
        "{label}: hash should survive a base64 round trip"
    );

    // The terms travel with the identifier, so a receiver can read what it
    // was created under without asking anyone. A payload that stops at the
    // match key reads as no terms, which is why this is the assertion that
    // fails where the service has not been updated to write the byte.
    assert_eq!(
        fod_id.terms(),
        expected_terms,
        "{label}: expected the terms to be {expected_terms:?} and the \
         identifier carries {:?}. Where this reads None for a marketing \
         usage the service that answered is older than the release that \
         writes the Terms byte.",
        fod_id.terms()
    );
    assert_eq!(
        reparsed.terms(),
        expected_terms,
        "{label}: terms should survive a base64 round trip"
    );

    // The flags byte, read through the accessors rather than by masking.
    // The usage values are cumulative, being 001, 011 and 111, so a caller
    // masking the byte for the non-marketing bit reads every marketing
    // identifier as non-marketing. These assertions are the alignment
    // between what the service wrote and what this crate answers.
    assert_eq!(
        fod_id.usage(),
        expected_usage,
        "{label}: the service was asked for a {expected_usage:?} identifier \
         and this reads as {:?}",
        fod_id.usage()
    );
    assert_eq!(
        fod_id.usage_is_indirect(),
        indirect,
        "{label}: expected the usage to be recorded as {}, and it reads as {}",
        if indirect {
            "indirect, worked out from a consent string"
        } else {
            "stated by the caller"
        },
        if fod_id.usage_is_indirect() {
            "indirect, worked out from a consent string"
        } else {
            "stated by the caller"
        }
    );
    assert_eq!(
        fod_id.id_type(),
        IdType::Probabilistic,
        "{label}: an idprob* value must be a probabilistic identifier and \
         this reads as {:?}",
        fod_id.id_type()
    );

    let hash_hex: String = fod_id
        .match_key()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    println!(
        "{label}: domain={} usage={:?} indirect={} type={:?} license_id={:#010x} hash={hash_hex}",
        fod_id.domain(),
        fod_id.usage(),
        fod_id.usage_is_indirect(),
        fod_id.id_type(),
        fod_id.license_id()
    );
}

/// Reads a string field from a JSON object, returning `None` when it is
/// absent or not a non-empty string.
fn string_field<'a>(element: &'a serde_json::Value, name: &str) -> Option<&'a str> {
    element
        .get(name)
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
}

// Marked `#[ignore]` because it needs cloud keys and network access.
// Run it with `cargo test -p fodid --test cloud_51did -- --include-ignored`.
#[test]
#[ignore = "live cloud test: set a resource key and run with `--include-ignored` (see module docs)"]
fn each_usage_gets_a_51did() {
    for (key_name, resource_key) in resource_keys() {
        eprintln!("Usages with {key_name}.");
        let listed = key_lists_human_confidence(key_name, &resource_key);
        usages_get_a_51did_with(|usage| request_usage(&resource_key, listed, usage));
    }
    let Some(license) = license_key() else {
        eprintln!("{LICENSE_KEY_ENV} is not set, so the usages are not checked with it.");
        return;
    };
    eprintln!("Usages with {LICENSE_KEY_ENV} alone.");
    usages_get_a_51did_with(|usage| {
        let response = request_with_license(&license, "id.usage", usage);
        assert!(
            !handed_browser_tests(&response),
            "id.usage={usage}: a License Key call naming only the 51Did properties \
             is not handed the browser tests"
        );
        response
    });
}

/// The License Key in [`LICENSE_KEY_ENV`], trimmed, or `None` when it is
/// unset or blank.
fn license_key() -> Option<String> {
    std::env::var(LICENSE_KEY_ENV)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

/// Tells whether `response` hands out the browser tests. A browser test is
/// a Property of `browserderived` that is not empty and appears in the
/// response's `javascriptProperties`, matched in any letter case. Without
/// `javascriptProperties` in the response, any `browserderived` Property
/// that is not empty counts. No test name is written here.
fn handed_browser_tests(response: &serde_json::Value) -> bool {
    let Some(root) = response.as_object() else {
        return false;
    };
    let listed: Option<Vec<&str>> = root
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("javascriptProperties"))
        .and_then(|(_, list)| list.as_array())
        .map(|list| list.iter().filter_map(serde_json::Value::as_str).collect());
    root.iter()
        .filter(|(element, _)| element.eq_ignore_ascii_case("browserderived"))
        .filter_map(|(_, element)| element.as_object())
        .flatten()
        .filter(|(name, _)| !name.to_ascii_lowercase().ends_with("nullreason"))
        .any(|(name, value)| {
            let path = format!("browserderived.{name}");
            value.as_str().is_some_and(|script| !script.is_empty())
                && listed.as_ref().is_none_or(|listed| {
                    listed.iter().any(|entry| entry.eq_ignore_ascii_case(&path))
                })
        })
}

#[test]
fn the_browser_tests_are_handed_out_where_their_script_is_present() {
    for (body, handed) in [
        (r#"{"browserderived":{"q7hx2bjavascript":"run()"}}"#, true),
        (r#"{"BrowserDerived":{"Q7Hx2bJavaScript":"run()"}}"#, true),
        (
            r#"{"browserderived":{"k2mz9p":"","q7hx2bjavascript":"run()"},
                "javascriptProperties":["BrowserDerived.Q7Hx2bJavaScript"]}"#,
            true,
        ),
        (
            r#"{"browserderived":{"w4tlabel":"x"},
                "javascriptProperties":["browserderived.q7hx2bjavascript"]}"#,
            false,
        ),
        (r#"{"browserderived":{"q7hx2bjavascript":""}}"#, false),
        (r#"{"browserderived":{"q7hx2bjavascript":null}}"#, false),
        (
            r#"{"browserderived":{"q7hx2bjavascript":null,"q7hx2bjavascriptnullreason":"off"}}"#,
            false,
        ),
        (r#"{"fodid":{"idprobglobal":"x"}}"#, false),
    ] {
        let response: serde_json::Value = serde_json::from_str(body).unwrap();
        assert_eq!(handed_browser_tests(&response), handed, "{body}");
    }
}

/// The usage check for one key, sending each request with `request`.
fn usages_get_a_51did_with(request: impl Fn(&str) -> serde_json::Value) {
    for usage in USAGES {
        let response = request(usage.name);

        // The cloud groups 51Did properties under a 'fodid' element. It is
        // absent when the key's account does not include the fodid.* properties.
        let Some(fodid) = response.get("fodid") else {
            if usage.required {
                let top_level = response
                    .as_object()
                    .map(|o| o.keys().cloned().collect::<Vec<_>>().join(", "))
                    .unwrap_or_default();
                panic!(
                    "id.usage={}: response has no 'fodid' element; the key for the \
                     51Did tests must include the fodid.* properties. \
                     Top-level elements returned: [{top_level}]",
                    usage.name
                );
            }
            eprintln!(
                "id.usage={}: no 'fodid' element returned (this marketing usage \
                 becomes available once the key is expanded for it)",
                usage.name
            );
            continue;
        };

        // idprobglobal is the global 51Did for this usage. It is required for
        // non-marketing and validated when a marketing usage returns it.
        match string_field(fodid, "idprobglobal") {
            Some(idprobglobal) => {
                let label = format!("{}/idprobglobal", usage.name);
                assert_no_null_reason(&label, fodid, "idprobglobal");
                assert_valid_51did(&label, idprobglobal, usage.terms, usage.expected, false)
            }
            None if usage.required => {
                panic!(
                    "id.usage={}: no idprobglobal returned. fodid element: {fodid}",
                    usage.name
                )
            }
            None => eprintln!(
                "id.usage={}: no idprobglobal returned (becomes available once the \
                 key is expanded for this marketing usage)",
                usage.name
            ),
        }

        // idproblic is scoped to the caller's license and is validated whenever
        // it is returned.
        if let Some(idproblic) = string_field(fodid, "idproblic") {
            assert_no_null_reason(&format!("{}/idproblic", usage.name), fodid, "idproblic");
            assert_valid_51did(
                &format!("{}/idproblic", usage.name),
                idproblic,
                usage.terms,
                usage.expected,
                false,
            );
        }
    }
}
