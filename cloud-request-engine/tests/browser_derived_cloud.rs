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

//! Tests of the `browserderived` Properties as Element Data, read through
//! the [`BrowserDerivedCloudEngine`] with an in-process client. An engine
//! that relies on a particular name cannot pass, because every name here is
//! made up.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use fiftyone_cloud_request_engine::{
    BrowserDerivedCloudEngine, Cache, CloudEngineState, CloudHttpClient, CloudHttpRequest,
    CloudHttpResponse, CloudRequestEngine, EvidenceKeyEntry, LicensedProducts, PutCache,
    BROWSER_DERIVED_DATA_KEY,
};
use fiftyone_pipeline_core::{
    ElementData, Evidence, FlowData, FlowElement, Pipeline, PropertyValue, PropertyValueType,
};

const ENDPOINT: &str = "https://cloud.example.test/api/v4/";
const RESOURCE_KEY: &str = "test-resource-key";

/// Two made-up browser tests, a made-up Property that is not a test, and
/// the response that holds all three.
const FIRST: &str = "Q7Hx2bJavaScript";
const SECOND: &str = "K2Mz9P";
const LABEL: &str = "W4tLabel";
const RESPONSE: &str = r#"{"browserderived":{
    "q7hx2bjavascript":"window.q7=1;",
    "k2mz9p":"window.k2=1;",
    "w4tlabel":"plain text"
}}"#;

/// Client that gives a scripted answer to the json call.
struct Cloud(Result<String, String>);

impl CloudHttpClient for Cloud {
    fn send(&self, _: &CloudHttpRequest) -> Result<CloudHttpResponse, String> {
        self.0.clone().map(|body| CloudHttpResponse {
            status: 200,
            body,
            retry_after: None,
        })
    }
}

