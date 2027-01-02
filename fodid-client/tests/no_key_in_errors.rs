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

//! A failing 51Did call must never print the resource key or the licence key.
//!
//! The 51Did routes carry the resource key as part of the route, so the address
//! quotes it, and the service repeats the key back inside its own message when
//! it cannot read the key. Both the `Display` and the `Debug` form are checked,
//! because `unwrap` and `expect` print the `Debug` one.

use std::sync::{Arc, Mutex};

use fodid::{Creator, Crypto, FodId};
use fodid_client::{
    DidClient, DidHttpClient, DidHttpRequest, DidHttpResponse, HttpMethod, HumanConfidenceClient,
    LocalBoxFuture,
};

/// The only key-shaped value written anywhere in this repository. It is not a
/// real resource key and the service refuses it.
const NOT_A_KEY: &str = "AQ-NOT-A-REAL-KEY-000000";

/// A key that does not have the shape of a 51Degrees resource key, used to
/// prove the client removes the value it holds and not just the shape.
const KEY_OF_NO_PARTICULAR_SHAPE: &str = "totally-ordinary-looking-value-1234";

/// The payload header and match key lengths, taken from the specification at
/// <https://github.com/51Degrees/specifications/blob/main/did-specification/identifier-layout.md>
/// rather than from the crate.
const HEADER_LENGTH: usize = 5;
const MATCH_KEY_LENGTH: usize = 32;

/// The flags byte of the payload below. Payload version 0, identifier type
/// probabilistic and usage bit 0 set, which is the smallest flags byte the
/// specification calls a 51Did. A byte of all zeros states no usage at all
/// and is not one.
const FLAGS: u8 = 0b0000_0001;

/// A 51Did that parses, so a verify or redeem call reaches the transport
/// rather than being refused before the call is made. Nothing here depends on
/// the signature, only on the value being a 51Did at all.
fn a_51did() -> String {
    let creator = Creator::new("51degrees.com", Crypto::new()).expect("create a creator");
    let mut payload = vec![0u8; HEADER_LENGTH + MATCH_KEY_LENGTH];
    payload[0] = FLAGS;
    let owid = creator.create(payload).expect("sign the envelope");
    FodId::from_owid(owid)
        .expect("a 51Did")
        .as_base64()
        .expect("encode the 51Did")
}

/// The reply the live service gives to a key it cannot read, taken from a real
/// call made with the fake key above.
fn refusal_body(key: &str) -> String {
    format!(
        "{{ \"errors\":[\"'{key}' could not be read as a valid resource key. Check \
         that you copied the full key correctly, or create a new one at \
         https://configure.51degrees.com.\"]}}"
    )
}

/// Stands in for the network with one scripted answer.
struct Scripted {
    answer: Mutex<Result<DidHttpResponse, String>>,
}

impl Scripted {
    fn answering(status: u16, body: String) -> Arc<Self> {
        Arc::new(Scripted {
            answer: Mutex::new(Ok(DidHttpResponse { status, body })),
        })
    }

    fn failing(message: String) -> Arc<Self> {
        Arc::new(Scripted {
            answer: Mutex::new(Err(message)),
        })
    }
}

impl DidHttpClient for Scripted {
    fn send<'a>(
        &'a self,
        _request: &'a DidHttpRequest,
    ) -> LocalBoxFuture<'a, Result<DidHttpResponse, String>> {
        Box::pin(async move { self.answer.lock().unwrap().clone() })
    }
}

fn client_for(key: &str, transport: Arc<Scripted>) -> DidClient {
    DidClient::builder(key)
        .endpoint("https://cloud.example.test/api/v4/")
        .http_client(transport)
        .build()
        .expect("the client builds")
}

