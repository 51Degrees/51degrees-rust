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

//! What the client-side endpoints say of caching where a request carried a
//! value that an element accepts and the evidence does not hold. That happens
//! where an element learns its accepted keys while it processes the request,
//! as the cloud request engine does after the service could not be reached.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use fiftyone_cloud_request_engine::{
    CloudHttpClient, CloudHttpRequest, CloudHttpResponse, CloudRequestEngine,
};
use fiftyone_pipeline_core::{
    EvidenceKeyFilter, EvidenceKeyFilterWhitelist, FlowData, FlowElement, PropertyMetaData, Result,
};
use fiftyone_pipeline_web::{
    build_evidence, serve_if_none_match, serve_javascript, serve_json, RequestData,
    WebIntegrationOptions, WebPipeline, WebResponse,
};

/// A cloud service that lists three evidence keys, once it can be reached.
#[derive(Default)]
struct Cloud {
    up: AtomicBool,
}

impl CloudHttpClient for Cloud {
    fn send(&self, request: &CloudHttpRequest) -> std::result::Result<CloudHttpResponse, String> {
        if !self.up.load(Ordering::SeqCst) {
            return Err("the service cannot be reached".to_owned());
        }
        let body = if request.url.contains("evidencekeys") {
            r#"["header.x-listed","query.listed","cookie.listed"]"#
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

#[derive(Default)]
struct Request {
    header: Option<&'static str>,
    cookie: Option<&'static str>,
    query: Option<&'static str>,
    form: Option<&'static str>,
    if_none_match: Option<String>,
}

/// One value under `name`, if the request has the name.
fn named(name: Option<&str>) -> Vec<(String, String)> {
    name.map(|name| (name.to_owned(), "value".to_owned()))
        .into_iter()
        .collect()
}

impl RequestData for Request {
    fn headers(&self) -> Vec<(String, String)> {
        let mut headers = named(self.header);
        headers.push(("Host".to_owned(), "publisher.example.test".to_owned()));
        headers.extend(
            self.if_none_match
                .iter()
                .map(|tag| ("If-None-Match".to_owned(), tag.clone())),
        );
        headers
    }
    fn cookies(&self) -> Vec<(String, String)> {
        named(self.cookie)
    }
    fn query_params(&self) -> Vec<(String, String)> {
        named(self.query)
    }
    fn form_params(&self) -> Vec<(String, String)> {
        named(self.form)
    }
    fn client_ip(&self) -> Option<String> {
        None
    }
    fn is_https(&self) -> bool {
        true
    }
}

/// A web pipeline whose cloud request engine was built while the service
/// could not be reached, and which can be reached now.
fn web_pipeline() -> WebPipeline {
    let cloud = Arc::new(Cloud::default());
    let engine = CloudRequestEngine::builder()
        .resource_key("test-resource-key")
        .endpoint("https://cloud.example.test/api/v4/")
        .http_client(cloud.clone())
        .build()
        .expect("engine builds");
    cloud.up.store(true, Ordering::SeqCst);
    WebPipeline::build(vec![Arc::new(engine)], WebIntegrationOptions::default())
        .expect("web pipeline builds")
}

fn flow_data(web: &WebPipeline, request: &Request) -> FlowData {
    let evidence = build_evidence(request, web.pipeline().evidence_key_filter());
    web.pipeline().create_flow_data_with(evidence)
}

/// The script and the JSON for `request`, processed as an adapter does.
fn served(web: &WebPipeline, request: &Request) -> [WebResponse; 2] {
    let mut data = flow_data(web, request);
    data.process().expect("process errors are suppressed");
    assert!(data.errors().is_empty(), "{:?}", data.errors());
    let options = web.endpoint_options();
    [
        serve_javascript(&data, request, &options),
        serve_json(&data, request, &options),
    ]
}

/// The two may be kept and confirmed later.
fn assert_cached(responses: &[WebResponse; 2], request: &str) {
    for response in responses {
        assert_eq!(response.status, WebResponse::STATUS_OK, "{request}");
        assert_eq!(
            response.header("Cache-Control"),
            Some("private, max-age=1800"),
            "{request}"
        );
        assert!(response.header("ETag").is_some(), "{request}");
    }
}

/// The two are given in full, may not be kept and have no tag to confirm.
fn assert_not_cached(responses: &[WebResponse; 2], request: &str) {
    for response in responses {
        assert_eq!(response.status, WebResponse::STATUS_OK, "{request}");
        assert_eq!(
            response.header("Cache-Control"),
            Some("private, no-cache"),
            "{request}"
        );
        assert_eq!(response.header("ETag"), None, "{request}");
    }
}

/// A value the request carried, whose key the engine learned only while it
/// processed that request, is not in the evidence. Neither response is kept
/// then, and the same request is answered in full, and kept, from then on.
#[test]
fn a_response_that_lacks_an_accepted_value_of_the_request_is_not_cached() {
    for (from, request) in [
        (
            "header",
            Request {
                header: Some("X-Listed"),
                ..Request::default()
            },
        ),
        (
            "cookie",
            Request {
                cookie: Some("Listed"),
                ..Request::default()
            },
        ),
        (
            "query",
            Request {
                query: Some("listed"),
                ..Request::default()
            },
        ),
        (
            "form",
            Request {
                form: Some("listed"),
                ..Request::default()
            },
        ),
    ] {
        let web = web_pipeline();
        assert_not_cached(&served(&web, &request), from);
        assert_cached(&served(&web, &request), from);
    }
}

/// The request that gets the list is cached as any other where the evidence
/// holds every value of it that an element accepts.
#[test]
fn a_response_to_a_request_that_lost_nothing_is_cached() {
    let web = web_pipeline();
    assert_cached(&served(&web, &Request::default()), "gets the list");
    assert_cached(&served(&web, &Request::default()), "with the list known");
}

/// A value whose key no element accepts changes neither the caching nor the
/// tag, before the list is known or after it.
#[test]
fn a_value_no_element_accepts_changes_nothing() {
    let plain = Request::default();
    let other = Request {
        header: Some("X-Other"),
        cookie: Some("other"),
        query: Some("other"),
        form: Some("another"),
        ..Request::default()
    };
    let web = web_pipeline();
    let first = served(&web, &other);
    let second = served(&web, &other);
    let without = served(&web, &plain);
    for responses in [&first, &second, &without] {
        assert_cached(responses, "no element accepts it");
        assert_eq!(responses[0].header("ETag"), without[0].header("ETag"));
    }
}

/// An element that does not know the keys it accepts until it is told that it
/// does, and fails at nothing meanwhile.
#[derive(Default)]
struct Learning {
    learned: AtomicBool,
    accepted: EvidenceKeyFilterWhitelist,
}

impl FlowElement for Learning {
    fn process(&self, _: &mut FlowData) -> Result<()> {
        Ok(())
    }
    fn data_key(&self) -> &str {
        "learning"
    }
    fn evidence_key_filter(&self) -> &dyn EvidenceKeyFilter {
        &self.accepted
    }
    fn is_evidence_key_filter_complete(&self) -> bool {
        self.learned.load(Ordering::SeqCst)
    }
    fn properties(&self) -> &[PropertyMetaData] {
        &[]
    }
}

/// While an element does not know the keys it accepts nothing is cached, and
/// nothing is confirmed, not even a tag that the same evidence was given.
#[test]
fn nothing_is_cached_or_confirmed_while_accepted_keys_are_not_known() {
    let element = Arc::new(Learning::default());
    let web = WebPipeline::build(vec![element.clone()], WebIntegrationOptions::default())
        .expect("web pipeline builds");
    let request = Request::default();
    element.learned.store(true, Ordering::SeqCst);
    let known = served(&web, &request);
    assert_cached(&known, "keys known");
    element.learned.store(false, Ordering::SeqCst);
    for if_none_match in [None, known[0].header("ETag"), Some("*")] {
        let request = Request {
            if_none_match: if_none_match.map(str::to_owned),
            ..Request::default()
        };
        let options = web.endpoint_options();
        assert!(serve_if_none_match(&flow_data(&web, &request), &request, &options).is_none());
        assert_not_cached(&served(&web, &request), "keys not known");
    }
}

/// A tag given to a response made without a value does not confirm a response
/// to a request that carried the value and lost it.
#[test]
fn a_response_that_lacks_an_accepted_value_is_not_confirmed() {
    let web = web_pipeline();
    let mut request = Request {
        query: Some("listed"),
        ..Request::default()
    };
    let mut data = flow_data(&web, &request);
    // The tag of the same evidence, from a request without the value.
    let [without, _] = served(&web, &Request::default());
    request.if_none_match = without.header("ETag").map(str::to_owned);
    assert!(request.if_none_match.is_some());
    let options = web.endpoint_options();
    assert!(serve_if_none_match(&data, &request, &options).is_none());
    data.process().expect("process errors are suppressed");
    let responses = [
        serve_javascript(&data, &request, &options),
        serve_json(&data, &request, &options),
    ];
    assert_not_cached(&responses, "the value is lost");
}

/// A script that holds everything is confirmed by a `304`, before the request
/// is processed and after it.
#[test]
fn a_whole_response_is_still_confirmed() {
    let web = web_pipeline();
    let request = Request {
        query: Some("listed"),
        ..Request::default()
    };
    served(&web, &request);
    let [script, _] = served(&web, &request);
    let again = Request {
        if_none_match: script.header("ETag").map(str::to_owned),
        ..request
    };
    assert!(again.if_none_match.is_some());
    let confirmed = serve_if_none_match(&flow_data(&web, &again), &again, &web.endpoint_options())
        .expect("the tag matches");
    let [script, json] = served(&web, &again);
    for response in [confirmed, script, json] {
        assert_eq!(response.status, WebResponse::STATUS_NOT_MODIFIED);
        assert_eq!(response.header("ETag"), again.if_none_match.as_deref());
    }
}