/// Accessible Properties for a resource key. Its `browserderived` product
/// lists each name with its type.
fn state(properties: &[(&str, &str)]) -> CloudEngineState {
    let properties: Vec<String> = properties
        .iter()
        .map(|(name, value_type)| format!(r#"{{"Name":"{name}","Type":"{value_type}"}}"#))
        .collect();
    CloudEngineState {
        evidence_keys: vec![EvidenceKeyEntry {
            key: "header.user-agent".to_owned(),
            order: 0,
        }],
        accessible_properties: LicensedProducts::parse(&format!(
            r#"{{"Products":{{"browserderived":{{"Properties":[{}]}}}}}}"#,
            properties.join(",")
        ))
        .unwrap(),
    }
}

/// Accessible Properties where the two browser tests have the JavaScript
/// type and the label is text.
fn typed() -> CloudEngineState {
    state(&[
        (FIRST, "JavaScript"),
        (SECOND, "JavaScript"),
        (LABEL, "String"),
    ])
}

fn request_engine(body: Result<&str, &str>, state: CloudEngineState) -> Arc<CloudRequestEngine> {
    Arc::new(
        CloudRequestEngine::builder()
            .resource_key(RESOURCE_KEY)
            .endpoint(ENDPOINT)
            .http_client(Arc::new(Cloud(
                body.map(str::to_owned).map_err(str::to_owned),
            )))
            .set_state(state)
            .build()
            .unwrap(),
    )
}

fn engine(request_engine: &Arc<CloudRequestEngine>) -> Arc<BrowserDerivedCloudEngine> {
    Arc::new(
        BrowserDerivedCloudEngine::builder()
            .cloud_request_engine(request_engine.clone())
            .build()
            .unwrap(),
    )
}

fn process(request_engine: &Arc<CloudRequestEngine>) -> FlowData {
    let pipeline = Pipeline::builder()
        .add_element(request_engine.clone())
        .add_element(engine(request_engine))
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

#[test]
fn each_property_the_metadata_types_javascript_holds_a_javascript_value() {
    let data = process(&request_engine(Ok(RESPONSE), typed()));
    let values = data.get(BROWSER_DERIVED_DATA_KEY).expect("the data");
    assert_eq!(
        values.get(FIRST).ok(),
        Some(PropertyValue::JavaScript("window.q7=1;".to_owned()))
    );
    assert_eq!(
        values.get(SECOND).ok(),
        Some(PropertyValue::JavaScript("window.k2=1;".to_owned()))
    );
    assert_eq!(
        values.get(LABEL).ok(),
        Some(PropertyValue::String("plain text".to_owned()))
    );
    assert!(data.errors().is_empty(), "{:?}", data.errors());
}

#[test]
fn the_engine_lists_each_property_with_the_type_the_metadata_gives() {
    let engine = engine(&request_engine(Ok(RESPONSE), typed()));
    let types: Vec<(&str, PropertyValueType)> = engine
        .properties()
        .iter()
        .map(|property| (property.name.as_str(), property.value_type))
        .collect();
    assert_eq!(
        types,
        [
            (FIRST, PropertyValueType::JavaScript),
            (SECOND, PropertyValueType::JavaScript),
            (LABEL, PropertyValueType::String),
        ]
    );
    assert!(engine
        .properties()
        .iter()
        .all(|property| property.element_data_key == "browserderived"));
}

#[test]
fn a_property_the_metadata_does_not_list_is_typed_from_its_value() {
    let data = process(&request_engine(
        Ok(RESPONSE),
        state(&[(FIRST, "JavaScript")]),
    ));
    let values = data.get(BROWSER_DERIVED_DATA_KEY).expect("the data");
    assert_eq!(
        values.get(FIRST).ok(),
        Some(PropertyValue::JavaScript("window.q7=1;".to_owned()))
    );
    assert_eq!(
        values.get(SECOND).ok(),
        Some(PropertyValue::String("window.k2=1;".to_owned())),
        "with no type in the metadata it is text, so it is not run"
    );
}

#[test]
fn with_no_browserderived_product_no_property_is_javascript() {
    let state = CloudEngineState {
        evidence_keys: vec![EvidenceKeyEntry {
            key: "header.user-agent".to_owned(),
            order: 0,
        }],
        accessible_properties: LicensedProducts::parse(r#"{"Products":{}}"#).unwrap(),
    };
    let request_engine = request_engine(Ok(RESPONSE), state);
    assert!(engine(&request_engine).properties().is_empty());
    let data = process(&request_engine);
    let values = data.get(BROWSER_DERIVED_DATA_KEY).expect("the data");
    for name in [FIRST, SECOND, LABEL] {
        assert!(
            matches!(values.get(name), Ok(PropertyValue::String(_))),
            "{name}: {:?}",
            values.get(name)
        );
    }
}

#[test]
fn a_property_the_response_holds_as_null_gives_the_remote_servers_reason() {
    let data = process(&request_engine(
        Ok(r#"{"browserderived":{"q7hx2bjavascript":null,
            "q7hx2bjavascriptnullreason":"Not in this resource key."}}"#),
        typed(),
    ));
    let values = data.get(BROWSER_DERIVED_DATA_KEY).expect("the data");
    assert_eq!(
        values.get(FIRST).unwrap_err().message,
        "Not in this resource key."
    );
    assert!(
        !values.keys().iter().any(|key| key.ends_with("nullreason")),
        "a reason is not a Property: {:?}",
        values.keys()
    );
}

#[test]
fn a_failed_request_gives_its_reason_and_the_engine_records_it_did_not_process() {
    let data = process(&request_engine(Err("timed out"), typed()));
    let values = data.get(BROWSER_DERIVED_DATA_KEY).expect("the data");
    let message = values.get(FIRST).unwrap_err().message;
    assert!(
        message.contains("upstream cloud request failed"),
        "{message}"
    );
    assert!(
        data.errors()
            .iter()
            .any(|error| error.element_data_key == "browserderived"
                && error
                    .source
                    .to_string()
                    .contains("'BrowserDerivedCloudEngine' did not process")),
        "{:?}",
        data.errors()
    );
}

#[test]
fn the_engine_needs_a_cloud_request_engine() {
    match BrowserDerivedCloudEngine::builder().build() {
        Err(fiftyone_pipeline_core::Error::PipelineConfiguration { message }) => {
            assert!(
                message.contains("requires a 'CloudRequestEngine'"),
                "{message}"
            )
        }
        Err(other) => panic!("not a configuration error: {other}"),
        Ok(_) => panic!("built with no request engine"),
    }
}

#[test]
fn its_element_data_is_read_only_once_processed() {
    let mut data = process(&request_engine(Ok(RESPONSE), typed()));
    assert!(data.get(BROWSER_DERIVED_DATA_KEY).is_some());
    match data.get_or_add(BROWSER_DERIVED_DATA_KEY, || {
        unreachable!("the element added its data")
    }) {
        Err(fiftyone_pipeline_core::Error::PipelineConfiguration { message }) => {
            assert!(message.contains("cannot be written"), "{message}")
        }
        Err(other) => panic!("not a configuration error: {other}"),
        Ok(_) => panic!("the data under 'browserderived' was written after processing"),
    }
}

// In a configuration the engine is named like the other cloud engines.

/// Stand-in for the cloud service. Answers discovery and the json call.
struct StandIn;

impl CloudHttpClient for StandIn {
    fn send(&self, request: &CloudHttpRequest) -> Result<CloudHttpResponse, String> {
        let body = if request.url.contains("evidencekeys") {
            r#"["header.user-agent"]"#
        } else if request.url.contains("accessibleproperties") {
            r#"{"Products":{"browserderived":{"Properties":[
                {"Name":"Q7Hx2bJavaScript","Type":"JavaScript"}]}}}"#
        } else {
            r#"{"browserderived":{"q7hx2bjavascript":"run();"}}"#
        };
        Ok(CloudHttpResponse {
            status: 200,
            body: body.to_owned(),
            retry_after: None,
        })
    }
}

