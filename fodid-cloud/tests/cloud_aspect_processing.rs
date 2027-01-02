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

//! The 51Did cloud engine reads its portion of the cloud response through
//! the processing every Cloud Aspect Engine shares, as the
//! [Cloud Aspect Engine specification](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/pipeline-elements/cloud-aspect-engine.md#processing)
//! gives it. A null identifier keeps its reason under the entry named after
//! it with the suffix `nullreason`.

use std::sync::Arc;

use fiftyone_cloud_request_engine::{
    CloudHttpClient, CloudHttpRequest, CloudHttpResponse, CloudRequestEngine,
};
use fiftyone_fodid_cloud::{FodIdCloudEngine, FodIdData, FODID_DATA_KEY};
use fiftyone_pipeline_core::{ElementData, Evidence, FlowData, Pipeline};

/// A cloud granting the 51Did product that answers every data request with
/// `data`.
struct FakeCloud {
    data: &'static str,
}

impl CloudHttpClient for FakeCloud {
    fn send(&self, request: &CloudHttpRequest) -> Result<CloudHttpResponse, String> {
        let body = if request.url.contains("accessibleproperties") {
            r#"{"Products":{"fodid":{"DataTier":"CloudV4","Properties":[
                {"Name":"IdProbGlobal","Type":"String","Category":"Identifier"},
                {"Name":"IdProbLic","Type":"String","Category":"Identifier"}]}}}"#
        } else if request.url.contains("evidencekeys") {
            r#"["header.user-agent"]"#
        } else {
            self.data
        };
        Ok(CloudHttpResponse {
            status: 200,
            body: body.to_owned(),
            retry_after: None,
        })
    }
}

/// The flow data a pipeline of the two engines gives for a cloud answering
/// with `data`, keeping any errors in it.
fn processed(data: &'static str) -> FlowData {
    let request_engine = Arc::new(
        CloudRequestEngine::builder()
            .resource_key("test-resource-key")
            .http_client(Arc::new(FakeCloud { data }))
            .build()
            .expect("request engine builds"),
    );
    let fodid_engine = FodIdCloudEngine::builder()
        .cloud_request_engine(Arc::clone(&request_engine))
        .build()
        .expect("identifier engine builds");
    let pipeline = Pipeline::builder()
        .add_element(request_engine)
        .add_element(Arc::new(fodid_engine))
        .suppress_process_exceptions(true)
        .build()
        .expect("pipeline builds");
    let mut flow_data = pipeline.create_flow_data_with(
        Evidence::builder()
            .add("header.user-agent", "Mozilla/5.0")
            .build(),
    );
    flow_data.process().expect("errors are kept");
    flow_data
}

/// The text of the entry `name` in the 51Did data, if it holds one.
fn text(data: &FlowData, name: &str) -> Option<String> {
    let fodid = data.get(FODID_DATA_KEY).expect("identifier data present");
    fodid
        .get(name)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
}

#[test]
fn a_response_without_the_section_gives_empty_data_and_no_error() {
    let data = processed(r#"{"device":{"ismobile":true}}"#);

    assert!(data.errors().is_empty(), "{:?}", data.errors());
    let fodid = data.get(FODID_DATA_KEY).expect("identifier data present");
    assert!(fodid.keys().is_empty());
    assert!(!fodid.id_prob_global().has_value());
}

#[test]
fn an_identifier_and_a_null_with_its_reason_are_read() {
    let data = processed(
        r#"{"fodid":{"idprobglobal":"AzUxZC5lcwBzGTMA","idproblic":null,
            "idproblicnullreason":"No licence identifier for this request."}}"#,
    );

    let fodid = data.get(FODID_DATA_KEY).expect("identifier data present");
    assert_eq!(fodid.id_prob_global().value().unwrap(), "AzUxZC5lcwBzGTMA");
    assert!(!fodid.id_prob_lic().has_value());
    assert_eq!(
        text(&data, "idproblicnullreason").as_deref(),
        Some("No licence identifier for this request.")
    );
}

