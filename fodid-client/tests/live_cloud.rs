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

//! Live integration test for the server side of a 51Did: create one through
//! the cloud, verify it two ways, seal a creator context result and redeem
//! that result with the license key.
//!
//! Every other test in this crate answers from a stub transport, so nothing
//! here had ever run against the service the crate is written for. This test
//! covers the whole server-side sequence:
//!
//! 1. Create. A call to the cloud `json` endpoint with the resource key is
//!    the browser's route. The test first asks the cloud's
//!    `accessibleproperties` whether the key lists `derived.HumanConfidence`,
//!    and says which it found. Where the key lists it, the cloud holds the
//!    51Did on the first call and hands out the browser tests, so the 51Did
//!    can carry their result. The test checks that first answer carries no
//!    51Did, gives the browser test answers as the reason, and carries a
//!    sealed `derived.humanconfidence`. The identifier comes on a second call
//!    with the same evidence plus `51D_BTDone`, the sealed HumanConfidence
//!    the browser tests send back once they have run. Where the key does not
//!    list it, there is nothing to wait for. The first answer must carry no
//!    sealed HumanConfidence and must not give the browser test answers as
//!    the reason, and the identifier is taken from it. The test asks at
//!    `id.usage=standard`, falling back to `non-marketing` for a key that
//!    grants no marketing usage.
//! 2. Read it back. [`FodId::from_base64`] parses what the cloud returned.
//! 3. Verify through the cloud, with [`DidClient::verify`].
//! 4. Verify offline, with [`DidClient::verify_signature_detailed`], which
//!    fetches the signing keys and checks the signature against the key in
//!    force when the identifier was created.
//! 5. Seal a creator context result, with a plain call to `verify-context`.
//!    That endpoint is a browser call, so the client does not carry it, and
//!    this test stands in for the browser.
//! 6. Redeem, with [`DidClient::redeem_encoded`], and read the factors.
//!
//! The test needs a resource key and network access, so it is `#[ignore]`d
//! and a plain `cargo test` leaves it alone. Run it with:
//!
//! ```text
//! cargo test -p fodid-client --test live_cloud -- --include-ignored
//! ```
//!
//! The test runs once for each of the resource keys that is set, read from
//! `_51DEGREES_RESOURCE_KEY_51DID`, `_51DEGREES_RESOURCE_KEY_BESPOKE` and
//! `_51DEGREES_RESOURCE_KEY_BASIC`. With none of them set the test says why
//! and passes, so a run with no keys stays green.
//!
//! The pass with `_51DEGREES_RESOURCE_KEY_51DID` is given
//! `_51DEGREES_LICENSE_KEY_51DID`, the license key of the same account, when
//! it is set, and runs every step. The other two passes run with no license
//! key and stop once any identifier they were given is read back. The redemption must read the sealed verdict,
//! and the signature and every factor are checked. A key that answers
//! `unreadable` fails the test, because the service only opens a sealed
//! result for a license key of the account whose resource key sealed it, so
//! the run was given a mismatched pair.

#![cfg(feature = "reqwest-client")]

use fodid::FodId;
use fodid_client::{DidClient, RedemptionOutcome, SignatureCheck, SignatureOutcome};

/// The cloud the test runs against, overridden with
/// `_51DEGREES_CLOUD_ENDPOINT` for a private deployment, exactly as the client
/// itself is.
const DEFAULT_ENDPOINT: &str = "https://cloud.51degrees.com/api/v4/";

/// The User-Agent supplied as evidence at creation. It travels as a query
/// parameter rather than a header, because a browser-shaped User-Agent header
/// makes the service apply the create-last rule and refuse to form an
/// identifier until the page has run its snippets, which no test can do.
const USER_AGENT_EVIDENCE: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) \
     AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

/// The client IP supplied as evidence at creation.
const CLIENT_IP_EVIDENCE: &str = "8.8.8.8";

/// The challenge that binds the sealed result to this one transaction.
const CHALLENGE: &str = "fodid-client-live-test";