fn from_configuration(elements: &str) -> fiftyone_pipeline_core::Result<Arc<Pipeline>> {
    use fiftyone_cloud_request_engine::configuration;
    use fiftyone_pipeline_core::configuration::{BuilderRegistry, PipelineOptions};
    use fiftyone_pipeline_core::PipelineBuilder;

    let mut registry = BuilderRegistry::new();
    configuration::add_builders(&mut registry);
    let options = PipelineOptions::from_json(&format!(
        r#"{{"PipelineOptions":{{"Elements":[{elements}]}}}}"#
    ))?;
    let client: Arc<dyn CloudHttpClient> = Arc::new(StandIn);
    PipelineBuilder::new()
        .add_resource(Arc::new(client))
        .build_from_configuration(&registry, &options)
}

#[test]
fn a_configuration_makes_the_engine_after_the_cloud_request_engine() {
    let pipeline = from_configuration(
        r#"{"BuilderName":"CloudRequestEngine","BuildParameters":{"ResourceKey":"my-resource-key"}},
           {"BuilderName":"BrowserDerivedCloudEngine"}"#,
    )
    .unwrap();
    let keys: Vec<&str> = pipeline
        .flow_elements()
        .iter()
        .map(|e| e.data_key())
        .collect();
    assert_eq!(keys, ["cloud-response", "browserderived"]);
    let mut data = pipeline.create_flow_data_with(
        Evidence::builder()
            .add("header.user-agent", "Mozilla/5.0")
            .build(),
    );
    data.process().unwrap();
    assert_eq!(
        data.get(BROWSER_DERIVED_DATA_KEY)
            .expect("the data")
            .get(FIRST)
            .ok(),
        Some(PropertyValue::JavaScript("run();".to_owned()))
    );
}

#[test]
fn a_configuration_with_no_cloud_request_engine_is_refused() {
    match from_configuration(r#"{"BuilderName":"BrowserDerivedCloudEngineBuilder"}"#) {
        Err(error) => assert!(
            error
                .to_string()
                .contains("requires a 'CloudRequestEngine' before it"),
            "{error}"
        ),
        Ok(_) => panic!("built with no request engine"),
    }
}

// Response cache tests, one for each case in the caching rule. They go
// through the request engine and the accessible Properties it holds.

/// Client that counts json calls and gives every one the same body.
struct Counting {
    body: &'static str,
    calls: AtomicUsize,
}

impl CloudHttpClient for Counting {
    fn send(&self, _: &CloudHttpRequest) -> Result<CloudHttpResponse, String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(CloudHttpResponse {
            status: 200,
            body: self.body.to_owned(),
            retry_after: None,
        })
    }
}

/// Response cache that keeps whatever it is given.
#[derive(Default)]
struct Stored(Mutex<Vec<(String, String)>>);

impl Cache<String, String> for Stored {
    fn get(&self, key: &String) -> Option<String> {
        let stored = self.0.lock().unwrap();
        stored
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
    }
    fn len(&self) -> usize {
        self.0.lock().unwrap().len()
    }
}

impl PutCache<String, String> for Stored {
    fn put(&self, key: String, value: String) {
        self.0.lock().unwrap().push((key, value));
    }
}

/// Makes two identical requests with the accessible Properties in `state`.
fn cached(state: CloudEngineState, body: &'static str) -> (usize, usize) {
    let cloud = Arc::new(Counting {
        body,
        calls: AtomicUsize::new(0),
    });
    let cache = Arc::new(Stored::default());
    let request_engine = Arc::new(
        CloudRequestEngine::builder()
            .resource_key(RESOURCE_KEY)
            .endpoint(ENDPOINT)
            .http_client(cloud.clone())
            .set_state(state)
            .cache(cache.clone())
            .build()
            .unwrap(),
    );
    for _ in 0..2 {
        process(&request_engine);
    }
    (cloud.calls.load(Ordering::SeqCst), cache.len())
}

