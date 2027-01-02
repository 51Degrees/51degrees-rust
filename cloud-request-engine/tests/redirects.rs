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

//! No call to the cloud follows a redirect, through the built-in reqwest
//! transport, against local [`tiny_http`] servers. A redirect answer is a
//! failure whose error names the endpoint and the status code and shows no
//! credential, and the server it points to receives nothing.
#![cfg(feature = "reqwest-client")]

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;

use fiftyone_cloud_request_engine::{
    CloudEngineState, CloudRequestEngine, EvidenceKeyEntry, LicensedProducts,
};
use fiftyone_pipeline_core::{Evidence, FlowData, Pipeline};

// No run of four digits, as a port number in a message can hold one.
const RESOURCE_KEY: &str = "RK-test-fake-QRST";
const LICENSE_KEY: &str = "LK-test-fake-ABCD";

/// A server that counts every request it receives and answers each with an
/// empty JSON object. Returns its address and the count.
fn counting_server() -> (String, Arc<AtomicUsize>) {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let port = server.server_addr().to_ip().unwrap().port();
    let count = Arc::new(AtomicUsize::new(0));
    let counted = count.clone();
    thread::spawn(move || {
        for request in server.incoming_requests() {
            counted.fetch_add(1, Ordering::SeqCst);
            let _ = request.respond(tiny_http::Response::from_string("{}"));
        }
    });
    (format!("http://127.0.0.1:{port}/"), count)
}

/// A server that answers the routes containing `redirecting` with `status`
/// and a `Location` on `target`, the evidence keys with a list, and
/// anything else with an empty JSON object. Returns its base address.
fn redirecting_server(status: u16, redirecting: &'static str, target: String) -> String {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let port = server.server_addr().to_ip().unwrap().port();
    thread::spawn(move || {
        for request in server.incoming_requests() {
            let url = request.url().to_owned();
            let response = if url.contains(redirecting) {
                tiny_http::Response::from_string("")
                    .with_status_code(status)
                    .with_header(
                        tiny_http::Header::from_bytes(&b"Location"[..], target.as_bytes()).unwrap(),
                    )
            } else if url.contains("evidencekeys") {
                tiny_http::Response::from_string(r#"["header.user-agent"]"#)
            } else {
                tiny_http::Response::from_string(r#"{"Products":{}}"#)
            };
            let _ = request.respond(response);
        }
    });
    format!("http://127.0.0.1:{port}/api/v4/")
}

fn state() -> CloudEngineState {
    CloudEngineState {
        evidence_keys: vec![EvidenceKeyEntry {
            key: "header.user-agent".to_owned(),
            order: 0,
        }],
        accessible_properties: LicensedProducts::default(),
    }
}

/// Process one flow data through `engine`, with failures recorded rather
/// than returned.
fn process(engine: CloudRequestEngine) -> FlowData {
    let pipeline = Pipeline::builder()
        .add_element(Arc::new(engine))
        .suppress_process_exceptions(true)
        .build()
        .unwrap();
    let mut data = pipeline.create_flow_data_with(
        Evidence::builder()
            .add("header.user-agent", "Mozilla/5.0")
            .build(),
    );
    let _ = data.process();
    data
}

/// Every error recorded on `data`, as its debug form shows it.
fn errors(data: &FlowData) -> String {
    data.errors()
        .iter()
        .map(|error| format!("{error:?}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Fail where `text` holds any run of four characters of `secret`.
fn assert_no_part(text: &str, secret: &str) {
    let characters: Vec<char> = secret.chars().collect();
    for part in characters.windows(4) {
        let part: String = part.iter().collect();
        assert!(!text.contains(&part), "'{part}' of a secret is in: {text}");
    }
}

/// Assert the redirect failed with the endpoint and status in its error and
/// no credential, and that the server it pointed to received nothing.
fn assert_not_followed(data: &FlowData, endpoint: &str, status: u16, count: &AtomicUsize) {
    let errors = errors(data);
    assert!(errors.contains(endpoint), "the endpoint is named: {errors}");
    assert!(
        errors.contains(&format!("'{status}'")),
        "the status is named: {errors}"
    );
    for secret in [RESOURCE_KEY, LICENSE_KEY] {
        assert_no_part(&errors, secret);
    }
    assert_eq!(count.load(Ordering::SeqCst), 0, "the redirect was followed");
}

#[test]
fn the_json_call_does_not_follow_a_redirect() {
    for status in [301, 302, 303, 307, 308] {
        let (target, count) = counting_server();
        let base = redirecting_server(status, "/json", format!("{target}api/v4/json"));
        let engine = CloudRequestEngine::builder()
            .resource_key(RESOURCE_KEY)
            .license_key(LICENSE_KEY)
            .endpoint(base.clone())
            .set_state(state())
            .timeout_seconds(5)
            .build()
            .unwrap();
        let data = process(engine);
        assert_not_followed(&data, &format!("{base}json"), status, &count);
    }
}

#[test]
fn the_accessible_properties_call_does_not_follow_a_redirect() {
    for status in [302, 307] {
        let (target, count) = counting_server();
        let base = redirecting_server(
            status,
            "accessibleproperties",
            format!("{target}api/v4/accessibleproperties"),
        );
        // The call carries both keys in its address. Discovery fails, so the
        // build completes and the process call tries again and fails.
        let engine = CloudRequestEngine::builder()
            .resource_key(RESOURCE_KEY)
            .license_key(LICENSE_KEY)
            .endpoint(base.clone())
            .timeout_seconds(5)
            .build()
            .expect("a redirect at discovery does not stop the build");
        let data = process(engine);
        assert_not_followed(
            &data,
            &format!("{base}accessibleproperties"),
            status,
            &count,
        );
    }
}

#[test]
fn the_evidence_keys_call_does_not_follow_a_redirect() {
    for status in [302, 307] {
        let (target, count) = counting_server();
        let base = redirecting_server(
            status,
            "evidencekeys",
            format!("{target}api/v4/evidencekeys"),
        );
        let engine = CloudRequestEngine::builder()
            .resource_key(RESOURCE_KEY)
            .endpoint(base.clone())
            .timeout_seconds(5)
            .build()
            .expect("a redirect at discovery does not stop the build");
        let data = process(engine);
        assert_not_followed(&data, &format!("{base}evidencekeys"), status, &count);
    }
}