/// The nine creator context factors the cloud reports, in the order the
/// specification gives them. A tenth name, or one of these missing, is a
/// change this crate has to follow, so the test names them all.
const FACTORS: [&str; 9] = [
    "transport",
    "device",
    "browserip",
    "connectionip",
    "asn",
    "platformname",
    "platformversion",
    "browsername",
    "browserversion",
];

/// The name of each resource key the test runs with, and the name of the
/// license key of the same account where there is one.
const PASSES: [(&str, Option<&str>); 3] = [
    (
        "_51DEGREES_RESOURCE_KEY_51DID",
        Some("_51DEGREES_LICENSE_KEY_51DID"),
    ),
    ("_51DEGREES_RESOURCE_KEY_BESPOKE", None),
    ("_51DEGREES_RESOURCE_KEY_BASIC", None),
];

/// One run of the test, with the name its resource key was read from.
#[derive(Debug, PartialEq)]
struct Pass {
    name: &'static str,
    resource_key: String,
    license_key: Option<String>,
}

/// A pass for each of [`PASSES`] whose resource key `lookup` holds, in the
/// order of the list, with its license key when `lookup` holds that too.
fn passes_set(lookup: impl Fn(&str) -> Option<String>) -> Vec<Pass> {
    PASSES
        .into_iter()
        .filter_map(|(name, license_name)| {
            Some(Pass {
                name,
                resource_key: lookup(name)?,
                license_key: license_name.and_then(&lookup),
            })
        })
        .collect()
}

/// The passes the environment holds keys for.
fn passes() -> Vec<Pass> {
    passes_set(non_blank_variable)
}

#[test]
fn each_key_that_is_set_gets_a_pass_with_the_license_key_of_its_account() {
    let set = |name: &str| match name {
        "_51DEGREES_RESOURCE_KEY_51DID" => Some("did".to_owned()),
        "_51DEGREES_LICENSE_KEY_51DID" => Some("did-license".to_owned()),
        "_51DEGREES_RESOURCE_KEY_BASIC" => Some("basic".to_owned()),
        "_51DEGREES_RESOURCE_KEY_BESPOKE" => None,
        // A key under any other name is not one of the test's keys.
        _ => Some("another".to_owned()),
    };
    assert_eq!(
        passes_set(set),
        vec![
            Pass {
                name: "_51DEGREES_RESOURCE_KEY_51DID",
                resource_key: "did".to_owned(),
                license_key: Some("did-license".to_owned()),
            },
            Pass {
                name: "_51DEGREES_RESOURCE_KEY_BASIC",
                resource_key: "basic".to_owned(),
                license_key: None,
            },
        ]
    );
    assert!(passes_set(|_| None).is_empty());
}

/// The trimmed value of an environment variable, or `None` when it is unset
/// or holds nothing but whitespace.
fn non_blank_variable(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

/// What a redacted secret is replaced with, so a failure message says
/// plainly that something was taken out rather than looking truncated.
const REDACTED: &str = "[redacted]";

/// The shortest run after the `AQ` that marks a resource key, chosen so
/// ordinary words starting `AQ` are left alone.
const LEAST_KEY_TAIL: usize = 12;

/// The endpoint the test and the client both use.
fn endpoint() -> String {
    std::env::var("_51DEGREES_CLOUD_ENDPOINT")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_ENDPOINT.to_owned())
}

