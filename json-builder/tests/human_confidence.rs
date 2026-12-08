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

//! The page only ever holds a sealed HumanConfidence. A level and the
//! source stay on the server.

use std::sync::Arc;

use fiftyone_cloud_request_engine::{
    CloudEngineState, CloudHttpClient, CloudHttpRequest, CloudHttpResponse, CloudRequestEngine,
    DerivedCloudEngine,
};
use fiftyone_json_builder::{JsonBuilderElement, JSON_BUILDER_DATA_KEY};
use fiftyone_pipeline_core::{Evidence, Pipeline};
use fiftyone_pipeline_engines_fiftyone::constants::{EVIDENCE_SEQUENCE, EVIDENCE_SESSIONID};
use fiftyone_pipeline_engines_fiftyone::SequenceElement;

/// A cloud that answers every call with `derived`.
struct Cloud(&'static str);

impl CloudHttpClient for Cloud {
    fn send(&self, _: &CloudHttpRequest) -> Result<CloudHttpResponse, String> {
        Ok(CloudHttpResponse {
            status: 200,
            body: format!(r#"{{"derived":{}}}"#, self.0),
            retry_after: None,
        })
    }
}

/// The JSON the page receives where the cloud answers `derived`.
fn page_json(derived: &'static str) -> serde_json::Value {
    let request_engine = Arc::new(
        CloudRequestEngine::builder()
            .license_key("placeholder-license")
            .values(["derived.HumanConfidence"])
            .http_client(Arc::new(Cloud(derived)))
            .set_state(CloudEngineState::default())
            .build()
            .unwrap(),
    );
    let derived = DerivedCloudEngine::builder()
        .cloud_request_engine(request_engine.clone())
        .build()
        .unwrap();
    let pipeline = Pipeline::builder()
        .add_element(Arc::new(SequenceElement::new()))
        .add_element(request_engine)
        .add_element(Arc::new(derived))
        .add_element(Arc::new(JsonBuilderElement::new()))
        .build()
        .unwrap();
    let evidence = Evidence::builder()
        .add(EVIDENCE_SESSIONID, "session")
        .add(EVIDENCE_SEQUENCE, "1")
        .build();
    let mut data = pipeline.create_flow_data_with(evidence);
    data.process().unwrap();
    let json = data.get(JSON_BUILDER_DATA_KEY).unwrap().json().to_owned();
    serde_json::from_str(&json).unwrap()
}

#[test]
fn a_level_and_its_source_never_reach_the_page() {
    for level in ["High", "Medium", "Low", " high "] {
        let derived = match level {
            "High" => r#"{"humanconfidence":"High","humanconfidencesource":"Passive"}"#,
            "Medium" => r#"{"humanconfidence":"Medium","humanconfidencesource":"Active"}"#,
            "Low" => r#"{"humanconfidence":"Low","humanconfidencesource":"Passive"}"#,
            _ => r#"{"humanconfidence":" high ","humanconfidencesource":"Passive"}"#,
        };
        let json = page_json(derived);
        let page = &json["derived"];
        assert!(page.get("humanconfidence").is_none(), "{level}: {json}");
        assert!(
            page.get("humanconfidencesource").is_none(),
            "{level}: {json}"
        );
    }
}

#[test]
fn an_answer_with_a_sealed_result_puts_no_level_or_source_in_the_page() {
    let json = page_json(
        r#"{"humanconfidence":"AKvpvCbLnqcZV32XX_5llkkotnmuJUGl","humanconfidencesource":"Passive"}"#,
    );
    let page = &json["derived"];
    if let Some(value) = page.get("humanconfidence").and_then(|v| v.as_str()) {
        assert!(
            !["high", "medium", "low"].contains(&value.trim().to_lowercase().as_str()),
            "{json}"
        );
    }
    assert!(page.get("humanconfidencesource").is_none(), "{json}");
}
