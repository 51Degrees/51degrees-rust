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

//! What the 51Did cloud engine logs when the cloud request fails. Kept in its
//! own test binary because a logger is installed once for the whole process.

use std::sync::{Arc, Mutex};

use fiftyone_cloud_request_engine::{
    CloudHttpClient, CloudHttpRequest, CloudHttpResponse, CloudRequestEngine,
};
use fiftyone_fodid_cloud::{FodIdCloudEngine, FodIdData, FODID_DATA_KEY};
use fiftyone_pipeline_core::{ElementData, Evidence, FlowData, Pipeline};

/// Records from the 51Did and request engines at info level or above, each
/// as its target and "LEVEL message".
static LOGGED: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

struct TestLogger;

impl log::Log for TestLogger {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        let target = metadata.target();
        metadata.level() <= log::Level::Info
            && (target.starts_with("fiftyone_fodid_cloud")
                || target.starts_with("fiftyone_cloud_request_engine"))
    }

    fn log(&self, record: &log::Record) {
        if self.enabled(record.metadata()) {
            LOGGED.lock().unwrap().push((
                record.target().to_owned(),
                format!("{} {}", record.level(), record.args()),
            ));
        }
    }

    fn flush(&self) {}
}

static LOGGER: TestLogger = TestLogger;

/// A cloud granting the 51Did product whose data endpoint fails, as in a
/// cloud outage.
struct DataDownCloud;

impl CloudHttpClient for DataDownCloud {
    fn send(&self, request: &CloudHttpRequest) -> Result<CloudHttpResponse, String> {
        let (status, body) = if request.url.contains("accessibleproperties") {
            (
                200,
                r#"{"Products":{"fodid":{"DataTier":"CloudV4","Properties":[
                    {"Name":"IdProbGlobal","Type":"String","Category":"Identifier"}]}}}"#,
            )
        } else if request.url.contains("evidencekeys") {
            (200, r#"["header.user-agent"]"#)
        } else {
            (500, r#"{"errors":["the service failed"]}"#)
        };
        Ok(CloudHttpResponse {
            status,
            body: body.to_owned(),
            retry_after: None,
        })
    }
}

/// The flow data of one request to [`DataDownCloud`].
fn processed() -> FlowData {
    let request_engine = Arc::new(
        CloudRequestEngine::builder()
            .resource_key("test-resource-key")
            .http_client(Arc::new(DataDownCloud))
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
    let evidence = Evidence::builder()
        .add("header.user-agent", "Mozilla/5.0")
        .build();
    let mut data = pipeline.create_flow_data_with(evidence);
    data.process().expect("errors are suppressed");
    data
}

/// Every read of a 51Did after a failed request says that the request
/// failed.
#[test]
fn a_51did_has_no_value_because_the_request_failed() {
    const REASON: &str = "Property 'IdProbGlobal' not found in data for element 'fodid'. \
         This is because an upstream cloud request failed, so no data was available to \
         populate the property.";
    let data = processed();
    let fodid = data.get(FODID_DATA_KEY).expect("the 51Did data");
    assert_eq!(fodid.id_prob_global().no_value_message(), Some(REASON));
    assert_eq!(
        fodid.id_prob_global_fod_id().no_value_message(),
        Some(REASON)
    );
    assert_eq!(fodid.get("IdProbGlobal").unwrap_err().message, REASON);
}

/// The line that says the 51Did engine did not process is logged under the
/// engine's own module, as .NET logs it through the engine's own logger, so
/// a log filter on this crate shows it.
#[test]
fn a_failed_request_logs_that_the_51did_engine_did_not_process() {
    let _ = log::set_logger(&LOGGER);
    log::set_max_level(log::LevelFilter::Info);
    processed();

    let logged = std::mem::take(&mut *LOGGED.lock().unwrap());
    let expected = (
        "fiftyone_fodid_cloud::engine".to_owned(),
        "INFO The 'FodIdCloudEngine' did not process as the JSON response from the \
         CloudRequestEngine was null or empty. Please refer to errors generated by the \
         CloudRequestEngine in the logs as this indicates an error occurred there."
            .to_owned(),
    );
    assert!(logged.contains(&expected), "{logged:?}");
}