/// Percent-encode a query string value, leaving only the characters that
/// never need it. A 51Did is standard base64, so it carries `+` and `/`, and
/// a raw `+` in a query string decodes as a space.
fn encode(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

/// A client error as text, redacted.
///
/// The client builds the verify and key URLs with the resource key as a
/// path segment, and its transport errors carry the URL they were given,
/// whilst an unexpected status carries the service's body, which names the
/// key. So none of these errors can be reported as they stand.
fn redacted(error: &fodid_client::Error) -> String {
    redact(&format!("{error:?}"))
}

/// Replace every secret in the text with [`REDACTED`].
///
/// The cloud writes the resource key into its own error text, so a failure
/// body carries the key even though the URL is never printed. Anything
/// this test takes from the service goes through here first.
///
/// Two passes run. The first replaces the values this process actually
/// holds, both as they are and percent-encoded as the URL carries them,
/// which cannot miss whatever shape the key has. The second replaces
/// anything else shaped like a resource key, so a key this process never
/// held, for example one named in a message about another key, does not
/// reach the log either.
fn redact(text: &str) -> String {
    let held = passes()
        .into_iter()
        .flat_map(|pass| [Some(pass.resource_key), pass.license_key])
        .flatten();
    redact_secrets(text, held)
}

/// The two passes, with the held secrets given rather than read, so the
/// first pass can be tested without touching the process environment.
fn redact_secrets(text: &str, secrets: impl IntoIterator<Item = String>) -> String {
    let mut out = text.to_owned();
    for secret in secrets {
        out = out.replace(&secret, REDACTED);
        let encoded = encode(&secret);
        if encoded != secret {
            out = out.replace(&encoded, REDACTED);
        }
    }
    redact_key_shaped(&out)
}

/// Replace every run that starts `AQ` and carries at least
/// [`LEAST_KEY_TAIL`] more characters of the base64 url alphabet, which is
/// the shape every 51Degrees resource key has.
fn redact_key_shaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("AQ") {
        out.push_str(&rest[..start]);
        let tail = &rest[start + "AQ".len()..];
        let length = tail
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
            .unwrap_or(tail.len());
        if length >= LEAST_KEY_TAIL {
            out.push_str(REDACTED);
            rest = &tail[length..];
        } else {
            out.push_str("AQ");
            rest = tail;
        }
    }
    out.push_str(rest);
    out
}

/// GET a URL and return the body, failing with the status and the body when
/// the service answers anything other than 200. The URL is never printed,
/// because it carries the resource key, and the body is put through
/// [`redact`] first, because the service writes the key into its own error
/// text and so the body carries it too.
fn get(url: &str, what: &str) -> String {
    get_with(url, &[], what)
}

/// As [`get`], with the request headers given.
fn get_with(url: &str, headers: &[(&str, &str)], what: &str) -> String {
    let mut request = ureq::get(url);
    for (name, value) in headers {
        request = request.set(name, value);
    }
    match request.call() {
        Ok(response) => response
            .into_string()
            .unwrap_or_else(|e| panic!("reading the {what} response: {}", redact(&e.to_string()))),
        Err(ureq::Error::Status(status, response)) => {
            let body = response.into_string().unwrap_or_default();
            panic!("{what} answered {status}: {}", redact(&body));
        }
        // A transport failure is reported by its kind alone. The error's own
        // Display writes the URL it was given, and that URL carries the
        // resource key, so formatting the error whole would put the key in
        // the panic message and so into the job log.
        Err(e) => panic!("the {what} request failed: {}", e.kind()),
    }
}

/// The 51Did properties a call names.
const FODID_VALUES: &str = "fodid.idprobglobal,fodid.idproblic";

/// The start of the reason the cloud gives for holding the 51Did on a
/// browser's first call. The rest of the text is not pinned.
const HELD_REASON: &str =
    "Can not form IdProbGlobal. The browser test answers have not come back yet";

/// Ask the cloud for an identifier with the resource key at the given usage,
/// and return the whole response. A Resource Key call is the browser's
/// route. `answers` is the sealed HumanConfidence the browser tests send
/// back as `51D_BTDone` once they have run, or `None` for the first call.
fn create(resource_key: &str, usage: &str, answers: Option<&str>) -> serde_json::Value {
    let mut url = format!(
        "{}json?resource={}&values={}&user-agent={}&client-ip={}&id.usage={}",
        endpoint(),
        encode(resource_key),
        encode(FODID_VALUES),
        encode(USER_AGENT_EVIDENCE),
        encode(CLIENT_IP_EVIDENCE),
        encode(usage),
    );
    if let Some(answers) = answers {
        url.push_str(&format!("&51D_BTDone={}", encode(answers)));
    }
    let body = get(&url, "cloud json endpoint");
    serde_json::from_str(&body).expect("the cloud json response should be JSON")
}