/// Run `call` on the current thread and give back its error as `Display` and
/// as `Debug`.
fn failure(client: DidClient, call: Call) -> (String, String) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("a current-thread runtime starts");
    let encoded = a_51did();
    let result = runtime.block_on(async move {
        match call {
            Call::Keys => client.public_keys().await.map(|_| ()),
            Call::Verify => client.verify_encoded(&encoded).await.map(|_| ()),
            Call::Redeem => client
                .redeem_encoded(&encoded, "sealed", None)
                .await
                .map(|_| ()),
        }
    });
    let Err(error) = result else {
        panic!("the transport was scripted to fail, so the call must fail");
    };
    (error.to_string(), format!("{error:?}"))
}

/// Which call the test makes. Without a licence key each one puts the
/// resource key somewhere different, being the route for the key and verify
/// calls and the form body for redeem.
enum Call {
    Keys,
    Verify,
    Redeem,
}

#[test]
fn a_key_fetch_refused_with_the_key_quoted_does_not_print_it() {
    let transport = Scripted::answering(400, refusal_body(NOT_A_KEY));
    let (shown, debugged) = failure(client_for(NOT_A_KEY, transport), Call::Keys);

    assert!(!shown.contains(NOT_A_KEY), "the key was displayed: {shown}");
    assert!(
        !debugged.contains(NOT_A_KEY),
        "the key was in the debug form, which is what unwrap prints: {debugged}"
    );
    assert!(shown.contains("400"), "the status was lost: {shown}");
    assert!(
        shown.contains("could not be read as a valid resource key"),
        "the service's reason was lost: {shown}"
    );
    assert!(
        shown.contains("key endpoint"),
        "the operation was lost: {shown}"
    );
}

#[test]
fn a_transport_failure_quoting_the_route_does_not_print_the_key() {
    let transport = Scripted::failing(format!(
        "failed to send request to 'https://cloud.example.test/api/v4/id/key/{NOT_A_KEY}': \
         connection refused"
    ));
    let (shown, debugged) = failure(client_for(NOT_A_KEY, transport), Call::Keys);

    assert!(!shown.contains(NOT_A_KEY), "the key was displayed: {shown}");
    assert!(
        !debugged.contains(NOT_A_KEY),
        "the key was debugged: {debugged}"
    );
    assert!(
        shown.contains("connection refused"),
        "the transport's reason was lost: {shown}"
    );
}

#[test]
fn a_verify_refusal_that_quotes_the_key_does_not_print_it() {
    let transport = Scripted::answering(400, refusal_body(NOT_A_KEY));
    let (shown, debugged) = failure(client_for(NOT_A_KEY, transport), Call::Verify);

    assert!(!shown.contains(NOT_A_KEY), "the key was displayed: {shown}");
    assert!(
        !debugged.contains(NOT_A_KEY),
        "the key was debugged: {debugged}"
    );
    assert!(
        shown.contains("could not be read as a valid resource key"),
        "the service's reason was lost: {shown}"
    );
}

#[test]
fn a_key_of_no_particular_shape_is_removed_by_value() {
    // The shape rules cannot see this one, so only the client knowing its own
    // credentials keeps it out of the error.
    let transport = Scripted::answering(400, refusal_body(KEY_OF_NO_PARTICULAR_SHAPE));
    let (shown, debugged) = failure(
        client_for(KEY_OF_NO_PARTICULAR_SHAPE, transport),
        Call::Verify,
    );

    assert!(
        !shown.contains(KEY_OF_NO_PARTICULAR_SHAPE),
        "the key was displayed: {shown}"
    );
    assert!(
        !debugged.contains(KEY_OF_NO_PARTICULAR_SHAPE),
        "the key was debugged: {debugged}"
    );
    assert!(
        shown.contains("could not be read as a valid resource key"),
        "the service's reason was lost: {shown}"
    );
}

