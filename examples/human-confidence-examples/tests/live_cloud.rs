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

//! Tests for the Human Confidence web demo against the cloud service. They
//! are ignored, run with `cargo test -p human-confidence-examples --
//! --ignored`, and check nothing when their key or cloud is not set.
//!
//! The production cloud does not serve `HumanConfidenceSource` yet, and
//! answers a passive call with the level `Unknown`. So the tests of the
//! source and of the sealed result ask the staging cloud that
//! `CLOUD_STAGING_ENDPOINT` names, with the Bespoke key in
//! `RESOURCE_KEY_BESPOKE_STAGING`, which the staging cloud resolves. Only CI
//! sets those two names. A key outside the Bespoke product, in
//! `_51DEGREES_RESOURCE_KEY_BASIC`, gets no source there. The tests of
//! `HumanConfidenceSource` name the properties in the request, so the answer
//! carries them whatever the key's own property list holds.
//!
//! The tests of a call through a server present the License Key in
//! `_51DEGREES_LICENSE_KEY` to the staging cloud, through the cloud request
//! engine, and request HumanConfidence. They skip when either name is not
//! set.
//!
//! The test that the key includes `HumanConfidence` asks the cloud
//! `_51DEGREES_CLOUD_ENDPOINT` names, or the default when it is unset, with
//! the key that carries every property, in `_51DEGREES_RESOURCE_KEY_BESPOKE`.

use std::net::SocketAddr;

use std::sync::Arc;
use std::time::Duration;

use fiftyone_cloud_request_engine::CloudRequestEngine;
use fiftyone_pipeline_core::{Evidence, Pipeline};
use human_confidence_examples::{
    api_from, app, has_human_confidence, is_level, transport, Settings,
};

/// The staging cloud's API base, a name only CI sets.
const STAGING_ENDPOINT_ENV_VAR: &str = "CLOUD_STAGING_ENDPOINT";

/// A Bespoke Resource Key the staging cloud resolves, a name only CI sets.
const STAGING_RESOURCE_KEY_ENV_VAR: &str = "RESOURCE_KEY_BESPOKE_STAGING";

/// The Resource Key that carries every property.
fn resource_key() -> Option<String> {
    examples_shared::live_test_resource_key()
}

fn api() -> String {
    api_from(examples_shared::cloud_endpoint_from_env().as_deref())
}

/// The value of `name`, trimmed, or `None` when it is unset or blank.
fn non_blank_env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

/// The staging cloud's API base, ending in one slash, or `None` when
/// `CLOUD_STAGING_ENDPOINT` is unset. There is no default address.
fn staging_api() -> Option<String> {
    non_blank_env(STAGING_ENDPOINT_ENV_VAR).map(|value| api_from(Some(&value)))
}

const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36";

/// The properties the direct passive call names, so the answer carries both
/// whatever the key's own property list holds.
const VALUES: &str = "derived.humanconfidence,derived.humanconfidencesource";

/// The passive call the demo makes, a browser's User-Agent posted to the
/// key's JSON path, naming the two properties. Returns the answer's derived
/// object. The key is taken out of any message.
async fn passive_naming_the_properties(api: &str, resource_key: &str) -> serde_json::Value {
    let redact = |text: String| text.replace(resource_key, "<key>");
    let response = reqwest::Client::new()
        .post(format!("{api}{resource_key}.json"))
        .form(&[("user-agent", USER_AGENT), ("values", VALUES)])
        .send()
        .await
        .unwrap_or_else(|e| panic!("the passive call failed: {}", redact(e.to_string())));
    let status = response.status();
    let body = redact(response.text().await.unwrap_or_default());
    assert_eq!(status, 200, "the passive call failed: {body}");
    let answer: serde_json::Value = serde_json::from_str(&body).expect("the answer is JSON");
    answer["derived"].clone()
}