/// True if `response` hands out the browser tests. That means a non-empty
/// Property of `browserderived` that the response's `javascriptProperties`
/// lists, in any letter case. If the response has no `javascriptProperties`,
/// any non-empty Property of `browserderived` will do. The check names no
/// browser test.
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

/// Assert that `response`, the first answer to a Resource Key call at
/// `usage`, is held for the browser tests, and return the sealed
/// HumanConfidence it carries. That answer carries a sealed
/// `derived.humanconfidence`, hands out the browser tests, carries no 51Did,
/// and gives the browser test answers as the reason.
fn assert_browser_route(response: &serde_json::Value, usage: &str) -> String {
    let sealed = response
        .get("derived")
        .and_then(|derived| derived.get("humanconfidence"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    assert!(
        is_sealed(sealed),
        "id.usage={usage}: the first answer carries a sealed HumanConfidence in \
         derived.humanconfidence, so the key must list HumanConfidence. \
         It got {} characters. The reason given for no 51Did: '{}'",
        sealed.len(),
        redact(first_null_reason(response))
    );
    assert!(
        handed_browser_tests(response),
        "id.usage={usage}: a Resource Key call is handed the browser tests"
    );
    let fodid = response
        .get("fodid")
        .expect("the answer carries the fodid member");
    assert!(
        first_identifier(fodid).is_none(),
        "id.usage={usage}: a Resource Key call's first answer carries no 51Did"
    );
    let reason = fodid
        .get("idprobglobalnullreason")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    assert!(
        reason.starts_with(HELD_REASON),
        "id.usage={usage}: the first answer gives the reason '{}' for no 51Did, \
         and it should begin '{HELD_REASON}'",
        redact(reason)
    );
    eprintln!(
        "id.usage={usage}: the resource key's first answer carries the browser tests, \
         no 51Did and a sealed HumanConfidence of {} characters.",
        sealed.len()
    );
    sealed.to_owned()
}

/// The reason the first answer gives for no global 51Did, or `none`.
fn first_null_reason(response: &serde_json::Value) -> &str {
    response
        .get("fodid")
        .and_then(|fodid| fodid.get("idprobglobalnullreason"))
        .and_then(serde_json::Value::as_str)
        .filter(|reason| !reason.is_empty())
        .unwrap_or("none")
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
/// `derived.HumanConfidence`, and says which branch the pass takes. An
/// answer that cannot be read fails, so a key is never put on either branch
/// by default. [`get`] keeps the key out of any failure.
fn key_lists_human_confidence(resource_key: &str) -> bool {
    let url = format!(
        "{}accessibleproperties?resource={}",
        endpoint(),
        encode(resource_key)
    );
    let body = get(&url, "accessibleproperties endpoint");
    let answer: serde_json::Value = serde_json::from_str(&body).unwrap_or_else(|_| {
        panic!(
            "the accessibleproperties response should be JSON: {}",
            redact(&body)
        )
    });
    let listed = lists_human_confidence(&answer).unwrap_or_else(|| {
        panic!(
            "the accessibleproperties response has no Products: {}",
            redact(&body)
        )
    });
    if listed {
        eprintln!(
            "the resource key lists derived.HumanConfidence, so its first call \
             must be held for the browser tests."
        );
    } else {
        eprintln!(
            "the resource key does not list derived.HumanConfidence, so its \
             first call must not be held and carries no sealed HumanConfidence."
        );
    }
    listed
}

/// Assert that `response`, the first answer at `usage` for a key that does
/// not list HumanConfidence, carries no sealed HumanConfidence and is not
/// held for the browser tests, and return its `fodid` member. Each failure
/// gives the cloud's reason for no 51Did.
fn assert_not_held(response: &serde_json::Value, usage: &str) -> serde_json::Value {
    let human_confidence = response
        .get("derived")
        .and_then(|derived| derived.get("humanconfidence"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    let reason = redact(first_null_reason(response));
    assert!(
        !is_sealed(human_confidence),
        "id.usage={usage}: the key does not list HumanConfidence, so the first \
         answer carries no sealed HumanConfidence, and it carries one of {} \
         characters. The reason given for no 51Did: '{reason}'",
        human_confidence.len()
    );
    assert!(
        !reason.starts_with(HELD_REASON),
        "id.usage={usage}: the key does not list HumanConfidence, so the first \
         answer is not held for the browser tests, and it gives the reason \
         '{reason}'"
    );
    let fodid = response
        .get("fodid")
        .cloned()
        .unwrap_or_else(|| panic!("the fodid member is present at {usage}"));
    eprintln!(
        "id.usage={usage}: no hold and no sealed HumanConfidence on the first \
         call, as expected. 51Did {}. Reason given for no 51Did: '{reason}'",
        if first_identifier(&fodid).is_some() {
            "returned"
        } else {
            "not returned"
        }
    );
    fodid
}

#[test]
fn a_first_answer_for_a_key_without_human_confidence_must_not_be_held() {
    let unheld = serde_json::json!({
        "derived": {"humanconfidence": null},
        "fodid": {"idprobglobal": "made"}
    });
    assert_eq!(
        assert_not_held(&unheld, "standard"),
        serde_json::json!({"idprobglobal": "made"})
    );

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
                "derived": {"humanconfidence": "A-_z9".repeat(10)},
                "fodid": {"idprobglobal": null, "idprobglobalnullreason": "the cloud's own words"}
            }),
            "carries no sealed HumanConfidence, and it carries one of 50 characters. \
             The reason given for no 51Did: 'the cloud's own words'",
        ),
    ] {
        let failure = std::panic::catch_unwind(|| assert_not_held(&answer, "standard"))
            .expect_err("the answer fails the check");
        let message = failure
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| failure.downcast_ref::<&str>().copied())
            .unwrap_or_default();
        assert!(
            message.contains(says),
            "{label}: the message said: {message}"
        );
    }
}

