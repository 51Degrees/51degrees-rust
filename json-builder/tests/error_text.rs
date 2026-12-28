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

//! The errors and the warnings the JSON builder writes, with the cloud request
//! engine in the pipeline.

use std::sync::Arc;

use fiftyone_cloud_request_engine::{
    CloudHttpClient, CloudHttpRequest, CloudHttpResponse, CloudRequestEngine, DerivedCloudEngine,
    PAGE_EVIDENCE, SEALED_RESULT_EVIDENCE,
};
use fiftyone_json_builder::{JsonBuilderElement, JSON_BUILDER_DATA_KEY};
use fiftyone_pipeline_core::{
    Error, Evidence, EvidenceKeyFilter, EvidenceKeyFilterWhitelist, FlowData, FlowElement,
    Pipeline, PropertyMetaData, Result,
};
use fiftyone_pipeline_engines_fiftyone::SequenceElement;
use serde_json::Value;

const LICENSE_KEY: &str = "Lk9+xV2mTz7Rw4PdQ8sB";
const SEALED: &str = "sealed/result+0123456789";

/// Answers every request, the data request with nothing in it.
struct Cloud;

impl CloudHttpClient for Cloud {
    fn send(&self, request: &CloudHttpRequest) -> std::result::Result<CloudHttpResponse, String> {
        let body = if request.url.contains("evidencekeys") {
            r#"["query.humanconfidence"]"#
        } else if request.url.contains("accessibleproperties") {
            r#"{"Products":{}}"#
        } else {
            r#"{"device":{}}"#
        };
        Ok(CloudHttpResponse {
            status: 200,
            body: body.to_owned(),
            retry_after: None,
        })
    }
}

/// Fails with `text`, and warns with it.
struct Failing {
    text: String,
    filter: EvidenceKeyFilterWhitelist,
}

impl FlowElement for Failing {
    fn process(&self, data: &mut FlowData) -> Result<()> {
        data.add_warning(self.text.clone(), Some(self));
        Err(Error::Pipeline {
            message: self.text.clone(),
        })
    }
    fn data_key(&self) -> &str {
        "failing"
    }
    fn evidence_key_filter(&self) -> &dyn EvidenceKeyFilter {
        &self.filter
    }
    fn properties(&self) -> &[PropertyMetaData] {
        &[]
    }
}

/// What the JSON holds under `errors` and `warnings` for an element that
/// fails with the text `make` gives for a page's transaction, as the builder
/// wrote it and as it writes it again after processing. The transaction is
/// the first that starts as a Resource Key does.
fn written(make: impl Fn(&str) -> String) -> (String, Vec<Value>) {
    let engine = engine(Some(LICENSE_KEY));
    // One in 4,096 does, so this many always have one.
    for _ in 0..200_000 {
        let page = engine.human_confidence_page().unwrap();
        let url = page.script_url("https://cloud.example.test/api/v4/", "key");
        let transaction = url.split("transaction=").nth(1).unwrap();
        if transaction.starts_with("AQ") {
            let evidence = Evidence::builder()
                .add(SEALED_RESULT_EVIDENCE, SEALED)
                .add(PAGE_EVIDENCE, page.id())
                .build();
            let text = make(transaction);
            let lists = lists(vec![Arc::new(engine)], &text, evidence);
            return (text, lists);
        }
    }
    panic!("no transaction starts AQ");
}

fn engine(license_key: Option<&str>) -> CloudRequestEngine {
    let mut builder = CloudRequestEngine::builder()
        .resource_key("AQ-NOT-A-REAL-KEY-000000")
        .endpoint("https://cloud.example.test/api/v4/")
        .http_client(Arc::new(Cloud));
    if let Some(key) = license_key {
        builder = builder.license_key(key);
    }
    builder.build().unwrap()
}

