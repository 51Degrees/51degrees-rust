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
//! the accepted keys are known. The engine sends the values it lacks and
//! leaves it as it is.

use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

use fiftyone_caching::{Cache, PutCache};
use fiftyone_cloud_request_engine::{
    human_confidence, AsyncCloudHttpClient, CloudHttpClient, CloudHttpRequest, CloudHttpResponse,
    CloudRequestEngine, HumanConfidence, LocalBoxFuture,
};
use fiftyone_pipeline_core::{
    Evidence, EvidenceKeyFilter, EvidenceKeyFilterWhitelist, FlowData, FlowElement, Pipeline,
    PropertyMetaData, Result as PipelineResult,
};
use fiftyone_pipeline_web::{build_evidence, RequestData, WebIntegrationOptions, WebPipeline};

/// A cloud whose discovery requests fail until `reachable` is set, and which
/// keeps the form of every data request.
#[derive(Default)]
struct Cloud {
    reachable: AtomicBool,
    forms: Mutex<Vec<Vec<(String, String)>>>,
    /// Given in place of the usual answer to a data request.
    answer: Mutex<Option<String>>,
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
        let answer = self.answer.lock().unwrap().clone();
        let body = if request.url.contains("evidencekeys") {
            r#"["header.user-agent","header.accept-language","query.values","query.h2",
                "query.humanconfidence","query.license-key","server.client-ip"]"#
        } else if request.url.contains("accessibleproperties") {
            r#"{"Products":{}}"#
        } else {
            self.forms.lock().unwrap().push(request.form.clone());
            answer
                .as_deref()
                .unwrap_or(r#"{"device":{"ismobile":true}}"#)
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

/// The same cloud behind an asynchronous client, which waits once before each
/// answer.
struct AsyncCloud(Arc<Cloud>);

impl AsyncCloudHttpClient for AsyncCloud {
    fn send<'a>(
        &'a self,
        request: &'a CloudHttpRequest,
    ) -> LocalBoxFuture<'a, Result<CloudHttpResponse, String>> {
        let mut waited = false;
        Box::pin(std::future::poll_fn(move |context| {
            if waited {
                return Poll::Ready(self.0.send(request));
            }
            waited = true;
            context.waker().wake_by_ref();
            Poll::Pending
        }))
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

/// A request from the browser with this User-Agent and query string.
struct Request(&'static str, Vec<(String, String)>);

impl RequestData for Request {
    fn headers(&self) -> Vec<(String, String)> {
        vec![
            ("User-Agent".to_owned(), self.0.to_owned()),
            ("Accept-Language".to_owned(), "en-GB".to_owned()),
            ("X-Unlisted".to_owned(), "1".to_owned()),
        ]
    }
    fn cookies(&self) -> Vec<(String, String)> {
        Vec::new()
    }
    fn query_params(&self) -> Vec<(String, String)> {
        self.1.clone()
    }
    fn client_ip(&self) -> Option<String> {
        Some("192.0.2.1".to_owned())
    }
    fn is_https(&self) -> bool {
        true
    }
}

/// An engine built with the cloud as it is now, reachable or not.
fn engine(cloud: &Arc<Cloud>) -> Arc<CloudRequestEngine> {
    let engine = CloudRequestEngine::builder()
        .resource_key("test-resource-key")
        .endpoint("https://cloud.example.test/api/v4/")
        .http_client(cloud.clone())
        .cache(Arc::new(Kept::default()))
        .build()
        .expect("an unreachable cloud does not fail the build");
    Arc::new(engine)
}

/// An engine built while the cloud was unreachable, which can be reached from
/// now on.
fn recovered(cloud: &Arc<Cloud>) -> Arc<CloudRequestEngine> {
    let engine = engine(cloud);
    cloud.reachable.store(true, Ordering::SeqCst);
    engine
}

/// A web pipeline holding the engine.
fn web_pipeline(engine: Arc<CloudRequestEngine>) -> WebPipeline {
    WebPipeline::build(vec![engine], WebIntegrationOptions::default()).expect("web pipeline builds")
}

/// A pipeline holding the engine alone. With no session id to make each
/// request its own, the engine keeps responses.
fn pipeline(engine: Arc<CloudRequestEngine>) -> Arc<Pipeline> {
    Pipeline::builder()
        .add_element(engine)
        .build()
        .expect("pipeline builds")
}

/// A flow data with the evidence a web integration builds for a request from
/// the browser with this User-Agent.
fn flow_data(pipeline: &Arc<Pipeline>, user_agent: &'static str) -> FlowData {
    flow_data_with_query(pipeline, user_agent, &[])
}

/// As [`flow_data`], for a request with these query string parameters.
fn flow_data_with_query(
    pipeline: &Arc<Pipeline>,
    user_agent: &'static str,
    query: &[(&str, &str)],
) -> FlowData {
    let query = query
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect();
    let evidence = build_evidence(&Request(user_agent, query), pipeline.evidence_key_filter());
    pipeline.create_flow_data_with(evidence)
}

/// The keys and values of the evidence as it is now.
fn evidence(data: &FlowData) -> Vec<(String, String)> {
    data.evidence()
        .iter()
        .map(|(key, value)| (key.to_owned(), value.to_owned()))
        .collect()
}

/// Drive the future to its end on this thread. The clients here never wait
/// for anything else, so polling again is enough.
fn block_on<F: Future>(future: F) -> F::Output {
    let mut future = std::pin::pin!(future);
    let mut context = Context::from_waker(Waker::noop());
    loop {
        if let Poll::Ready(output) = future.as_mut().poll(&mut context) {
            return output;
        }
    }
}

/// An element that does nothing, to run beside the engine.
#[derive(Default)]
struct Idle(EvidenceKeyFilterWhitelist);

impl FlowElement for Idle {
    fn process(&self, _: &mut FlowData) -> PipelineResult<()> {
        Ok(())
    }
    fn data_key(&self) -> &str {
        "idle"
    }
    fn evidence_key_filter(&self) -> &dyn EvidenceKeyFilter {
        &self.0
    }
    fn properties(&self) -> &[PropertyMetaData] {
        &[]
    }
}

#[test]
fn the_first_request_sends_what_the_service_accepts() {
    let cloud = Arc::new(Cloud::default());
    let pipeline = pipeline(recovered(&cloud));

    let mut data = flow_data(&pipeline, "UA-1");
    let built = evidence(&data);
    data.process().expect("the first request succeeds");

    assert_eq!(cloud.sent("user-agent"), [Some("UA-1".to_owned())]);
    assert_eq!(cloud.sent("client-ip"), [Some("192.0.2.1".to_owned())]);
    // A header the service does not list is left out, as it is on every
    // later request.
    assert_eq!(cloud.sent("x-unlisted"), [None]);
    assert_eq!(evidence(&data), built, "the evidence is as it was built");
}

#[test]
fn the_first_request_of_a_web_pipeline_sends_what_the_service_accepts() {
    let cloud = Arc::new(Cloud::default());
    let web = web_pipeline(recovered(&cloud));

    let mut data = flow_data(web.pipeline(), "UA-1");
    data.process().expect("process errors are suppressed");

    assert_eq!(cloud.sent("user-agent"), [Some("UA-1".to_owned())]);
}

#[test]
fn a_fetched_first_request_sends_what_the_service_accepts() {
    let cloud = Arc::new(Cloud::default());
    let engine = recovered(&cloud);
    let pipeline = pipeline(engine.clone());

    let mut data = flow_data(&pipeline, "UA-1");
    let built = evidence(&data);
    block_on(engine.fetch(&mut data));

    assert_eq!(cloud.sent("user-agent"), [Some("UA-1".to_owned())]);
    assert_eq!(evidence(&data), built, "the evidence is as it was built");
}

#[test]
fn a_first_request_through_an_asynchronous_client_sends_what_the_service_accepts() {
    let cloud = Arc::new(Cloud::default());
    let engine = block_on(
        CloudRequestEngine::builder()
            .resource_key("test-resource-key")
            .endpoint("https://cloud.example.test/api/v4/")
            .async_http_client(Arc::new(AsyncCloud(cloud.clone())))
            .build_async(),
    )
    .expect("an unreachable cloud does not fail the build");
    let engine = Arc::new(engine);
    cloud.reachable.store(true, Ordering::SeqCst);
    let pipeline = pipeline(engine.clone());

    let mut data = flow_data(&pipeline, "UA-1");
    let built = evidence(&data);
    block_on(engine.fetch(&mut data));
    data.process()
        .expect("processing uses the answer fetch received");

    assert_eq!(cloud.sent("user-agent"), [Some("UA-1".to_owned())]);
    assert_eq!(evidence(&data), built, "the evidence is as it was built");
}

#[test]
fn an_engine_in_a_parallel_group_sends_what_the_service_accepts() {
    let cloud = Arc::new(Cloud::default());
    let group: [Arc<dyn FlowElement>; 2] = [recovered(&cloud), Arc::new(Idle::default())];
    let pipeline = Pipeline::builder()
        .add_parallel_elements(group)
        .build()
        .expect("pipeline builds");

    let mut data = flow_data(&pipeline, "UA-1");
    let built = evidence(&data);
    data.process().expect("the first request succeeds");

    assert_eq!(cloud.sent("user-agent"), [Some("UA-1".to_owned())]);
    assert_eq!(evidence(&data), built, "the evidence is as it was built");
}

#[test]
fn a_value_taken_from_the_request_goes_through_the_same_rules() {
    let cloud = Arc::new(Cloud::default());
    let pipeline = pipeline(recovered(&cloud));

    // The service lists `query.values`, and the engine alone writes that
    // field.
    let mut data = flow_data_with_query(&pipeline, "UA-1", &[("values", "left-out")]);
    data.process().expect("the first request succeeds");

    assert_eq!(cloud.sent("user-agent"), [Some("UA-1".to_owned())]);
    assert_eq!(cloud.sent("values"), [None]);
}

#[test]
fn requests_built_before_the_keys_were_known_share_no_stored_response() {
    let cloud = Arc::new(Cloud::default());
    let pipeline = pipeline(recovered(&cloud));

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
fn a_response_stored_for_no_evidence_is_not_given_to_a_web_request() {
    let cloud = Arc::new(Cloud::default());
    let pipeline = pipeline(recovered(&cloud));

    // The web request's evidence, built before the keys are known, holds
    // none of them, as the evidence of the other two does.
    let mut web = flow_data(&pipeline, "UA-1");
    for _ in 0..2 {
        let mut empty = pipeline.create_flow_data_with(Evidence::default());
        empty
            .process()
            .expect("a request with no evidence succeeds");
    }
    assert_eq!(
        cloud.sent("user-agent"),
        [None],
        "the second is given the first one's stored response"
    );
    web.process().expect("the web request succeeds");

    assert_eq!(cloud.sent("user-agent"), [None, Some("UA-1".to_owned())]);
}

#[test]
fn a_request_built_after_the_keys_are_known_is_cached() {
    let cloud = Arc::new(Cloud::default());
    let pipeline = pipeline(recovered(&cloud));

    for user_agent in ["UA-1", "UA-2", "UA-2"] {
        let mut data = flow_data(&pipeline, user_agent);
        data.process().expect("the request succeeds");
    }

    assert_eq!(
        cloud.sent("user-agent"),
        [Some("UA-1".to_owned()), Some("UA-2".to_owned())]
    );
}

#[test]
fn a_visitors_transport_values_in_the_request_keep_it_out_of_the_cache() {
    let cloud = Arc::new(Cloud::default());
    let pipeline = pipeline(recovered(&cloud));

    let query = [("h2", "settings")];
    let mut first = flow_data_with_query(&pipeline, "UA-1", &query);
    let mut second = flow_data_with_query(&pipeline, "UA-1", &query);
    first.process().expect("the first request succeeds");
    second.process().expect("the second request succeeds");

    let settings = Some("settings".to_owned());
    assert_eq!(cloud.sent("h2"), [settings.clone(), settings]);
}

/// What the engine sends as the language for three requests whose evidence
/// is built with a filter that accepts the User-Agent alone.
fn languages_with_a_filter_for_the_user_agent(
    cloud: &Arc<Cloud>,
    engine: Arc<CloudRequestEngine>,
) -> Vec<Option<String>> {
    let pipeline = pipeline(engine);
    let filter = EvidenceKeyFilterWhitelist::new(["header.user-agent"]);
    for user_agent in ["UA-1", "UA-2", "UA-3"] {
        let evidence = build_evidence(&Request(user_agent, Vec::new()), &filter);
        let mut data = pipeline.create_flow_data_with(evidence);
        data.process().expect("the request succeeds");
    }
    cloud.sent("accept-language")
}

#[test]
fn a_value_left_out_by_a_filter_of_your_own_is_not_sent() {
    let reachable = Arc::new(Cloud::default());
    reachable.reachable.store(true, Ordering::SeqCst);
    let built_with_the_keys = engine(&reachable);
    let deferred = Arc::new(Cloud::default());
    let built_without = recovered(&deferred);

    let none = [None, None, None];
    assert_eq!(
        languages_with_a_filter_for_the_user_agent(&reachable, built_with_the_keys),
        none
    );
    assert_eq!(
        languages_with_a_filter_for_the_user_agent(&deferred, built_without),
        none
    );
}

#[test]
fn evidence_says_whether_the_keys_were_known_when_it_was_built() {
    let cloud = Arc::new(Cloud::default());
    let pipeline = pipeline(recovered(&cloud));

    let mut first = flow_data(&pipeline, "UA-1");
    assert!(!first.evidence().keys_known());
    first.process().expect("the first request succeeds");

    assert!(flow_data(&pipeline, "UA-2").evidence().keys_known());
    assert!(!first.evidence().keys_known());
    assert!(Evidence::default().keys_known());
}

#[test]
fn a_response_that_names_a_license_key_in_the_first_request_is_not_stored() {
    let cloud = Arc::new(Cloud::default());
    let pipeline = pipeline(recovered(&cloud));
    *cloud.answer.lock().unwrap() =
        Some(r#"{"device":{"ismobile":true},"warnings":["ABCDEFGHJKLMNPQR is old."]}"#.to_owned());

    let query = [("license-key", "ABCDEFGHJKLMNPQR")];
    let mut first = flow_data_with_query(&pipeline, "UA-1", &query);
    let mut second = flow_data_with_query(&pipeline, "UA-1", &query);
    first.process().expect("the first request succeeds");
    second.process().expect("the second request succeeds");

    let user_agent = Some("UA-1".to_owned());
    assert_eq!(cloud.sent("user-agent"), [user_agent.clone(), user_agent]);
}

#[test]
fn a_value_in_the_evidence_is_sent_rather_than_the_requests() {
    let cloud = Arc::new(Cloud::default());
    let pipeline = pipeline(recovered(&cloud));

    let mut data = flow_data(&pipeline, "UA-1");
    data.add_evidence("header.user-agent", "Set by the application");
    data.process().expect("the first request succeeds");

    assert_eq!(
        cloud.sent("user-agent"),
        [Some("Set by the application".to_owned())]
    );
    // What the evidence lacks still comes from the request.
    assert_eq!(cloud.sent("accept-language"), [Some("en-GB".to_owned())]);
}

#[test]
fn a_license_key_in_the_first_request_is_left_out_of_an_error() {
    let cloud = Arc::new(Cloud::default());
    let pipeline = pipeline(recovered(&cloud));
    *cloud.answer.lock().unwrap() =
        Some(r#"{"errors":["ABCDEFGHJKLMNPQR isn't valid here."]}"#.to_owned());

    let query = [("license-key", "ABCDEFGHJKLMNPQR")];
    let mut data = flow_data_with_query(&pipeline, "UA-1", &query);
    let error = data
        .process()
        .expect_err("the service gave an error")
        .to_string();

    assert!(error.contains("isn't valid here."), "{error}");
    assert!(!error.contains("ABCDEFGHJKLMNPQR"), "{error}");
}

#[test]
fn a_sealed_result_with_the_first_request_gives_the_two_properties() {
    let cloud = Arc::new(Cloud::default());
    let pipeline = pipeline(recovered(&cloud));

    let query = [("humanconfidence", "sealed")];
    let mut data = flow_data_with_query(&pipeline, "UA-1", &query);
    data.process().expect("the first request succeeds");

    // The engine has no License Key, so nothing redeems it.
    assert_eq!(cloud.sent("humanconfidence"), [None]);
    let properties = human_confidence(&data).expect("the request carries a sealed result");
    assert_eq!(properties.human_confidence(), HumanConfidence::Medium);
}

#[test]
fn a_sealed_result_gives_the_two_properties_before_the_keys_are_known() {
    let cloud = Arc::new(Cloud::default());
    let pipeline = pipeline(engine(&cloud));

    // The cloud still cannot be reached, so discovery fails again.
    let mut data = flow_data_with_query(&pipeline, "UA-1", &[("humanconfidence", "sealed")]);
    assert!(data.process().is_err());

    let properties = human_confidence(&data).expect("the request carries a sealed result");
    assert_eq!(properties.human_confidence(), HumanConfidence::Medium);
}

#[test]
fn an_engine_built_with_the_keys_sends_only_the_evidence() {
    let cloud = Arc::new(Cloud::default());
    cloud.reachable.store(true, Ordering::SeqCst);
    let pipeline = pipeline(engine(&cloud));

    let request = Evidence::builder().add("header.User-Agent", "UA-1").build();
    let mut data =
        pipeline.create_flow_data_with(Evidence::builder().http_request(request).build());
    data.process().expect("the request succeeds");

    assert_eq!(cloud.sent("user-agent"), [None]);
}