/// The `fodid` member of the answer that carries the 51Did at `usage`, given
/// `first`, the first call's answer. Where the key lists HumanConfidence that
/// is the call with the browser test answers. Where it does not, it is
/// `first` itself, checked not to be held.
fn create_as_browser(
    resource_key: &str,
    usage: &str,
    first: &serde_json::Value,
    lists_human_confidence: bool,
) -> serde_json::Value {
    if lists_human_confidence {
        create_with_browser_test_answers(resource_key, usage, first)
    } else {
        assert_not_held(first, usage)
    }
}

/// The `fodid` member of the answer to the call that carries the browser
/// test answers, made at `usage` after `first`, the first call's answer,
/// was checked to be held for them.
fn create_with_browser_test_answers(
    resource_key: &str,
    usage: &str,
    first: &serde_json::Value,
) -> serde_json::Value {
    let sealed = assert_browser_route(first, usage);
    create(resource_key, usage, Some(&sealed))
        .get("fodid")
        .cloned()
        .unwrap_or_else(|| panic!("the fodid member is present at {usage}"))
}

/// The first identifier the `fodid` member carries, with its name, or `None`
/// when every one of them is null.
fn first_identifier(fodid: &serde_json::Value) -> Option<(String, String)> {
    let members = fodid.as_object()?;
    members.iter().find_map(|(name, value)| {
        if name.ends_with("nullreason") {
            return None;
        }
        value
            .as_str()
            .filter(|encoded| !encoded.is_empty())
            .map(|encoded| (name.clone(), encoded.to_owned()))
    })
}