/// A 51Did with no value gives the reason in the response, and one the
/// Resource Key leaves out says so.
#[test]
fn a_51did_with_no_value_gives_its_reason() {
    let data = processed(
        r#"{"fodid":{"idproblic":null,
            "idproblicnullreason":"No licence identifier for this request."}}"#,
    );

    let fodid = data.get(FODID_DATA_KEY).expect("identifier data present");
    let reason = "No licence identifier for this request.";
    assert_eq!(fodid.id_prob_lic().no_value_message(), Some(reason));
    assert_eq!(fodid.id_prob_lic_fod_id().no_value_message(), Some(reason));
    assert_eq!(fodid.get("IdProbLic").unwrap_err().message, reason);

    let missing = fodid.id_rand_lic();
    let missing = missing.no_value_message().unwrap();
    assert!(
        missing.starts_with(
            "Property 'IdRandLic' not found in data for element 'fodid'. This is because \
             your resource key does not include access to this property. The properties \
             included for your key under 'fodid' are IdProbGlobal,IdProbLic."
        ),
        "{missing}"
    );
}

#[test]
fn a_reason_named_in_capitals_is_kept() {
    let data = processed(
        r#"{"fodid":{"idproblic":null,
            "IdProbLicNullReason":"No licence identifier for this request."}}"#,
    );

    assert_eq!(
        text(&data, "idproblicnullreason").as_deref(),
        Some("No licence identifier for this request.")
    );
}

#[test]
fn an_errors_entry_beside_the_section_fails_the_request() {
    let data = processed(
        r#"{"fodid":{"idprobglobal":"AzUxZC5lcwBzGTMA"},
            "errors":["Some other product failed."]}"#,
    );

    // The request engine records the entry and keeps no response, so the
    // 51Did engine records that it did not process and gives empty data.
    let elements: Vec<&str> = data
        .errors()
        .iter()
        .map(|error| error.element_data_key.as_str())
        .collect();
    assert_eq!(elements, ["cloud-response", "fodid"]);
    let fodid = data.get(FODID_DATA_KEY).expect("identifier data present");
    assert!(!fodid.id_prob_global().has_value());
}

#[test]
fn a_number_is_held_as_text_and_a_list_is_left_out() {
    let data = processed(r#"{"fodid":{"idprobglobal":12,"idproblic":["a","b"]}}"#);

    let fodid = data.get(FODID_DATA_KEY).expect("identifier data present");
    assert_eq!(fodid.id_prob_global().value().unwrap(), "12");
    assert!(!fodid.id_prob_lic().has_value());
}

#[test]
fn the_section_is_found_whatever_its_letter_case() {
    let data = processed(r#"{"FODid":{"idprobglobal":"AzUxZC5lcwBzGTMA"}}"#);

    let fodid = data.get(FODID_DATA_KEY).expect("identifier data present");
    assert_eq!(fodid.id_prob_global().value().unwrap(), "AzUxZC5lcwBzGTMA");
}

#[test]
fn a_reason_in_null_value_reasons_is_kept() {
    let data = processed(
        r#"{"fodid":{"idproblic":null,
            "nullValueReasons":{"IdProbLic":"No licence identifier for this request."}}}"#,
    );

    let fodid = data.get(FODID_DATA_KEY).expect("identifier data present");
    assert!(!fodid.id_prob_lic().has_value());
    assert_eq!(
        text(&data, "idproblicnullreason").as_deref(),
        Some("No licence identifier for this request.")
    );
    // The object giving the reasons is not a property.
    assert!(fodid.get("nullValueReasons").is_err());
}

#[test]
fn a_null_without_a_reason_gives_unknown() {
    let data = processed(r#"{"fodid":{"idproblic":null}}"#);

    assert_eq!(
        text(&data, "idproblicnullreason").as_deref(),
        Some("Unknown")
    );
}