#[tokio::test]
#[ignore = "requires the staging cloud (set CLOUD_STAGING_ENDPOINT and RESOURCE_KEY_BESPOKE_STAGING)"]
async fn the_bespoke_key_gets_a_sealed_result() {
    let Some(api) = staging_api() else {
        eprintln!("skipping: {STAGING_ENDPOINT_ENV_VAR} is not set");
        return;
    };
    let Some(resource_key) = non_blank_env(STAGING_RESOURCE_KEY_ENV_VAR) else {
        eprintln!("skipping: {STAGING_RESOURCE_KEY_ENV_VAR} is not set");
        return;
    };
    // A call that presents a Resource Key comes the browser's route, so
    // HumanConfidence is a sealed result, never a level. The route decides
    // the sealing, never the source, so a source given beside it is
    // Passive or Active. Only the derived member is printed, never the key.
    let derived = passive_naming_the_properties(&api, &resource_key).await;
    let value = derived["humanconfidence"].as_str().unwrap_or_default();
    assert!(
        !value.trim().is_empty() && !is_level(value),
        "a Resource Key call gets a sealed result, got {derived}"
    );
    if let Some(source) = derived["humanconfidencesource"].as_str() {
        assert!(
            ["Passive", "Active"].contains(&source),
            "a source given with a sealed result is Passive or Active, got {derived}"
        );
    }
}

#[tokio::test]
#[ignore = "requires the staging cloud (set CLOUD_STAGING_ENDPOINT and _51DEGREES_RESOURCE_KEY_BASIC)"]
async fn a_key_outside_bespoke_gets_no_source() {
    let Some(api) = staging_api() else {
        eprintln!("skipping: {STAGING_ENDPOINT_ENV_VAR} is not set");
        return;
    };
    let Some(resource_key) = examples_shared::live_test_basic_resource_key() else {
        eprintln!("skipping: _51DEGREES_RESOURCE_KEY_BASIC is not set");
        return;
    };
    let derived = passive_naming_the_properties(&api, &resource_key).await;
    // A cloud that serves the source answers it for this key as null, with
    // the reason. A cloud that does not serve it leaves it out.
    assert!(
        derived
            .get("humanconfidencesource")
            .is_some_and(serde_json::Value::is_null),
        "a key outside Bespoke gets the source as null, got {derived}"
    );
    assert!(
        derived["humanconfidencesourcenullreason"].is_string(),
        "the answer says why the source is null, got {derived}"
    );
}

#[tokio::test]
#[ignore = "requires a live cloud resource key (set _51DEGREES_RESOURCE_KEY_BESPOKE)"]
async fn the_key_carries_human_confidence() {
    let Some(resource_key) = resource_key() else {
        eprintln!("skipping: _51DEGREES_RESOURCE_KEY_BESPOKE is not set");
        return;
    };
    let found = has_human_confidence(&api(), &resource_key)
        .await
        .expect("accessibleproperties answers");
    assert!(found, "the Resource Key does not include HumanConfidence");
}