/// Every null reason the `fodid` member carries, joined, so a skip says why.
/// The text is the service's own, so it is redacted like any other.
fn null_reasons(fodid: &serde_json::Value) -> String {
    let joined = fodid
        .as_object()
        .map(|members| {
            members
                .iter()
                .filter(|(name, _)| name.ends_with("nullreason"))
                .filter_map(|(_, value)| value.as_str())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default();
    redact(&joined)
}

/// Seal a creator context result for the identifier, standing in for the
/// browser call the client deliberately does not carry.
fn verify_context(resource_key: &str, encoded_51did: &str) -> Option<String> {
    let url = format!(
        "{}id/verify-context/{}?51did={}&challenge={}",
        endpoint(),
        encode(resource_key),
        encode(encoded_51did),
        encode(CHALLENGE),
    );
    let body = get(&url, "verify-context endpoint");
    let parsed: serde_json::Value =
        serde_json::from_str(&body).expect("the verify-context response should be JSON");
    parsed
        .get("result")
        .and_then(|result| result.as_str())
        .map(str::to_owned)
}

/// A resource key that is not a real one, used wherever a test needs a
/// key-shaped value. It is deliberately not a key any service accepts.
const FAKE_RESOURCE_KEY: &str = "AQ-NOT-A-REAL-KEY-000000";

/// The cloud writes the key it was given into its own error text, so a
/// failure body carries it. This is the shape of that text, with the
/// fake key in place of a real one.
fn error_body_naming(key: &str) -> String {
    format!("{{ \"errors\":[\"\\u0027{key}\\u0027 could not be read as a valid resource key.\"]}}")
}

/// Answer one request on loopback with 400 and the given body, so a
/// test can make [`get`] fail without a network or a real key.
fn serve_once(body: String) -> (String, std::thread::JoinHandle<()>) {
    use std::io::{Read, Write};

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a loopback port");
    let url = format!(
        "http://{}/answer",
        listener.local_addr().expect("the bound address")
    );
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("one connection");
        let mut buffer = [0u8; 1024];
        let _ = stream.read(&mut buffer);
        let response = format!(
            "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = stream.write_all(response.as_bytes());
        let _ = stream.flush();
    });
    (url, handle)
}

/// The call really fails, on the status path, and the panic message
/// carries no key. The server is on loopback and the key is a fake one, so
/// this needs no network and no secret and runs in an ordinary test pass.
#[test]
fn a_failing_call_panics_without_naming_the_key() {
    let body = error_body_naming(FAKE_RESOURCE_KEY);
    assert!(
        body.contains(FAKE_RESOURCE_KEY),
        "the service body names the key"
    );

    let (url, handle) = serve_once(body);
    let failure = std::panic::catch_unwind(|| get(&url, "test endpoint"))
        .expect_err("a 400 makes the call fail");
    let _ = handle.join();

    let message = failure
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| failure.downcast_ref::<&str>().copied())
        .expect("the panic carries a message");
    assert!(
        !message.contains(FAKE_RESOURCE_KEY),
        "the panic message names no key, and said: {message}"
    );
    assert!(
        message.contains("400") && message.contains("test endpoint"),
        "the panic still says what failed and how, and said: {message}"
    );
    assert!(
        message.contains("could not be read as a valid resource key"),
        "the reason the service gave survives, and said: {message}"
    );
}

/// The first pass, on the values this process holds. The secrets are given
/// rather than read, so nothing touches the process environment.
#[test]
fn a_held_secret_is_replaced_whatever_shape_it_has() {
    let secret = "not-key-shaped-at-all";
    let text = format!(
        "the service said '{secret}' and the url carried {}",
        encode(secret)
    );

    let redacted = redact_secrets(&text, [secret.to_owned()]);

    assert!(
        !redacted.contains(secret),
        "the held value is gone, and said: {redacted}"
    );
    assert!(
        !redacted.contains(&encode(secret)),
        "the percent-encoded form is gone too, and said: {redacted}"
    );
    assert!(
        redacted.contains("the service said"),
        "the rest of the message survives, and said: {redacted}"
    );
}

/// A client error carries the URL it was given, and the verify and key
/// URLs put the resource key in the path, so the error has to be
/// redacted before it is reported.
#[test]
fn a_client_error_is_reported_without_its_url() {
    let error = fodid_client::Error::Transport(format!(
        "failed to send request to 'https://cloud.51degrees.com/api/v4/id/key/{FAKE_RESOURCE_KEY}': timed out"
    ));

    let reported = redacted(&error);

    assert!(
        !reported.contains(FAKE_RESOURCE_KEY),
        "the reported error names no key, and said: {reported}"
    );
    assert!(
        reported.contains("timed out"),
        "what went wrong still survives, and said: {reported}"
    );
}

