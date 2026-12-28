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

//! A failing cloud request must never print the resource key.
//!
//! Two ways the key reaches an error are covered here. The address of the
//! accessible-properties request carries the key as a query parameter, and the
//! service repeats the key back inside its own message when it cannot read the
//! key. Both paths run through the builder, which is what every live test and
//! every example calls, and through the first process call, which retries a
//! failure that is not a 4xx. Both the `Display` and the `Debug` form are
//! checked because `unwrap` and `expect` print the `Debug` one.

use std::sync::{Arc, Mutex};

use fiftyone_cloud_request_engine::{
    AsyncCloudHttpClient, CloudHttpClient, CloudHttpRequest, CloudHttpResponse, CloudRequestEngine,
    HttpMethod, LocalBoxFuture,
};
use fiftyone_pipeline_core::{Error, Evidence, Pipeline};

/// The only key-shaped value written anywhere in this repository. It is not a
/// real resource key and the service refuses it.
const NOT_A_KEY: &str = "AQ-NOT-A-REAL-KEY-000000";

/// A key that does not have the shape of a 51Degrees resource key, used to
/// prove that the engine removes the value it holds and not just the shape.
const KEY_OF_NO_PARTICULAR_SHAPE: &str = "totally-ordinary-looking-value-1234";

/// The reply the live service gives to a key it cannot read, taken from a real
/// call made with the fake key above.
fn refusal_body(key: &str) -> String {
    format!(
        "{{ \"status\":\"400\", \"errors\": [\"'{key}' could not be read as a valid \
         resource key. Check that you copied the full key correctly, or create a new \
         one at https://configure.51degrees.com.\"] }}"
    )
}

/// A transport that answers the evidence-keys request and then fails the
/// accessible-properties one in whichever way the test asked for.
struct FailingProperties {
    failure: Mutex<Result<CloudHttpResponse, String>>,
}

impl FailingProperties {
    fn answering(failure: Result<CloudHttpResponse, String>) -> Arc<Self> {
        Arc::new(FailingProperties {
            failure: Mutex::new(failure),
        })
    }
}

impl CloudHttpClient for FailingProperties {
    fn send(&self, request: &CloudHttpRequest) -> Result<CloudHttpResponse, String> {
        if request.url.contains("evidencekeys") {
            return Ok(CloudHttpResponse {
                status: 200,
                body: r#"["header.user-agent"]"#.to_owned(),
                retry_after: None,
            });
        }
        self.failure.lock().unwrap().clone()
    }
}

/// Build an engine for `key` against a transport that fails the discovery
/// request, and return the error as `Display` and as `Debug`. A 4xx answer
/// fails the build. Any other failure is retried by the first process call,
/// so the error is the one that call records.
fn build_failure(key: &str, failure: Result<CloudHttpResponse, String>) -> (String, String) {
    let built = CloudRequestEngine::builder()
        .resource_key(key)
        .endpoint("https://cloud.example.test/api/v4/")
        .http_client(FailingProperties::answering(failure))
        .build();
    match built {
        Err(error) => (error.to_string(), format!("{error:?}")),
        Ok(engine) => first_process_failure(engine),
    }
}

/// Process one flow data through `engine` and return the one error it
/// records, as `Display` and as `Debug`.
fn first_process_failure(engine: CloudRequestEngine) -> (String, String) {
    let pipeline = Pipeline::builder()
        .add_element(Arc::new(engine))
        .suppress_process_exceptions(true)
        .build()
        .unwrap();
    let mut data =
        pipeline.create_flow_data_with(Evidence::builder().add("header.user-agent", "UA").build());
    data.process().unwrap();
    let errors = data.errors();
    assert_eq!(errors.len(), 1, "the first process call records one error");
    let error = &errors[0].source;
    (error.to_string(), format!("{error:?}"))
}

