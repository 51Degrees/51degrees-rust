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

//! Runs the browser tests through the package's own client script. The web
//! pipeline has a cloud request engine and a `browserderived` cloud engine.
//! Each Property with the JavaScript type in the accessible Properties has
//! to reach the flow data, be listed in the JSON and be run by the script.
//! Its answer then has to reach the cloud with the next request. The two
//! names are made up, and a package that depends on a known name fails.
//!
//! Node runs the script, with a minimal stand in for a browser
//! (`browser_tests_harness.js`). Node is on every GitHub hosted runner, and
//! the test fails in CI if Node is missing. Outside CI that part is skipped
//! with a message.

use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};

use fiftyone_cloud_request_engine::{
    BrowserDerivedCloudEngine, CloudHttpClient, CloudHttpRequest, CloudHttpResponse,
    CloudRequestEngine,
};
use fiftyone_pipeline_core::FlowData;
use fiftyone_pipeline_web::{
    build_evidence, serve_javascript, serve_json, RequestData, WebIntegrationOptions, WebPipeline,
};
use serde_json::Value;

/// Names of the two made-up browser tests, as the accessible Properties
/// give them.
const FIRST: &str = "Q7Hx2bJavaScript";
const SECOND: &str = "K2Mz9P";

/// Answer stored by each test, under a made-up `51D_` name.
const FIRST_ANSWER: &str = "51D_q7Hx2b";
const SECOND_ANSWER: &str = "51D_K2Mz9P";

const EVIDENCE_KEYS: &str = r#"["header.user-agent","query.user-agent"]"#;

const ACCESSIBLE_PROPERTIES: &str = r#"{"Products":{"browserderived":{"Properties":[
    {"Name":"Q7Hx2bJavaScript","Type":"JavaScript"},
    {"Name":"K2Mz9P","Type":"JavaScript"}]}}}"#;

/// First response, with both tests in it. Each test stores an answer.
const WITH_TESTS: &str = r#"{"browserderived":{
    "q7hx2bjavascript":"document.cookie = \"51D_q7Hx2b=\" + \"first\";",
    "k2mz9p":"document.cookie = \"51D_K2Mz9P=\" + \"second\";"
}}"#;

/// Transport that records every data request. The first gets the tests and
/// later ones get none.
#[derive(Default)]
struct Cloud {
    sent: Mutex<Vec<CloudHttpRequest>>,
}

impl Cloud {
    fn forms(&self) -> Vec<Vec<(String, String)>> {
        self.sent
            .lock()
            .unwrap()
            .iter()
            .map(|request| request.form.clone())
            .collect()
    }
}

impl CloudHttpClient for Cloud {
    fn send(&self, request: &CloudHttpRequest) -> Result<CloudHttpResponse, String> {
        let body = if request.url.contains("evidencekeys") {
            EVIDENCE_KEYS
        } else if request.url.contains("accessibleproperties") {
            ACCESSIBLE_PROPERTIES
        } else {
            let mut sent = self.sent.lock().unwrap();
            sent.push(request.clone());
            if sent.len() == 1 {
                WITH_TESTS
            } else {
                r#"{"browserderived":{}}"#
            }
        };
        Ok(CloudHttpResponse {
            status: 200,
            body: body.to_owned(),
            retry_after: None,
        })
    }
}

/// A web request in the form an adapter gives.
#[derive(Default)]
struct Request {
    form: Vec<(String, String)>,
}

impl RequestData for Request {
    fn headers(&self) -> Vec<(String, String)> {
        vec![
            ("User-Agent".to_owned(), "Mozilla/5.0".to_owned()),
            ("Host".to_owned(), "publisher.example.test".to_owned()),
        ]
    }
    fn cookies(&self) -> Vec<(String, String)> {
        Vec::new()
    }
    fn query_params(&self) -> Vec<(String, String)> {
        Vec::new()
    }
    fn form_params(&self) -> Vec<(String, String)> {
        self.form.clone()
    }
    fn client_ip(&self) -> Option<String> {
        Some("10.0.0.9".to_owned())
    }
    fn is_https(&self) -> bool {
        true
    }
}