/// The second pass, on a key this process never held, and the words
/// around it that must be left alone.
#[test]
fn a_key_shaped_run_is_replaced_and_ordinary_words_are_not() {
    let redacted = redact_secrets(
        &format!("AQ and AQUA and {FAKE_RESOURCE_KEY} and AQ12345678901."),
        [],
    );

    assert_eq!(
        "AQ and AQUA and [redacted] and AQ12345678901.", redacted,
        "only the run long enough to be a key is replaced"
    );
}

#[tokio::test]
#[ignore = "live cloud test: set a resource key and run with `--include-ignored` (see module docs)"]
async fn creates_verifies_and_redeems_a_51did_against_the_live_cloud() {
    let passes = passes();
    if passes.is_empty() {
        eprintln!(
            "no resource key in the environment, so the live 51Did client test \
             is skipped. Set _51DEGREES_RESOURCE_KEY_51DID, \
             _51DEGREES_RESOURCE_KEY_BESPOKE or _51DEGREES_RESOURCE_KEY_BASIC \
             to a key that carries the 51Did product."
        );
    }
    for pass in passes {
        eprintln!(
            "51Did client pass with {}, license key {}.",
            pass.name,
            if pass.license_key.is_some() {
                "set"
            } else {
                "none"
            }
        );
        creates_verifies_and_redeems_a_51did(&pass.resource_key, pass.license_key).await;
    }
}