/// Returns how many json calls were made and how many responses the cache
/// kept.
/// Checks whether a stored `body` is served. A plain response is stored
/// under the request's key, `body` takes its place, and the same request is
/// made again. Returns the json calls made by that repeat request.
fn served(state: CloudEngineState, body: &'static str) -> usize {
    let cache = Arc::new(Stored::default());
    let engine = |cloud: &Arc<Counting>| {
        Arc::new(
            CloudRequestEngine::builder()
                .resource_key(RESOURCE_KEY)
                .endpoint(ENDPOINT)
                .http_client(cloud.clone())
                .set_state(state.clone())
                .cache(cache.clone())
                .build()
                .unwrap(),
        )
    };
    let plain = Arc::new(Counting {
        body: r#"{"browserderived":{}}"#,
        calls: AtomicUsize::new(0),
    });
    process(&engine(&plain));
    assert_eq!(cache.len(), 1, "the plain response is stored");
    for (_, stored) in cache.0.lock().unwrap().iter_mut() {
        *stored = body.to_owned();
    }
    let cloud = Arc::new(Counting {
        body,
        calls: AtomicUsize::new(0),
    });
    process(&engine(&cloud));
    cloud.calls.load(Ordering::SeqCst)
}

#[test]
fn a_response_with_a_browser_test_is_neither_stored_nor_served_from_the_cache() {
    for (case, state, body) in [
        (
            "only the accessible Properties type it, in another letter case",
            state(&[("Q7Hx2b", "JavaScript")]),
            r#"{"browserderived":{"Q7HX2B":"run()"},"javascriptProperties":[]}"#,
        ),
        // The type is text. It can only become a JavaScript Property through
        // javascriptProperties.
        (
            "only javascriptProperties lists it",
            state(&[(SECOND, "String")]),
            r#"{"browserderived":{"k2mz9p":"run()"},
                "javascriptProperties":["browserderived.k2mz9p"]}"#,
        ),
        (
            "only javascriptProperties lists it, in another letter case",
            state(&[(SECOND, "String")]),
            r#"{"browserderived":{"k2mz9p":"run()"},
                "javascriptProperties":["BrowserDerived.K2Mz9P"]}"#,
        ),
        (
            "the accessible Properties give no type and nothing lists it",
            state(&[]),
            r#"{"browserderived":{"k2mz9p":"run()"}}"#,
        ),
    ] {
        assert_eq!(cached(state.clone(), body), (2, 0), "stored: {case}");
        assert_eq!(served(state, body), 1, "served: {case}");
    }
}

#[test]
fn a_response_whose_browserderived_property_is_text_is_cached() {
    assert_eq!(
        cached(
            typed(),
            r#"{"browserderived":{"w4tlabel":"plain text"},"javascriptProperties":[]}"#
        ),
        (1, 1)
    );
}

// The request engine makes no json call before it has the accessible
// Properties, and until then no Property is JavaScript. The first request
// after they arrive takes each type from them. The engine does not hold on
// to empty metadata from the failed discovery.

/// Client that fails the first two requests for the accessible Properties
/// and answers every other call.
struct LateDiscovery(AtomicUsize);

impl CloudHttpClient for LateDiscovery {
    fn send(&self, request: &CloudHttpRequest) -> Result<CloudHttpResponse, String> {
        let body = if request.url.contains("accessibleproperties") {
            if self.0.fetch_add(1, Ordering::SeqCst) < 2 {
                return Err("timed out".to_owned());
            }
            r#"{"Products":{"browserderived":{"Properties":[
                {"Name":"Q7Hx2bJavaScript","Type":"JavaScript"}]}}}"#
        } else if request.url.contains("evidencekeys") {
            r#"["header.user-agent"]"#
        } else {
            r#"{"browserderived":{"q7hx2bjavascript":"window.q7=1;"}}"#
        };
        Ok(CloudHttpResponse {
            status: 200,
            body: body.to_owned(),
            retry_after: None,
        })
    }
}

#[test]
fn once_the_accessible_properties_are_read_the_next_request_types_from_them() {
    let request_engine = Arc::new(
        CloudRequestEngine::builder()
            .resource_key(RESOURCE_KEY)
            .endpoint(ENDPOINT)
            .http_client(Arc::new(LateDiscovery(AtomicUsize::new(0))))
            .build()
            .unwrap(),
    );
    assert!(request_engine.public_properties().is_err());
    let engine = engine(&request_engine);
    let pipeline = Pipeline::builder()
        .add_element(request_engine.clone())
        .add_element(engine.clone())
        .suppress_process_exceptions(true)
        .build()
        .unwrap();
    let read = || {
        let mut data = pipeline.create_flow_data_with(
            Evidence::builder()
                .add("header.user-agent", "Mozilla/5.0")
                .build(),
        );
        let _ = data.process();
        data.get(BROWSER_DERIVED_DATA_KEY)
            .expect("the data")
            .get(FIRST)
            .ok()
    };
    assert_eq!(
        read(),
        None,
        "no value while the accessible Properties are unknown"
    );
    assert!(engine.properties().is_empty());
    assert_eq!(
        read(),
        Some(PropertyValue::JavaScript("window.q7=1;".to_owned())),
        "typed JavaScript once the accessible Properties are read"
    );
    assert_eq!(engine.properties().len(), 1);
}