#[test]
fn a_service_refusal_that_quotes_the_key_does_not_print_it() {
    let failure = Ok(CloudHttpResponse {
        status: 400,
        body: refusal_body(NOT_A_KEY),
        retry_after: None,
    });
    let (shown, debugged) = build_failure(NOT_A_KEY, failure);

    assert!(!shown.contains(NOT_A_KEY), "the key was displayed: {shown}");
    assert!(
        !debugged.contains(NOT_A_KEY),
        "the key was in the debug form, which is what unwrap prints: {debugged}"
    );
    // The diagnosis has to survive, or the redaction has cost more than it saved.
    assert!(
        shown.contains("could not be read as a valid resource key"),
        "the service's reason was lost: {shown}"
    );
    assert!(shown.contains("status 400"), "the status was lost: {shown}");
}

#[test]
fn an_address_carrying_the_key_does_not_print_it() {
    // A transport failure, where the only thing quoting the key is the address
    // the engine built for the accessible-properties request.
    let failure = Err(format!(
        "failed to send request to 'https://cloud.example.test/api/v4/\
         accessibleproperties?resource={NOT_A_KEY}': connection refused"
    ));
    let (shown, debugged) = build_failure(NOT_A_KEY, failure);

    assert!(!shown.contains(NOT_A_KEY), "the key was displayed: {shown}");
    assert!(
        !debugged.contains(NOT_A_KEY),
        "the key was debugged: {debugged}"
    );
    assert!(
        shown.contains("connection refused"),
        "the transport's reason was lost: {shown}"
    );
    assert!(
        shown.contains("accessibleproperties"),
        "the failing operation was lost: {shown}"
    );
}

#[test]
fn a_key_quoted_in_each_of_several_errors_is_removed_from_every_one() {
    let failure = Ok(CloudHttpResponse {
        status: 400,
        body: format!(
            "{{ \"errors\": [\"'{KEY_OF_NO_PARTICULAR_SHAPE}' could not be read as a \
             valid resource key.\", \"'{KEY_OF_NO_PARTICULAR_SHAPE}' has expired.\"] }}"
        ),
        retry_after: None,
    });
    let (shown, debugged) = build_failure(KEY_OF_NO_PARTICULAR_SHAPE, failure);

    assert!(
        !shown.contains(KEY_OF_NO_PARTICULAR_SHAPE),
        "the key was displayed: {shown}"
    );
    assert!(
        !debugged.contains(KEY_OF_NO_PARTICULAR_SHAPE),
        "the key was debugged: {debugged}"
    );
    assert!(
        shown.contains("could not be read as a valid resource key")
            && shown.contains("has expired"),
        "a reason was lost: {shown}"
    );
}