/// The whole sequence for one resource key, making the identifier and
/// redeeming with `license` where there is one.
async fn creates_verifies_and_redeems_a_51did(resource_key: &str, license: Option<String>) {
    // 1. Create. A Resource Key call is the browser's route. Where the key
    //    lists HumanConfidence its first answer is held for the browser
    //    tests, and the identifier comes on the call that carries their
    //    answers. Otherwise it comes on the first answer. A key that grants
    //    no marketing usage refuses `standard`, so the test falls back to the
    //    usage every 51Did key grants.
    let listed = key_lists_human_confidence(resource_key);
    let mut usage = "standard";
    let first = create(resource_key, usage, None);
    if first.get("fodid").is_none() {
        assert!(
            license.is_none(),
            "the pass with a license key is given a resource key that carries \
             the 51Did product"
        );
        eprintln!(
            "this resource key carries no 51Did product, so the live 51Did \
             client test is skipped."
        );
        return;
    }
    let mut fodid = create_as_browser(resource_key, usage, &first, listed);
    if first_identifier(&fodid).is_none() {
        eprintln!(
            "no identifier at id.usage=standard ({}), retrying at non-marketing.",
            null_reasons(&fodid)
        );
        usage = "non-marketing";
        fodid = create_as_browser(
            resource_key,
            usage,
            &create(resource_key, usage, None),
            listed,
        );
    }
    let (name, encoded) = first_identifier(&fodid).unwrap_or_else(|| {
        panic!(
            "the cloud formed no identifier at either usage: {}",
            null_reasons(&fodid)
        )
    });
    for field in ["idprobglobal", "idproblic"] {
        let has_51did = fodid
            .get(field)
            .and_then(serde_json::Value::as_str)
            .is_some_and(|value| !value.is_empty());
        assert!(
            !has_51did
                || fodid
                    .get(format!("{field}nullreason"))
                    .and_then(serde_json::Value::as_str)
                    .is_none(),
            "the {field} 51Did comes with no null reason: {}",
            null_reasons(&fodid)
        );
    }
    eprintln!(
        "created {name} at id.usage={usage}, {} characters",
        encoded.len()
    );

    // 2. Read it back.
    let fod_id = FodId::from_base64(&encoded)
        .unwrap_or_else(|e| panic!("the cloud's {name} should parse: {e}"));
    assert!(
        !fod_id.match_key().is_empty(),
        "the parsed identifier carries a match key"
    );
    let Some(license) = license else {
        eprintln!("no license key, so the rest of the live 51Did client test is skipped.");
        return;
    };

    let client = DidClient::builder(resource_key.to_owned())
        .endpoint(endpoint())
        .license_key(license)
        .build()
        .expect("the client builds");
    assert!(client.has_license_key());

    // 3. Verify through the cloud.
    assert!(
        client
            .verify(&fod_id)
            .await
            .unwrap_or_else(|e| panic!("the verify call succeeds: {}", redacted(&e))),
        "the cloud verifies the identifier it just created"
    );

    // 3a. Verify through the cloud with the detailed call, which sends the
    //     license key. Whatever Human Confidence the answer carries is
    //     printed, and a Value never comes with a reason for its absence.
    let answer = client
        .verify_detailed(&fod_id)
        .await
        .unwrap_or_else(|e| panic!("the detailed verify call succeeds: {}", redacted(&e)));
    assert!(
        answer.valid(),
        "the detailed call verifies the identifier too: {}",
        redact(answer.body())
    );
    assert!(
        answer.human_confidence().is_none() || answer.human_confidence_null_reason().is_none(),
        "a Human Confidence Value comes with no null reason: {}",
        redact(answer.body())
    );
    eprintln!(
        "detailed verify: valid, humanConfidence {:?}, reason {}.",
        answer.human_confidence(),
        if answer.human_confidence_null_reason().is_some() {
            "given"
        } else {
            "none"
        }
    );

    // 4. Verify offline against the key in force when it was created.
    assert_eq!(
        client
            .verify_signature_detailed(&fod_id)
            .await
            .unwrap_or_else(|e| {
                panic!("the offline signature check succeeds: {}", redacted(&e))
            }),
        SignatureCheck::Verified,
        "the signature checks against the published key for its date"
    );

    // 5. Seal a creator context result. A deployment holding no creator
    //    context secret returns no result, and there is nothing to redeem.
    let Some(sealed) = verify_context(resource_key, &encoded) else {
        eprintln!(
            "verify-context returned no sealed result, so this deployment holds \
             no creator context secret and the redemption is skipped."
        );
        return;
    };

    // 6. Redeem.
    let outcome = client
        .redeem_encoded(&encoded, &sealed, Some(CHALLENGE))
        .await
        .unwrap_or_else(|e| panic!("the redeem call succeeds: {}", redacted(&e)));

    // The license key must read the result, so a mismatched pair is a
    // failure.
    assert_ne!(
        outcome.outcome(),
        RedemptionOutcome::Unreadable,
        "a license key was supplied, so the sealed result must be readable. Is the \
         license key from the same account as the resource key? {}",
        redact(outcome.body())
    );

    assert_eq!(
        outcome.signature(),
        SignatureOutcome::Verified,
        "the redemption reports the signature as verified: {}",
        redact(outcome.body())
    );

    // The identifier was created with a User-Agent and a client IP that are
    // not this machine's, so several factors are expected to differ. What
    // matters here is that every factor is named and reported.
    let factors = outcome.factors().unwrap_or_else(|| {
        panic!(
            "the redemption names the factors: {}",
            redact(outcome.body())
        )
    });
    for factor in FACTORS {
        assert!(
            factors.contains_key(factor),
            "the '{factor}' factor is reported: {}",
            redact(outcome.body())
        );
    }
    assert_eq!(
        factors.len(),
        FACTORS.len(),
        "exactly the nine known factors are reported: {}",
        redact(outcome.body())
    );
    // A service that predates status sends none, and the outcome is then
    // worked out from context. A current one says success.
    assert_eq!(
        outcome.outcome(),
        RedemptionOutcome::Success,
        "the redemption succeeds: {}",
        redact(outcome.body())
    );
    assert!(
        matches!(outcome.status_value(), None | Some("success")),
        "status is absent or success: {}",
        redact(outcome.body())
    );
    assert!(
        outcome.human_confidence().is_none() || outcome.human_confidence_null_reason().is_none(),
        "a Human Confidence Value comes with no null reason: {}",
        redact(outcome.body())
    );
    eprintln!(
        "redeemed: signature {:?}, context {:?}, {} factors, status {:?}, humanConfidence {:?}.",
        outcome.signature(),
        outcome.context(),
        factors.len(),
        outcome.status_value(),
        outcome.human_confidence()
    );
}