fn web_pipeline(cloud: Arc<Cloud>) -> WebPipeline {
    let request_engine = Arc::new(
        CloudRequestEngine::builder()
            .resource_key("test-resource-key")
            .endpoint("https://cloud.example.test/api/v4/")
            .http_client(cloud)
            .build()
            .expect("engine builds"),
    );
    let browser_derived = BrowserDerivedCloudEngine::builder()
        .cloud_request_engine(request_engine.clone())
        .build()
        .expect("engine builds");
    WebPipeline::build(
        vec![request_engine, Arc::new(browser_derived)],
        WebIntegrationOptions::default(),
    )
    .expect("web pipeline builds")
}

fn process(web: &WebPipeline, request: &Request) -> FlowData {
    let evidence = build_evidence(request, web.pipeline().evidence_key_filter());
    let mut data = web.pipeline().create_flow_data_with(evidence);
    data.process().expect("process errors are suppressed");
    data
}

/// Value of a form field, or `None` if the form does not have the field.
fn field<'a>(form: &'a [(String, String)], name: &str) -> Option<&'a str> {
    form.iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

/// True if Node is on the path. CI sets `CI`, and there Node is required so
/// that the script always runs.
fn node_available() -> bool {
    let available = Command::new("node")
        .arg("--version")
        .output()
        .is_ok_and(|output| output.status.success());
    assert!(
        available || std::env::var_os("CI").is_none(),
        "Node is not on the path in CI, so the client script cannot run"
    );
    if !available {
        eprintln!("Node is not on the path, so the client script is not run.");
    }
    available
}

#[test]
fn both_made_up_browser_tests_are_listed_run_and_answered() {
    let cloud = Arc::new(Cloud::default());
    let web = web_pipeline(cloud.clone());
    let page = Request::default();
    let data = process(&web, &page);

    // Both show up in the JSON as JavaScript Properties, scripts included.
    let json = serve_json(&data, &page, &web.endpoint_options());
    let json: Value = serde_json::from_str(json.body_str().expect("a JSON body")).unwrap();
    let listed: Vec<&str> = json["javascriptProperties"]
        .as_array()
        .expect("javascriptProperties")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    for name in [FIRST, SECOND] {
        let path = format!("browserderived.{}", name.to_lowercase());
        assert!(listed.contains(&path.as_str()), "{path} in {listed:?}");
        assert!(
            json["browserderived"][name.to_lowercase()]
                .as_str()
                .is_some_and(|script| script.contains("document.cookie")),
            "{name} in {json}"
        );
    }

    if !node_available() {
        return;
    }

    // The script runs the two tests and posts the answers back.
    let script = serve_javascript(&data, &page, &web.endpoint_options());
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("browser_tests_as_javascript");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("rendered.js");
    std::fs::write(&file, script.body_str().expect("a script body")).unwrap();
    let harness = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser_tests_harness.js");
    let output = Command::new("node")
        .arg(&harness)
        .arg(&file)
        .output()
        .expect("node runs");
    assert!(output.status.success(), "{output:?}");
    let run: Value = serde_json::from_slice(&output.stdout).expect("the harness prints JSON");
    assert_eq!(run["error"], Value::Null, "{run}");
    assert_eq!(run["completed"], Value::Bool(true), "{run}");
    let requests = run["requests"].as_array().expect("requests");
    assert_eq!(requests.len(), 1, "one request carries both answers: {run}");
    let body = requests[0]["body"].as_str().expect("a form body");
    // No decoding is needed for these names and values.
    let posted: Vec<(String, String)> = body
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect();
    assert_eq!(field(&posted, FIRST_ANSWER), Some("first"), "{body}");
    assert_eq!(field(&posted, SECOND_ANSWER), Some("second"), "{body}");

    // That request arrives on the server's JSON endpoint, and the answers
    // go on to the cloud.
    process(&web, &Request { form: posted });
    let forms = cloud.forms();
    assert_eq!(forms.len(), 2, "{forms:?}");
    assert_eq!(field(&forms[1], FIRST_ANSWER), Some("first"), "{forms:?}");
    assert_eq!(field(&forms[1], SECOND_ANSWER), Some("second"), "{forms:?}");
    assert_eq!(field(&forms[0], FIRST_ANSWER), None, "{forms:?}");
}