#[test]
fn a_licence_key_the_service_repeats_back_is_removed_by_value() {
    let licence = "licence-value-that-looks-like-nothing";
    let transport = Scripted::answering(
        400,
        format!("{{\"errors\":[\"the licence '{licence}' is not valid for this resource\"]}}"),
    );
    let client = DidClient::builder(NOT_A_KEY)
        .license_key(licence)
        .endpoint("https://cloud.example.test/api/v4/")
        .http_client(transport)
        .build()
        .expect("the client builds");
    let (shown, debugged) = failure(client, Call::Redeem);

    assert!(
        !shown.contains(licence),
        "the licence was displayed: {shown}"
    );
    assert!(
        !debugged.contains(licence),
        "the licence was debugged: {debugged}"
    );
    assert!(
        shown.contains("is not valid for this resource"),
        "the service's reason was lost: {shown}"
    );
}

#[test]
fn a_key_fetch_on_a_licence_key_refused_with_it_quoted_does_not_print_it() {
    // With a licence key the key fetch sends it in a header, and a 401 is
    // how the service refuses a licence key it will not accept.
    let licence = "licence-value-that-looks-like-nothing";
    let transport = Scripted::answering(
        401,
        format!(r#"{{"errors":["the licence '{licence}' is not valid"]}}"#),
    );
    let client = DidClient::builder(NOT_A_KEY)
        .license_key(licence)
        .endpoint("https://cloud.example.test/api/v4/")
        .http_client(transport)
        .build()
        .expect("the client builds");
    let (shown, debugged) = failure(client, Call::Keys);

    assert!(
        !shown.contains(licence),
        "the licence was displayed: {shown}"
    );
    assert!(
        !debugged.contains(licence),
        "the licence was debugged: {debugged}"
    );
    assert!(shown.contains("401"), "the status was lost: {shown}");
    assert!(
        shown.contains("key endpoint"),
        "the operation was lost: {shown}"
    );
    assert!(
        shown.contains("is not valid"),
        "the service's reason was lost: {shown}"
    );
}

// The License Key, the sealed result and the transaction appear in no
// error and no log record, in whole or in part, as
// https://github.com/51Degrees/specifications/blob/main/pipeline-specification/features/human-confidence.md#what-a-package-never-exposes
// asks.

/// The three values, made up and of no particular shape.
const LICENCE: &str = "Lk9QxV2mTz7Rw4Pd";
const SEALED_RESULT: &str = "Sb3HnY8cJf6Ue1Ga";
const TRANSACTION: &str = "Tq5WoK0sXe2Ni7Bh";

/// Collects every log record.
struct Records(Mutex<Vec<String>>);

impl log::Log for Records {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &log::Record<'_>) {
        self.0
            .lock()
            .unwrap()
            .push(format!("{} {}", record.target(), record.args()));
    }

    fn flush(&self) {}
}

static RECORDS: Records = Records(Mutex::new(Vec::new()));

/// The log records so far, with the logger installed on the first call.
fn records() -> Vec<String> {
    if log::set_logger(&RECORDS).is_ok() {
        log::set_max_level(log::LevelFilter::Trace);
    }
    RECORDS.0.lock().unwrap().clone()
}

