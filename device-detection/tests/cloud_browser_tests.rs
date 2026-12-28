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

//! Checks the pipeline from the cloud pipeline builder, which adds the
//! `browserderived` cloud engine. The browser tests must be in the flow data
//! as JavaScript Properties without the user adding anything, and the only
//! request must be the cloud request engine's. Names are made up. The json
//! call is answered by a stand-in cloud on a local port.

#![cfg(feature = "cloud")]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use fiftyone_cloud_request_engine::{EvidenceKeyEntry, LicensedProducts};
use fiftyone_device_detection::{
    CloudEngineState, DeviceDetectionPipelineBuilder, Evidence, BROWSER_DERIVED_DATA_KEY,
};
use fiftyone_pipeline_core::{ElementData, PropertyValue, PropertyValueType};

/// The accessible Properties. One device Property, and one browser test
/// with a made-up name and the JavaScript type.
const PRODUCTS: &str = r#"{"Products":{
    "device":{"Properties":[{"Name":"IsMobile","Type":"Bool"}]},
    "browserderived":{"Properties":[{"Name":"Q7Hx2b","Type":"JavaScript"}]}}}"#;

/// Answer given to the json call.
const ANSWER: &str = r#"{"device":{"ismobile":false},
    "browserderived":{"q7hx2b":"window.q7=1;"},
    "javascriptProperties":["browserderived.q7hx2b"]}"#;

/// Starts a stand-in cloud that counts requests and answers each with
/// [`ANSWER`]. Returns the API base and the count.
fn stand_in_cloud() -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/api/v4/", listener.local_addr().unwrap());
    let count = Arc::new(AtomicUsize::new(0));
    let counted = count.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut length = 0;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap_or(0);
                }
            }
            let mut body = vec![0; length];
            let _ = reader.read_exact(&mut body);
            counted.fetch_add(1, Ordering::SeqCst);
            let mut stream = stream;
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{ANSWER}",
                ANSWER.len()
            );
        }
    });
    (base, count)
}

fn state() -> CloudEngineState {
    CloudEngineState {
        evidence_keys: vec![EvidenceKeyEntry {
            key: "header.user-agent".to_owned(),
            order: 0,
        }],
        accessible_properties: LicensedProducts::parse(PRODUCTS).unwrap(),
    }
}

#[test]
fn a_cloud_pipeline_carries_the_browser_tests_with_no_extra_request() {
    let (base, requests) = stand_in_cloud();
    let pipeline = DeviceDetectionPipelineBuilder::cloud("resource-key-placeholder")
        .endpoint(base)
        .set_state(state())
        .share_usage(false)
        .build()
        .expect("the cloud pipeline builds");

    let keys: Vec<&str> = pipeline
        .flow_elements()
        .iter()
        .map(|element| element.data_key())
        .collect();
    assert_eq!(keys, ["cloud-response", "browserderived", "device"]);
    let browser_derived = &pipeline.flow_elements()[1];
    assert!(
        browser_derived
            .properties()
            .iter()
            .any(|property| property.name == "Q7Hx2b"
                && property.value_type == PropertyValueType::JavaScript),
        "the pipeline lists the browser test as a JavaScript Property"
    );

    let mut data = pipeline.create_flow_data_with(
        Evidence::builder()
            .add("header.user-agent", "Mozilla/5.0")
            .build(),
    );
    data.process().expect("processes");
    assert_eq!(
        data.get(BROWSER_DERIVED_DATA_KEY)
            .expect("the browserderived data")
            .get("Q7Hx2b")
            .ok(),
        Some(PropertyValue::JavaScript("window.q7=1;".to_owned()))
    );
    assert_eq!(
        requests.load(Ordering::SeqCst),
        1,
        "one json call and no other"
    );
}
