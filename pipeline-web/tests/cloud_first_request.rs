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

//! The first web requests of a pipeline whose cloud request engine could not
//! reach the cloud service when it was built. Their evidence is built before
//! the accepted keys are known.

use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use fiftyone_caching::{Cache, PutCache};
use fiftyone_cloud_request_engine::{
    CloudHttpClient, CloudHttpRequest, CloudHttpResponse, CloudRequestEngine,
};
use fiftyone_pipeline_core::{FlowData, Pipeline};
use fiftyone_pipeline_web::{build_evidence, RequestData, WebIntegrationOptions, WebPipeline};

/// A cloud whose discovery requests fail until `reachable` is set, and which
/// keeps the form of every data request.
#[derive(Default)]
struct Cloud {
    reachable: AtomicBool,
    forms: Mutex<Vec<Vec<(String, String)>>>,
}

impl Cloud {
    /// The values each data request sent under `field`.
    fn sent(&self, field: &str) -> Vec<Option<String>> {
        let forms = self.forms.lock().unwrap();
        forms
            .iter()
            .map(|form| {
                form.iter()
                    .find(|(name, _)| name.eq_ignore_ascii_case(field))
                    .map(|(_, value)| value.clone())
            })
            .collect()
    }
}

impl CloudHttpClient for Cloud {
    fn send(&self, request: &CloudHttpRequest) -> Result<CloudHttpResponse, String> {
        let body = if request.url.contains("evidencekeys") {
            r#"["header.user-agent","query.51d_test"]"#
        } else if request.url.contains("accessibleproperties") {
            r#"{"Products":{}}"#
        } else {
            self.forms.lock().unwrap().push(request.form.clone());
            r#"{"device":{"ismobile":true}}"#
        };
        if self.reachable.load(Ordering::SeqCst) {
            Ok(CloudHttpResponse {
                status: 200,
                body: body.to_owned(),
                retry_after: None,
            })
        } else {
            Err("connection refused".to_owned())
        }
    }
}

/// A response cache that keeps everything.
#[derive(Default)]
struct Kept(Mutex<HashMap<String, String>>);

impl Cache<String, String> for Kept {
    fn get(&self, key: &String) -> Option<String> {
        self.0.lock().unwrap().get(key).cloned()
    }
    fn len(&self) -> usize {
        self.0.lock().unwrap().len()
    }
}

impl PutCache<String, String> for Kept {
    fn put(&self, key: String, value: String) {
        self.0.lock().unwrap().insert(key, value);
    }
}

/// A request from the browser with this User-Agent.
struct Request(&'static str);

impl RequestData for Request {
    fn headers(&self) -> Vec<(String, String)> {
        vec![
            ("User-Agent".to_owned(), self.0.to_owned()),
            ("X-Unlisted".to_owned(), "1".to_owned()),
        ]
    }
    fn cookies(&self) -> Vec<(String, String)> {
        Vec::new()
    }
    fn query_params(&self) -> Vec<(String, String)> {
        Vec::new()
    }
    fn client_ip(&self) -> Option<String> {
        None
    }
    fn is_https(&self) -> bool {
        true
    }
}

/// An engine built while the cloud was unreachable, which can be reached from
/// now on.
fn recovered(cloud: &Arc<Cloud>) -> Arc<CloudRequestEngine> {
    let engine = CloudRequestEngine::builder()
        .resource_key("test-resource-key")
        .endpoint("https://cloud.example.test/api/v4/")
        .http_client(cloud.clone())
        .cache(Arc::new(Kept::default()))
        .build()
        .expect("an unreachable cloud does not fail the build");
    cloud.reachable.store(true, Ordering::SeqCst);
    Arc::new(engine)
}

/// A web pipeline holding the engine.
fn web_pipeline(engine: Arc<CloudRequestEngine>) -> WebPipeline {
    WebPipeline::build(vec![engine], WebIntegrationOptions::default()).expect("web pipeline builds")
}

/// A flow data with the evidence a web integration builds for a request from
/// the browser with this User-Agent.
fn flow_data(pipeline: &Arc<Pipeline>, user_agent: &'static str) -> FlowData {
    let evidence = build_evidence(&Request(user_agent), pipeline.evidence_key_filter());
    pipeline.create_flow_data_with(evidence)
}

#[test]
fn the_first_request_sends_what_the_service_accepts() {
    let cloud = Arc::new(Cloud::default());
    let web = web_pipeline(recovered(&cloud));

    let mut data = flow_data(web.pipeline(), "UA-1");
    data.process().expect("process errors are suppressed");

    assert_eq!(cloud.sent("user-agent"), [Some("UA-1".to_owned())]);
    // A header the service does not list is left out, as it is on every
    // later request.
    assert_eq!(cloud.sent("x-unlisted"), [None]);
}

#[test]
fn a_request_built_before_another_one_recovers_sends_what_the_service_accepts() {
    let cloud = Arc::new(Cloud::default());
    // With no session id to make each request its own, the engine keeps
    // responses.
    let pipeline = Pipeline::builder()
        .add_element(recovered(&cloud))
        .build()
        .expect("pipeline builds");

    // Both are built before either finds the accepted keys. The second is
    // processed when they are known, and is not given the first one's stored
    // response.
    let mut first = flow_data(&pipeline, "UA-1");
    let mut second = flow_data(&pipeline, "UA-2");
    first.process().expect("the first request succeeds");
    second.process().expect("the second request succeeds");

    assert_eq!(
        cloud.sent("user-agent"),
        [Some("UA-1".to_owned()), Some("UA-2".to_owned())]
    );
}

#[test]
fn a_fetched_first_request_sends_what_the_service_accepts() {
    let cloud = Arc::new(Cloud::default());
    let engine = recovered(&cloud);
    let web = web_pipeline(engine.clone());

    let mut data = flow_data(web.pipeline(), "UA-1");
    // The blocking client finishes the future in one poll.
    let mut fetch = std::pin::pin!(engine.fetch(&mut data));
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    assert!(fetch.as_mut().poll(&mut context).is_ready());

    assert_eq!(cloud.sent("user-agent"), [Some("UA-1".to_owned())]);
}

#[test]
fn evidence_already_there_is_kept() {
    let cloud = Arc::new(Cloud::default());
    let web = web_pipeline(recovered(&cloud));

    let mut data = flow_data(web.pipeline(), "UA-1");
    data.add_evidence("header.user-agent", "Set by the application");
    data.process().expect("process errors are suppressed");

    assert_eq!(
        cloud.sent("user-agent"),
        [Some("Set by the application".to_owned())]
    );
}