#[test]
fn a_key_of_no_particular_shape_is_removed_by_value() {
    // The shape rules cannot see this one, so only the engine knowing its own
    // credentials keeps it out of the error.
    let failure = Ok(CloudHttpResponse {
        status: 400,
        body: refusal_body(KEY_OF_NO_PARTICULAR_SHAPE),
        retry_after: None,
    });
    let (shown, debugged) = build_failure(KEY_OF_NO_PARTICULAR_SHAPE, failure);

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
    let failure = Ok(CloudHttpResponse {
        status: 400,
        body: format!(
            "{{\"errors\":[\"the licence '{licence}' is not valid for this resource\"]}}"
        ),
        retry_after: None,
    });
    let built = CloudRequestEngine::builder()
        .resource_key(NOT_A_KEY)
        .license_key(licence)
        .endpoint("https://cloud.example.test/api/v4/")
        .http_client(FailingProperties::answering(failure))
        .build();
    let Err(error) = built else {
        panic!("the discovery fetch was scripted to fail, so the build must fail");
    };
    let shown = error.to_string();
    let debugged = format!("{error:?}");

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
fn the_panic_from_unwrapping_a_failed_build_carries_no_key() {
    // This is exactly what the live tests and the example binaries do.
    let failure = Ok(CloudHttpResponse {
        status: 400,
        body: refusal_body(NOT_A_KEY),
        retry_after: None,
    });
    let client = FailingProperties::answering(failure);
    let outcome = std::panic::catch_unwind(move || {
        CloudRequestEngine::builder()
            .resource_key(NOT_A_KEY)
            .endpoint("https://cloud.example.test/api/v4/")
            .http_client(client)
            .build()
            .expect("request engine builds")
    });
    let Err(panic) = outcome else {
        panic!("the build was scripted to fail, so expect must panic");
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
        message.contains("request engine builds"),
        "the test's own wording was lost: {message}"
    );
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

/// Fail where `text` holds any run of four characters of `value`.
fn assert_no_part_of(text: &str, value: &str) {
    for start in 0..=value.len() - 4 {
        let part = &value[start..start + 4];
        assert!(!text.contains(part), "'{part}' of a value is in: {text}");
    }
}

/// A cloud with an answer for each request, through either client.
#[derive(Clone)]
struct Cloud {
    evidence_keys: Result<CloudHttpResponse, String>,
    properties: Result<CloudHttpResponse, String>,
    data: Result<CloudHttpResponse, String>,
}

fn answer(status: u16, body: &str) -> Result<CloudHttpResponse, String> {
    Ok(CloudHttpResponse {
        status,
        body: body.to_owned(),
        retry_after: None,
    })
}

impl Cloud {
    /// One whose data request is answered with `data`.
    fn giving(data: Result<CloudHttpResponse, String>) -> Self {
        Cloud {
            evidence_keys: answer(200, r#"["header.user-agent"]"#),
            properties: answer(200, r#"{"Products":{}}"#),
            data,
        }
    }
}

impl CloudHttpClient for Cloud {
    fn send(&self, request: &CloudHttpRequest) -> Result<CloudHttpResponse, String> {
        if request.url.contains("evidencekeys") {
            self.evidence_keys.clone()
        } else if request.url.contains("accessibleproperties") {
            self.properties.clone()
        } else {
            self.data.clone()
        }
    }
}

/// [`Cloud`] as a client that is awaited.
struct Awaited(Cloud);

impl AsyncCloudHttpClient for Awaited {
    fn send<'a>(
        &'a self,
        request: &'a CloudHttpRequest,
    ) -> LocalBoxFuture<'a, Result<CloudHttpResponse, String>> {
        Box::pin(async move { CloudHttpClient::send(&self.0, request) })
    }
}

/// The value of a future that never waits.
fn finished<F: std::future::Future>(future: F) -> F::Output {
    let mut future = std::pin::pin!(future);
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    match future.as_mut().poll(&mut context) {
        std::task::Poll::Ready(output) => output,
        std::task::Poll::Pending => panic!("the client never waits"),
    }
}

/// The JSON and the errors, in both forms, of one request through each kind
/// of client, on an engine holding both keys.
fn processed(key: &str, cloud: &Cloud) -> Vec<(String, Vec<String>)> {
    [false, true]
        .into_iter()
        .map(|awaited| {
            let mut builder = CloudRequestEngine::builder()
                .resource_key(NOT_A_KEY)
                .license_key(key)
                .endpoint("https://cloud.example.test/api/v4/");
            let engine = Arc::new(
                if awaited {
                    let client = Arc::new(Awaited(cloud.clone()));
                    finished(builder.async_http_client(client).build_async())
                } else {
                    builder = builder.http_client(Arc::new(cloud.clone()));
                    builder.build()
                }
                .expect("the engine builds"),
            );
            let pipeline = Pipeline::builder()
                .add_element(engine.clone())
                .suppress_process_exceptions(true)
                .build()
                .unwrap();
            let mut data = pipeline
                .create_flow_data_with(Evidence::builder().add("header.user-agent", "UA").build());
            if awaited {
                finished(engine.fetch(&mut data));
            }
            data.process().unwrap();
            let json = data
                .get(CloudRequestEngine::DATA_KEY)
                .and_then(|cloud| cloud.json_response())
                .unwrap_or_default()
                .to_owned();
            let errors = data
                .errors()
                .iter()
                .map(|error| format!("{} {:?}", error.source, error.source))
                .collect();
            (json, errors)
        })
        .collect()
}

#[test]
fn a_license_key_with_escaped_characters_is_left_out_of_an_error() {
    for written in WRITTEN {
        for body in [
            format!(r#"{{"message":"Refused {written}."}}"#),
            format!(r#"{{"errors":["Refused {written}."]}}"#),
        ] {
            for (_, errors) in processed(SYMBOLS, &Cloud::giving(answer(500, &body))) {
                assert_eq!(errors.len(), 1, "{errors:?}");
                assert!(errors[0].contains("Refused (hidden)."), "{errors:?}");
                assert_no_part_of(&errors[0], SYMBOLS);
            }
        }
    }
}

/// The names, values, reasons and numbers of an answer that worked.
#[test]
fn the_license_key_is_left_out_of_an_answer() {
    for written in WRITTEN {
        let body = format!(
            r#"{{"device":{{"{written}":"Is {written}","a":null,"anullreason":"Not {written}."}}}}"#
        );
        for (json, errors) in processed(SYMBOLS, &Cloud::giving(answer(200, &body))) {
            assert!(errors.is_empty(), "{errors:?}");
            assert_eq!(
                json,
                r#"{"device":{"(hidden)":"Is (hidden)","a":null,"anullreason":"Not (hidden)."}}"#
            );
        }
    }
}

/// A License Key of digits alone, written as a number or as a Retry-After
/// header.
#[test]
fn a_license_key_written_as_a_number_is_hidden() {
    let key = "918273645546372819019";
    let body = format!(r#"{{"device":{{"id":{key},"width":1.50}}}}"#);
    for (json, _) in processed(key, &Cloud::giving(answer(200, &body))) {
        assert_eq!(json, r#"{"device":{"id":"(hidden)","width":1.50}}"#);
    }
    for status in [200, 400, 500] {
        let body = format!(r#"{{"errors":[{key},"refused",1.50]}}"#);
        for (_, errors) in processed(key, &Cloud::giving(answer(status, &body))) {
            assert!(errors[0].contains("(hidden); refused; 1.50"), "{errors:?}");
            assert_no_part_of(&errors[0], key);
        }
    }
    let short = "9182736455";
    let refused = Ok(CloudHttpResponse {
        status: 429,
        body: r#"{"errors":["busy"]}"#.to_owned(),
        retry_after: Some(short.to_owned()),
    });
    for (_, errors) in processed(short, &Cloud::giving(refused)) {
        assert!(errors[0].contains("busy"), "{errors:?}");
        assert_no_part_of(&errors[0], short);
    }
}

/// The key is left out of the error of a failed request in every form, one that
/// [`redact`](fiftyone_pipeline_core::redact::redact) has masked included.
#[test]
fn every_form_of_a_license_key_is_left_out_of_a_failed_request() {
    let address = "https://a.test/b?license=Lk9%2FQxV2%2BmTz7%3DRw4Pd";
    let masked = fiftyone_pipeline_core::redact::redact(address).into_owned();
    assert!(masked.ends_with("*w4Pd"), "{masked}");
    let addresses = WRITTEN.map(|written| format!("https://a.test/b?license={written}"));
    for text in addresses.into_iter().chain([masked]) {
        let failed = Err(format!("no route to '{text}'"));
        for (_, errors) in processed(SYMBOLS, &Cloud::giving(failed.clone())) {
            assert!(
                errors[0].contains("no route to 'https://a.test/b?license=(hidden)'"),
                "{errors:?}"
            );
            assert_no_part_of(&errors[0], SYMBOLS);
        }
        // The first process call makes the discovery request again.
        let cloud = Cloud {
            properties: failed,
            ..Cloud::giving(answer(200, r#"{"device":{}}"#))
        };
        for (_, errors) in processed(SYMBOLS, &cloud) {
            assert!(
                errors[0].contains("no route to 'https://a.test/b?license=(hidden)'"),
                "{errors:?}"
            );
            assert_no_part_of(&errors[0], SYMBOLS);
        }
    }
}

#[test]
fn the_license_key_is_left_out_of_the_properties_and_evidence_keys() {
    for written in WRITTEN {
        let mut cloud = Cloud::giving(answer(200, "{}"));
        cloud.evidence_keys = answer(200, &format!(r#"["header.user-agent","query.{written}"]"#));
        cloud.properties = answer(
            200,
            &format!(
                r#"{{"Products":{{"{written}":{{"DataTier":"{written}","Properties":[
                    {{"Name":"{written}","Type":"String","Category":"{written}"}}]}}}}}}"#
            ),
        );
        let engine = CloudRequestEngine::builder()
            .resource_key(NOT_A_KEY)
            .license_key(SYMBOLS)
            .endpoint("https://cloud.example.test/api/v4/")
            .http_client(Arc::new(cloud))
            .build()
            .expect("the engine builds");
        let shown = format!(
            "{:?} {:?}",
            engine.public_properties().unwrap(),
            engine.accepted_evidence_keys().unwrap()
        );
        assert!(shown.contains("(hidden)"), "{shown}");
        // Evidence keys are kept in lower case.
        assert_no_part_of(&shown.to_lowercase(), &SYMBOLS.to_lowercase());
    }
}

#[test]
fn the_debug_form_of_a_request_leaves_out_its_values() {
    let form = [
        ("license", SYMBOLS),
        ("humanconfidence", "Sb3HnY8cJf6Ue1Ga"),
        ("transaction", "Tq5WoK0sXe2Ni7Bh"),
        ("user-agent", "UA"),
    ];
    let request = CloudHttpRequest {
        method: HttpMethod::Post,
        url: format!("https://cloud.example.test/api/v4/json?license={SYMBOLS}"),
        form: form
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .to_vec(),
        origin: None,
    };
    let shown = format!("{request:?}");
    for (_, value) in &form[..3] {
        assert_no_part_of(&shown, value);
    }
    assert!(shown.contains(r#"("user-agent", "UA")"#), "{shown}");
}

#[test]
fn an_answer_without_the_license_key_keeps_every_byte() {
    let body = r#"{ "device" : {"n":1.50, "big":918273645546372819019, "l":"\u0053",
        "path":"a\/b", "part":"Lk9/QxV2"} }"#;
    for (json, _) in processed(SYMBOLS, &Cloud::giving(answer(200, body))) {
        assert_eq!(json, body);
    }
}

/// The status, the `Retry-After` value, and the message of the error of a
/// request that sends each of `sealed` as its sealed result, on an engine
/// holding `key`, where `data` answers it.
fn errors_for_sealed(
    key: &str,
    data: Result<CloudHttpResponse, String>,
    sealed: &[String],
) -> Vec<(u16, Option<u64>, String)> {
    let engine = CloudRequestEngine::builder()
        .resource_key(NOT_A_KEY)
        .license_key(key)
        .endpoint("https://cloud.example.test/api/v4/")
        .http_client(Arc::new(Cloud::giving(data)))
        .build()
        .expect("the engine builds");
    let pipeline = Pipeline::builder()
        .add_element(Arc::new(engine))
        .suppress_process_exceptions(true)
        .build()
        .unwrap();
    sealed
        .iter()
        .map(|sealed| {
            let evidence = Evidence::builder()
                .add("query.humanconfidence", sealed.as_str())
                .build();
            let mut data = pipeline.create_flow_data_with(evidence);
            data.process().unwrap();
            match &data.errors()[0].source {
                Error::CloudRequest {
                    status_code,
                    retry_after_seconds,
                    message,
                } => (*status_code, *retry_after_seconds, message.clone()),
                other => panic!("not a cloud request error: {other:?}"),
            }
        })
        .collect()
}

/// The License Key alone is hidden for every sealed result that overlaps it,
/// with the key as it is and with one of its characters escaped.
#[test]
fn the_error_is_the_same_for_every_sealed_result_that_overlaps_the_license_key() {
    let key = "Lk9+xV2mTz7Rw4Pd";
    let mut overlapping = Vec::new();
    for count in 1..=key.len() {
        let letters = "z".repeat(count);
        let (first, last) = (&key[..count], &key[key.len() - count..]);
        overlapping.extend([first, &letters].map(|part| format!("The key is {part}")));
        overlapping.extend([last, &letters].map(|part| format!("{part} here")));
    }
    // One that is JSON's own syntax does not lose the cloud's reason.
    overlapping.push("\"".to_owned());
    for written in [key, r"Lk9\u002BxV2mTz7Rw4Pd"] {
        for body in [
            format!(r#"{{"errors":["The key is {written} here"]}}"#),
            format!(r#"{{"message":"The key is {written} here"}}"#),
        ] {
            for (_, _, shown) in errors_for_sealed(key, answer(400, &body), &overlapping) {
                assert_no_part_of(&shown, key);
                assert!(shown.contains("The key is (hidden) here"), "{shown}");
            }
        }
    }
}

/// What is written in place of the License Key is not searched for the
/// sealed result.
#[test]
fn a_sealed_result_that_is_a_piece_of_the_placeholder_is_not_found_in_it() {
    // The last two reach past what is written, and are not in the answer.
    let sealed = ["hidden", "(hidden)", "(hid", "dd", "n).", "d (hid"].map(str::to_owned);
    for data in [
        answer(400, &format!(r#"{{"errors":["Refused {SYMBOLS}."]}}"#)),
        answer(500, &format!(r#"{{"message":"Refused {SYMBOLS}."}}"#)),
        Err(format!("Refused {SYMBOLS}.")),
    ] {
        for (_, _, shown) in errors_for_sealed(SYMBOLS, data, &sealed) {
            assert_no_part_of(&shown, SYMBOLS);
            assert!(shown.contains("Refused (hidden)."), "{shown}");
        }
    }
}

/// A short sealed result is left out of the message, and changes nothing else of
/// the error.
#[test]
fn a_short_sealed_result_changes_only_the_message() {
    let sealed = ["6", "5", "0", "60", "e"].map(str::to_owned);
    let failed = Ok(CloudHttpResponse {
        status: 500,
        body: r#"{"message":"busy"}"#.to_owned(),
        retry_after: Some("60".to_owned()),
    });
    for (status, retry_after, shown) in errors_for_sealed(SYMBOLS, failed, &sealed) {
        assert_eq!((status, retry_after), (500, Some(60)));
        assert!(shown.contains("status code '500' with content"), "{shown}");
        assert!(shown.contains("busy"), "{shown}");
    }
    let text = format!("no route 60 for {SYMBOLS}");
    let messages: Vec<String> = errors_for_sealed(SYMBOLS, Err(text), &sealed)
        .into_iter()
        .map(|(status, retry_after, message)| {
            assert_eq!((status, retry_after), (0, None));
            message
        })
        .collect();
    assert_eq!(
        messages,
        [
            "no route (hidden)0 for (hidden)",
            "no route 60 for (hidden)",
            "no route 6(hidden) for (hidden)",
            "no route (hidden) for (hidden)",
            "no rout(hidden) 60 for (hidden)",
        ]
    );
}

/// An answer with a list of errors and a list of warnings.
#[test]
fn the_license_key_is_left_out_of_every_error_in_a_list() {
    let refused = [r#""Refused SECRET+KEY""#; 100].join(",");
    let body = format!(r#"{{"device":{{}},"warnings":[{refused}],"errors":[{refused}]}}"#);
    let sealed = ["a+".repeat(2_500)];
    for (_, _, shown) in errors_for_sealed("SECRET+KEY", answer(200, &body), &sealed) {
        assert!(shown.ends_with(&["Refused (hidden)"; 100].join("; ")));
    }
}

/// A License Key setting with two keys, one of which is in each string.
#[test]
fn the_license_key_is_left_out_of_every_string_in_a_list() {
    let body = |text: &str| {
        let strings = vec![format!("\"{text}\""); 100].join(",");
        format!(r#"{{"device":{{"a":[{strings}]}}}}"#)
    };
    let setting = format!("SECRET+KEY,{}", "a".repeat(1_000));
    let cloud = Cloud::giving(answer(200, &body("Is SECRET+KEY")));
    for (json, errors) in processed(&setting, &cloud) {
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(json, body("Is (hidden)"));
    }
}

/// The message is the same whatever follows a masked key, for every sealed
/// result.
#[test]
fn a_masked_license_key_is_hidden_whatever_characters_follow_it() {
    let sealed = ["w4Pd", "x************w4Pd", "none"].map(str::to_owned);
    for shown in ["w4Pd", "w4Pe", "zzzz"] {
        let text = format!("no route for x************{shown}, sorry");
        for data in [
            Err(text.clone()),
            answer(400, &format!(r#"{{"errors":["{text}"]}}"#)),
        ] {
            for (_, _, shown) in errors_for_sealed(SYMBOLS, data, &sealed) {
                assert_eq!(shown, "no route for x(hidden), sorry");
            }
        }
    }
}