/// The lists as [`written`] gives them, with `engines` in the pipeline.
fn lists(engines: Vec<Arc<dyn FlowElement>>, text: &str, evidence: Evidence) -> Vec<Value> {
    let builder = Arc::new(JsonBuilderElement::builder().build());
    let mut pipeline = Pipeline::builder().add_element(Arc::new(SequenceElement::new()));
    for engine in engines {
        pipeline = pipeline.add_element(engine);
    }
    let pipeline = pipeline
        .add_element(Arc::new(Failing {
            text: text.to_owned(),
            filter: EvidenceKeyFilterWhitelist::default(),
        }))
        .add_element(builder.clone())
        .suppress_process_exceptions(true)
        .build()
        .unwrap();
    let mut data = pipeline.create_flow_data_with(evidence);
    data.process().unwrap();
    // The error and the warning in the flow data stay the element's own.
    let Error::Pipeline { message } = &data.errors()[0].source else {
        panic!("unexpected error {:?}", data.errors()[0]);
    };
    assert_eq!(message, text);
    assert_eq!(data.warnings()[0].message, text);

    let first = data.get(JSON_BUILDER_DATA_KEY).unwrap().json().to_owned();
    [first, builder.json_for(&data)]
        .iter()
        .flat_map(|json| {
            let json: Value = serde_json::from_str(json).unwrap();
            [json["errors"].clone(), json["warnings"].clone()]
        })
        .collect()
}

#[test]
fn the_json_leaves_out_of_each_message_what_the_engine_sends() {
    let (_, lists) =
        written(|transaction| format!("mine {LICENSE_KEY}, {SEALED} and {transaction}"));
    for list in lists {
        assert_eq!(
            list,
            serde_json::json!(["mine (hidden), (hidden) and (hidden)"])
        );
    }
}

#[test]
fn a_message_with_none_of_them_is_written_as_it_is() {
    let (text, lists) = written(|_| "The \"file\" at C:\\data 100% **** is missing.".to_owned());
    for list in lists {
        assert_eq!(list, serde_json::json!([text]));
    }
}

/// Each message is read as its element gave it, so a value is found whole
/// where part of it has the shape of a key, or where it follows the name of a
/// key.
#[test]
fn the_json_leaves_out_a_value_with_the_shape_of_a_key_in_it() {
    let cases = [
        (
            None,
            "sealed/AQabcdefghijklmnop+end",
            "mine sealed/AQabcdefghijklmnop+end here",
            "mine (hidden) here",
        ),
        (
            Some("Ab1"),
            SEALED,
            "mine license=Ab1&b=1 here",
            "mine license=(hidden)&b=1 here",
        ),
    ];
    for (license_key, sealed, text, expected) in cases {
        let evidence = Evidence::builder()
            .add(SEALED_RESULT_EVIDENCE, sealed)
            .build();
        for list in lists(vec![Arc::new(engine(license_key))], text, evidence) {
            assert_eq!(list, serde_json::json!([expected]));
        }
    }
}

/// The License Keys of both engines are found before the values of the
/// request, whichever engine is first.
#[test]
fn the_json_leaves_out_the_license_key_of_every_engine_in_either_order() {
    const SECOND_LICENSE_KEY: &str = "Hq5wRt6JnZ";
    let text = format!("mine {LICENSE_KEY} and {SECOND_LICENSE_KEY}");
    for keys in [
        [LICENSE_KEY, SECOND_LICENSE_KEY],
        [SECOND_LICENSE_KEY, LICENSE_KEY],
    ] {
        let evidence = Evidence::builder().add("query.transaction", "5").build();
        let engines = keys
            .iter()
            .map(|key| Arc::new(engine(Some(key))) as Arc<dyn FlowElement>)
            .collect();
        for list in lists(engines, &text, evidence) {
            assert_eq!(list, serde_json::json!(["mine (hidden) and (hidden)"]));
        }
    }
}

/// The value of a `license` parameter is found before any value of the
/// request is left out, whether or not an engine is configured with it.
#[test]
fn the_json_leaves_out_a_license_parameter_value_whole_for_every_transaction() {
    for derived_alone in [false, true] {
        for transaction in ["e", "license", "=", "T"] {
            let answering: Arc<dyn FlowElement> = if derived_alone {
                Arc::new(DerivedCloudEngine::builder().build().unwrap())
            } else {
                Arc::new(engine(Some(LICENSE_KEY)))
            };
            let evidence = Evidence::builder()
                .add("query.transaction", transaction)
                .build();
            let expected = format!(
                "{}(hidden){}",
                "mine license=".replace(transaction, "(hidden)"),
                " here".replace(transaction, "(hidden)")
            );
            for list in lists(vec![answering], "mine license=TESTKEY1234 here", evidence) {
                assert_eq!(list, serde_json::json!([expected]), "{transaction}");
            }
        }
    }
}