/// A stand-in cloud that answers `status` and repeats `sent` back, or, with
/// no status, a transport that fails quoting it.
fn echoing(status: Option<u16>, sent: &str) -> Arc<Scripted> {
    match status {
        Some(status @ (400 | 401)) => {
            Scripted::answering(status, format!(r#"{{"errors":["refused {sent}"]}}"#))
        }
        Some(status) => Scripted::answering(status, format!("refused {sent}")),
        None => Scripted::failing(format!("failed to send {sent}")),
    }
}

/// Every run of four characters of `value`, which covers its last four and
/// every longer part.
fn parts(value: &str) -> Vec<&str> {
    (0..=value.len() - 4)
        .map(|start| &value[start..start + 4])
        .collect()
}

fn assert_none_of_the_three(text: &str, case: &str) {
    for value in [LICENCE, SEALED_RESULT, TRANSACTION] {
        for part in parts(value) {
            assert!(
                !text.contains(part),
                "{case}: '{part}' of a value is in: {text}"
            );
        }
    }
}

#[test]
fn no_licence_key_sealed_result_or_transaction_reaches_an_error_or_a_log() {
    records();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("a current-thread runtime starts");
    let encoded = a_51did();
    // Each call's stand-in repeats back what that call sends: redeem sends
    // all three, and verify-detailed only the License Key.
    let redeem_sent =
        format!("license={LICENCE}&sealedResult={SEALED_RESULT}&transaction={TRANSACTION}");
    let verify_sent = format!("license={LICENCE}");
    for status in [Some(400), Some(401), Some(404), Some(500), None] {
        let case = status.map_or("a transport failure".to_owned(), |s| s.to_string());
        for (call, sent) in [("redeem", &redeem_sent), ("verify", &verify_sent)] {
            let client = DidClient::builder(KEY_OF_NO_PARTICULAR_SHAPE)
                .license_key(LICENCE)
                .endpoint("https://cloud.example.test/api/v4/")
                .http_client(echoing(status, sent))
                .build()
                .expect("the client builds");
            let result = if call == "redeem" {
                runtime
                    .block_on(client.redeem_encoded(&encoded, SEALED_RESULT, Some(TRANSACTION)))
                    .map(|_| ())
            } else {
                runtime
                    .block_on(client.verify_encoded_detailed(&encoded))
                    .map(|_| ())
            };
            let case = format!("{call} {case}");
            let Err(error) = result else {
                panic!("{case}: the stand-in refuses every call");
            };
            assert_none_of_the_three(&error.to_string(), &case);
            assert_none_of_the_three(&format!("{error:?}"), &case);
        }
    }
    for record in records() {
        assert_none_of_the_three(&record, "a log record");
    }
}

/// Each License Key a call sends is left out of its error, in any letter case.
#[test]
fn each_license_key_is_left_out_of_an_error() {
    let refused = |key: &str| (400, format!(r#"{{"errors":["Refused {key}."]}}"#));
    let failed = |key: &str| (500, format!("Refused {key}."));
    let bad_entry = |key: &str| {
        (
            200,
            format!(r#"[{{"startsAt":"Refused {key}.","publicKey":"a"}}]"#),
        )
    };
    for sent in ["FIRSTKEY1", "secondkey2", "FIRSTKEY1,SECONDKEY2"] {
        for ((status, body), call) in [
            (refused(sent), Call::Verify),
            (refused(sent), Call::Redeem),
            (failed(sent), Call::Verify),
            (failed(sent), Call::Redeem),
            (failed(sent), Call::Keys),
            (bad_entry(sent), Call::Keys),
        ] {
            let client = DidClient::builder(NOT_A_KEY)
                .license_key("FIRSTKEY1,SECONDKEY2")
                .endpoint("https://cloud.example.test/api/v4/")
                .http_client(Scripted::answering(status, body))
                .build()
                .expect("the client builds");
            let (shown, debugged) = failure(client, call);
            for text in [shown, debugged] {
                assert!(text.contains("Refused (hidden)."), "{text}");
                let text = text.to_lowercase();
                assert!(!text.contains("firstkey1") && !text.contains("secondkey2"));
            }
        }
    }
}

/// A License Key with symbols, made up.
const SYMBOLS: &str = "Lk9/QxV2+mTz7=Rw4Pd";

/// [`SYMBOLS`] as JSON can write it: an escaped symbol, an escaped letter,
/// two kinds of JSON escape, percent-encoded, and both kinds at once.
const WRITTEN: [&str; 5] = [
    r"Lk9/QxV2\u002BmTz7=Rw4Pd",
    r"\u004Ck9/QxV2+mTz7=Rw4P\u0064",
    r"Lk9\/QxV2\u002BmTz7=Rw4Pd",
    "Lk9%2fQxV2%2BmTz7%3dRw4Pd",
    r"Lk9%2fQxV2\u002BmTz7\u003dRw4Pd",
];

fn assert_no_part_of(text: &str, value: &str) {
    for part in parts(value) {
        assert!(!text.contains(part), "'{part}' of a value is in: {text}");
    }
}

/// Every call of the two clients that sends `license`, answered by
/// `transport`, as its error's two forms or everything its result shows.
fn shown_by_every_call(license: &str, transport: &Arc<Scripted>) -> Vec<String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("a current-thread runtime starts");
    let endpoint = "https://cloud.example.test/api/v4/";
    let client = DidClient::builder(NOT_A_KEY)
        .license_key(license)
        .endpoint(endpoint)
        .http_client(transport.clone())
        .build()
        .expect("the client builds");
    let human = HumanConfidenceClient::builder(license)
        .endpoint(endpoint)
        .http_client(transport.clone())
        .build()
        .expect("the client builds");
    let encoded = a_51did();
    let mut shown = vec![format!("{client:?} {human:?}")];
    runtime.block_on(async {
        match client.redeem_encoded(&encoded, "sealed", None).await {
            Ok(result) => shown.push(format!("{result:?} {}", result.body())),
            Err(error) => shown.push(format!("{error} {error:?}")),
        }
        match client.verify_encoded_detailed(&encoded).await {
            Ok(answer) => shown.push(format!("{answer:?} {}", answer.body())),
            Err(error) => shown.push(format!("{error} {error:?}")),
        }
        match human.redeem("sealed", None).await {
            Ok(result) => shown.push(format!("{result:?} {}", result.body())),
            Err(error) => shown.push(format!("{error} {error:?}")),
        }
        match client.public_keys().await {
            Ok(keys) => shown.push(format!("{keys:?}")),
            Err(error) => shown.push(format!("{error} {error:?}")),
        }
    });
    shown
}

/// The License Key is matched whichever of its characters are escaped, in a body
/// with an errors list and in one without.
#[test]
fn a_license_key_with_escaped_characters_is_left_out_of_an_error() {
    for written in WRITTEN {
        for status in [400, 401, 500] {
            for body in [
                format!(r#"{{"message":"Refused {written}."}}"#),
                format!(r#"{{"errors":["Refused {written}."]}}"#),
                format!("<p>Refused {written}.</p>"),
            ] {
                let transport = Scripted::answering(status, body);
                for text in shown_by_every_call(SYMBOLS, &transport).iter().skip(1) {
                    assert!(text.contains("Refused (hidden)."), "{text}");
                    assert_no_part_of(text, SYMBOLS);
                }
            }
        }
    }
}

/// The License Key is left out of each value, name, reason, and raw body of an
/// answer that worked.
#[test]
fn the_license_key_is_left_out_of_a_result() {
    for written in WRITTEN {
        for status in [200, 503] {
            let transport = Scripted::answering(
                status,
                format!(
                    r#"{{"valid":true,"status":"{written}","context":"{written}",
                        "factors":{{"{written}":"verified"}},
                        "humanConfidenceNullReason":"Not with {written}."}}"#
                ),
            );
            let shown = shown_by_every_call(SYMBOLS, &transport);
            assert!(shown[1].contains(r#""factors":{"(hidden)":"verified"}"#));
            for text in shown {
                assert_no_part_of(&text, SYMBOLS);
            }
        }
    }
}

/// A 400 that says the 51Did is not valid is an answer too.
#[test]
fn the_license_key_is_left_out_of_an_invalid_answer() {
    let transport = Scripted::answering(400, format!(r#"{{"valid":false,"a":"{}"}}"#, WRITTEN[1]));
    let shown = shown_by_every_call(SYMBOLS, &transport);
    assert!(
        shown[2].contains(r#"{"valid":false,"a":"(hidden)"}"#),
        "{}",
        shown[2]
    );
}

/// A License Key of digits alone, written as a number.
#[test]
fn a_license_key_written_as_a_number_is_hidden() {
    let key = "918273645546372819019";
    for (status, body) in [
        (
            200,
            format!(r#"{{"valid":true,"status":"success","account":{key}}}"#),
        ),
        (400, format!(r#"{{"errors":[{key},"refused"]}}"#)),
        (500, format!(r#"{{"account":{key}}}"#)),
    ] {
        let transport = Scripted::answering(status, body);
        for text in shown_by_every_call(key, &transport) {
            assert_no_part_of(&text, key);
        }
    }
}

/// The error of each client's redeem call that sends `sealed`, with
/// `transport` answering it.
fn redeem_errors(license: &str, transport: &Arc<Scripted>, sealed: &str) -> [String; 2] {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("a current-thread runtime starts");
    let endpoint = "https://cloud.example.test/api/v4/";
    let client = DidClient::builder(NOT_A_KEY)
        .license_key(license)
        .endpoint(endpoint)
        .http_client(transport.clone())
        .build()
        .expect("the client builds");
    let human = HumanConfidenceClient::builder(license)
        .endpoint(endpoint)
        .http_client(transport.clone())
        .build()
        .expect("the client builds");
    let redeemed = runtime.block_on(client.redeem_encoded(&a_51did(), sealed, None));
    let confirmed = runtime.block_on(human.redeem(sealed, None));
    [
        redeemed.expect_err("the call is refused").to_string(),
        confirmed.expect_err("the call is refused").to_string(),
    ]
}

/// The License Key alone is hidden for every sealed result that overlaps it.
#[test]
fn the_error_is_the_same_for_every_sealed_result_that_overlaps_the_license_key() {
    for (status, body) in [
        (
            400,
            format!(r#"{{"errors":["The key is {LICENCE} here"]}}"#),
        ),
        (500, format!(r#"{{"message":"The key is {LICENCE} here"}}"#)),
    ] {
        let transport = Scripted::answering(status, body);
        for count in 1..=LICENCE.len() {
            let letters = "z".repeat(count);
            for sealed in [
                format!("The key is {}", &LICENCE[..count]),
                format!("The key is {letters}"),
                format!("{} here", &LICENCE[LICENCE.len() - count..]),
                format!("{letters} here"),
            ] {
                for text in redeem_errors(LICENCE, &transport, &sealed) {
                    assert_no_part_of(&text, LICENCE);
                    assert!(text.contains("The key is (hidden) here"), "{text}");
                }
            }
        }
    }
}

/// What is written in place of the License Key is not searched for the
/// sealed result.
#[test]
fn a_sealed_result_that_is_a_piece_of_the_placeholder_is_not_found_in_it() {
    for transport in [
        Scripted::answering(400, format!(r#"{{"errors":["Refused {LICENCE}."]}}"#)),
        Scripted::answering(500, format!(r#"{{"message":"Refused {LICENCE}."}}"#)),
        Scripted::failing(format!("Refused {LICENCE}.")),
    ] {
        // The last two reach past what is written, and are not in the answer.
        for sealed in ["hidden", "(hidden)", "(hid", "dd", "n).", "d (hid"] {
            for text in redeem_errors(LICENCE, &transport, sealed) {
                assert_no_part_of(&text, LICENCE);
                assert!(text.contains("Refused (hidden)."), "{text}");
            }
        }
    }
}

/// A short sealed result is left out of the message, and changes nothing else of
/// the error.
#[test]
fn a_short_sealed_result_changes_only_the_message() {
    for (sealed, message) in [("5", "no route (hidden)0"), ("r", "no (hidden)oute 50")] {
        let transport = Scripted::failing(format!("no route 50 for {LICENCE}"));
        for text in redeem_errors(LICENCE, &transport, sealed) {
            let rest = if sealed == "r" { "fo(hidden)" } else { "for" };
            assert_eq!(text, format!("transport: {message} {rest} (hidden)"));
        }
        let transport = Scripted::answering(500, "busy".to_owned());
        for text in redeem_errors(LICENCE, &transport, sealed) {
            assert!(
                text.contains("redeem endpoint answered 500: busy"),
                "{text}"
            );
        }
    }
}

/// The message is the same whatever follows a masked key, for every sealed
/// result.
#[test]
fn a_masked_license_key_is_hidden_whatever_characters_follow_it() {
    for shown in ["w4Pd", "w4Pe", "zzzz"] {
        let transport = Scripted::failing(format!("no route for x************{shown}, sorry"));
        for sealed in ["w4Pd", "x************w4Pd", "none"] {
            for text in redeem_errors(LICENCE, &transport, sealed) {
                assert_eq!(text, "transport: no route for x(hidden), sorry");
            }
        }
    }
}

/// The key is left out of the error of a failed request in every form, one
/// already masked included.
#[test]
fn every_form_of_a_license_key_is_left_out_of_a_failed_request() {
    let masked = fodid_client::redact::mask(SYMBOLS);
    for written in WRITTEN.into_iter().chain([masked.as_str()]) {
        let transport = Scripted::failing(format!("no route for license={written}"));
        for text in shown_by_every_call(SYMBOLS, &transport).iter().skip(1) {
            assert!(text.contains("no route for license=(hidden)"), "{text}");
            assert_no_part_of(text, SYMBOLS);
        }
    }
    let transport = Scripted::failing("connection refused".to_owned());
    for text in shown_by_every_call(SYMBOLS, &transport).iter().skip(1) {
        assert!(text.starts_with("transport: connection refused"), "{text}");
    }
}

#[test]
fn the_debug_form_of_a_request_leaves_out_its_values() {
    let pair = |name: &str, value: &str| (name.to_owned(), value.to_owned());
    let request = DidHttpRequest {
        method: HttpMethod::Post,
        url: format!("https://cloud.example.test/api/v4/id/verify/{NOT_A_KEY}"),
        form: vec![
            pair("license", LICENCE),
            pair("sealedResult", SEALED_RESULT),
            pair("transaction", TRANSACTION),
            pair("51did", "the-51did"),
        ],
        user_agent: "agent".to_owned(),
        headers: vec![pair("X-51D-License-Key", LICENCE)],
    };
    for text in [format!("{request:?}"), format!("{request:#?}")] {
        assert_none_of_the_three(&text, "a request");
        assert!(!text.contains(NOT_A_KEY), "{text}");
        assert!(text.contains("the-51did") && text.contains("X-51D-License-Key"));
    }
}

#[test]
fn an_answer_without_the_license_key_keeps_every_byte() {
    let body = r#"{ "valid" : true, "status":"succe\u0073s", "n":1.50, "big":918273645546372819019,
        "path":"a\/b", "part":"Lk9/QxV2" }"#;
    let transport = Scripted::answering(200, body.to_owned());
    let shown = shown_by_every_call(SYMBOLS, &transport);
    for text in &shown[1..4] {
        assert!(text.ends_with(body), "{text}");
    }
}

// Catching the panic needs unwinding, which wasm32-wasip1 does not have,
// so there a panic aborts the test binary.
#[cfg(panic = "unwind")]
#[test]
fn the_panic_from_unwrapping_a_failed_call_carries_no_key() {
    // The client holds trait objects that carry no unwind-safety promise, so
    // it is built inside the closure rather than carried into it.
    let outcome = std::panic::catch_unwind(|| {
        let transport = Scripted::answering(400, refusal_body(NOT_A_KEY));
        let client = client_for(NOT_A_KEY, transport);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("a current-thread runtime starts");
        runtime
            .block_on(async move { client.public_keys().await })
            .expect("the signing keys are fetched")
    });
    let Err(panic) = outcome else {
        panic!("the fetch was scripted to fail, so expect must panic");
    };
    let message = panic
        .downcast_ref::<String>()
        .cloned()
        .unwrap_or_else(|| "the panic payload was not a string".to_owned());

    assert!(
        !message.contains(NOT_A_KEY),
        "the key reached the panic message: {message}"
    );
    assert!(
        message.contains("the signing keys are fetched"),
        "the test's own wording was lost: {message}"
    );
}