#[tokio::test]
#[ignore = "requires the staging cloud (set CLOUD_STAGING_ENDPOINT and RESOURCE_KEY_BESPOKE_STAGING)"]
async fn the_demos_passive_call_shows_a_sealed_result_as_no_level() {
    let Some(api) = staging_api() else {
        eprintln!("skipping: {STAGING_ENDPOINT_ENV_VAR} is not set");
        return;
    };
    let Some(resource_key) = non_blank_env(STAGING_RESOURCE_KEY_ENV_VAR) else {
        eprintln!("skipping: {STAGING_RESOURCE_KEY_ENV_VAR} is not set");
        return;
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let router = app(Settings {
        resource_key,
        license_key: None,
        api,
        human_confidence: true,
    });
    tokio::spawn(async move {
        axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap();
    });

    let answer: serde_json::Value = reqwest::Client::new()
        .get(format!("http://{address}/passive"))
        .header("User-Agent", USER_AGENT)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(answer.get("error").is_none(), "the passive call failed");
    // The demo's own call presents the Resource Key, so the cloud gives a
    // sealed result, which the demo reports as sealed and never as a level.
    // A source the cloud gives beside it is passed on as it is.
    assert_eq!(answer["sealed"], true, "{answer}");
    assert!(answer["humanConfidence"].is_null(), "{answer}");
    if let Some(source) = answer["source"].as_str() {
        assert!(["Passive", "Active"].contains(&source), "{answer}");
    }
}

/// A JA4 fingerprint of the form a TLS terminator reports for a visitor.
const VISITOR_JA4: &str = "t13d1516h2_8daaf6152771_02713d6af862";

/// An HTTP/2 fingerprint of a visitor, being its SETTINGS, WINDOW_UPDATE,
/// PRIORITY and pseudo-header order, separated by `|`.
const VISITOR_H2: &str = "1:65536;2:0;4:6291456;6:262144|15663105|0|m,a,s,p";

/// A public address for the visitor, which the cloud can look up.
const VISITOR_IP: &str = "8.8.8.8";

/// The `derived` member of the staging cloud's answer to a server's call,
/// made by the cloud request engine, that presents the License Key and
/// requests HumanConfidence. The visitor's `ja4`, `h2` and `client-ip` go
/// as query evidence where `fingerprints` is set, and the engine sends each
/// under that name. `None` where the staging cloud or the License Key is
/// not set.
async fn server_call(fingerprints: bool) -> Option<serde_json::Value> {
    let Some(api) = staging_api() else {
        eprintln!("skipping: {STAGING_ENDPOINT_ENV_VAR} is not set");
        return None;
    };
    let Some(license_key) = examples_shared::license_key_from_env() else {
        eprintln!(
            "skipping: {} is not set",
            examples_shared::LICENSE_KEY_ENV_VAR
        );
        return None;
    };
    let engine = Arc::new(
        CloudRequestEngine::builder()
            .license_key(license_key)
            .values(["derived.HumanConfidence", "derived.HumanConfidenceSource"])
            .endpoint(api)
            .timeout(Duration::from_secs(10))
            .async_http_client(transport())
            .build_async()
            .await
            .expect("an engine authenticating on a License Key alone builds"),
    );
    let pipeline = Pipeline::builder()
        .add_element(engine.clone())
        .build()
        .unwrap();
    let mut evidence = Evidence::builder().add("header.user-agent", USER_AGENT);
    if fingerprints {
        evidence = evidence
            .add("query.ja4", VISITOR_JA4)
            .add("query.h2", VISITOR_H2)
            .add("query.client-ip", VISITOR_IP);
    }
    let mut data = pipeline.create_flow_data_with(evidence.build());
    engine.fetch(&mut data).await;
    data.process().expect("the live request succeeds");
    let cloud = data.get(CloudRequestEngine::DATA_KEY).unwrap();
    let json = cloud.json_response().expect("a JSON response");
    let body: serde_json::Value = serde_json::from_str(json).unwrap();
    Some(body["derived"].clone())
}

/// A server's call that presents a License Key valid for Human Confidence,
/// requests HumanConfidence and supplies the visitor's `ja4`, `h2` and
/// `client-ip` gets the Value in the clear, with the source `Passive`.
#[tokio::test]
#[ignore = "requires the staging cloud and a License Key (set CLOUD_STAGING_ENDPOINT and _51DEGREES_LICENSE_KEY)"]
async fn a_servers_call_with_the_three_fingerprints_gets_the_value_in_the_clear() {
    let Some(derived) = server_call(true).await else {
        return;
    };
    let value = derived["humanconfidence"].as_str().unwrap_or_default();
    assert!(
        ["High", "Medium", "Low"].contains(&value),
        "a call through a server gets the Value in the clear, got {derived}"
    );
    assert_eq!(
        derived["humanconfidencesource"], "Passive",
        "the Value is worked out from the three fingerprints, got {derived}"
    );
}

/// The same call without `ja4`, `h2` and `client-ip` gets no Value, with the
/// cloud's message that says why.
#[tokio::test]
#[ignore = "requires the staging cloud and a License Key (set CLOUD_STAGING_ENDPOINT and _51DEGREES_LICENSE_KEY)"]
async fn a_servers_call_without_the_three_fingerprints_gets_no_value() {
    let Some(derived) = server_call(false).await else {
        return;
    };
    assert!(
        derived
            .get("humanconfidence")
            .is_none_or(serde_json::Value::is_null),
        "without the fingerprints there is no Value, got {derived}"
    );
    assert!(
        derived["humanconfidencenullreason"]
            .as_str()
            .is_some_and(|reason| !reason.trim().is_empty()),
        "the answer says why there is no Value, got {derived}"
    );
}
