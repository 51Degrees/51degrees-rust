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

//! The server route of the browser tests. A server runs a web pipeline with
//! a cloud request engine, serves the page the script the JavaScript builder
//! writes, and takes the browser's answers back on the JSON endpoint. Each
//! iteration must reach the cloud with the session id, the sequence and the
//! browser's answers, and a server must be able to give the visitor's IP
//! address, JA4 and HTTP/2 settings as query parameters.
//!
//! The browser test answers arrive under a `51D_` name that changes with
//! each script, so the service cannot list it among its evidence keys. These
//! tests answer the discovery request with the list the service gives today,
//! which names none of them.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use fiftyone_caching::{Cache, PutCache};
use fiftyone_cloud_request_engine::{
    CloudHttpClient, CloudHttpRequest, CloudHttpResponse, CloudRequestEngine, DerivedCloudEngine,
    DERIVED_DATA_KEY,
};
use fiftyone_pipeline_core::FlowData;
use fiftyone_pipeline_web::{
    build_evidence, serve_javascript, RequestData, WebIntegrationOptions, WebPipeline,
};

/// The evidence keys the service lists today that these tests rely on. The
/// session id, the sequence and the browser test answers are not among them.
const EVIDENCE_KEYS: &str = r#"["header.user-agent","query.user-agent","server.client-ip",
    "query.client-ip","header.client-ip","query.ja4","header.ja4","server.ja4",
    "query.h2","header.h2","server.h2","query.humanconfidence","query.transaction"]"#;

/// A scrambled script's answer name, as a browser sends it back.
const ANSWER_NAME: &str = "51D_q7Hx2b";

/// A second made-up answer name, sent as a cookie.
const SECOND_ANSWER_NAME: &str = "51D_W4tL8n";

/// The answers a browser sends, in the compressed form.
const ANSWERS: &str = "3z|eJzLSM3JyQcABiwCFQ";

/// Evidence keys that a request leaves out even where the service lists them.
const LEFT_OUT_KEYS: &str = r#"["header.user-agent","header.cookie","cookie.name",
    "server.request-path","server.request-query"]"#;

/// A transport that records each data request and answers with an empty
/// device, or with the body given. It lists [`EVIDENCE_KEYS`], or the keys
/// given.
#[derive(Default)]
struct Cloud {
    sent: Mutex<Vec<CloudHttpRequest>>,
    answer: Option<&'static str>,
    keys: Option<&'static str>,
}

impl Cloud {
    /// How many data requests were sent.
    fn sent(&self) -> usize {
        self.sent.lock().unwrap().len()
    }

    /// The form of the last data request.
    fn last_form(&self) -> Vec<(String, String)> {
        self.sent
            .lock()
            .unwrap()
            .last()
            .expect("a data request was sent")
            .form
            .clone()
    }
}

impl CloudHttpClient for Cloud {
    fn send(&self, request: &CloudHttpRequest) -> Result<CloudHttpResponse, String> {
        let body = if request.url.contains("evidencekeys") {
            self.keys.unwrap_or(EVIDENCE_KEYS)
        } else if request.url.contains("accessibleproperties") {
            r#"{"Products":{}}"#
        } else {
            self.sent.lock().unwrap().push(request.clone());
            self.answer.unwrap_or(r#"{"device":{}}"#)
        };
        Ok(CloudHttpResponse {
            status: 200,
            body: body.to_owned(),
            retry_after: None,
        })
    }
}

/// A web request as an adapter gives it.
#[derive(Default)]
struct Request {
    cookies: Vec<(String, String)>,
    query: Vec<(String, String)>,
    form: Vec<(String, String)>,
    /// The Cookie header.
    cookie_header: Option<&'static str>,
    /// The path and query string of the request line.
    target: Option<&'static str>,
}

impl RequestData for Request {
    fn headers(&self) -> Vec<(String, String)> {
        let mut headers = pairs(&[
            ("User-Agent", "Mozilla/5.0"),
            ("Host", "publisher.example.test"),
        ]);
        headers.extend(
            self.cookie_header
                .map(|value| ("Cookie".to_owned(), value.to_owned())),
        );
        headers
    }
    fn cookies(&self) -> Vec<(String, String)> {
        self.cookies.clone()
    }
    fn query_params(&self) -> Vec<(String, String)> {
        self.query.clone()
    }
    fn form_params(&self) -> Vec<(String, String)> {
        self.form.clone()
    }
    fn client_ip(&self) -> Option<String> {
        // The connection the publisher's server terminates.
        Some("10.0.0.9".to_owned())
    }
    fn is_https(&self) -> bool {
        true
    }
    fn method(&self) -> Option<String> {
        self.target.map(|_| "POST".to_owned())
    }
    fn request_target(&self) -> Option<String> {
        self.target.map(str::to_owned)
    }
}

fn pairs(values: &[(&str, &str)]) -> Vec<(String, String)> {
    values
        .iter()
        .map(|(n, v)| ((*n).to_owned(), (*v).to_owned()))
        .collect()
}

/// The value of a form field, or `None` when the form has none.
fn field<'a>(form: &'a [(String, String)], name: &str) -> Option<&'a str> {
    form.iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

/// A response cache, as a short-lived host supplies one.
#[derive(Default)]
struct Stored(Mutex<HashMap<String, String>>);

impl Cache<String, String> for Stored {
    fn get(&self, key: &String) -> Option<String> {
        self.0.lock().unwrap().get(key).cloned()
    }
    fn len(&self) -> usize {
        self.0.lock().unwrap().len()
    }
}

impl PutCache<String, String> for Stored {
    fn put(&self, key: String, value: String) {
        self.0.lock().unwrap().insert(key, value);
    }
}

fn web_pipeline(cloud: Arc<Cloud>) -> WebPipeline {
    web_pipeline_with(cloud, None)
}

fn web_pipeline_with(cloud: Arc<Cloud>, cache: Option<Arc<Stored>>) -> WebPipeline {
    let mut builder = CloudRequestEngine::builder()
        .resource_key("test-resource-key")
        .license_key("test-license-key")
        .endpoint("https://cloud.example.test/api/v4/")
        .http_client(cloud);
    if let Some(cache) = cache {
        builder = builder.cache(cache);
    }
    let engine = builder.build().expect("engine builds");
    WebPipeline::build(vec![Arc::new(engine)], WebIntegrationOptions::default())
        .expect("web pipeline builds")
}

/// Process one request through the web pipeline as an adapter does.
fn process(web: &WebPipeline, request: &Request) -> FlowData {
    let evidence = build_evidence(request, web.pipeline().evidence_key_filter());
    let mut data = web.pipeline().create_flow_data_with(evidence);
    data.process().expect("process errors are suppressed");
    data
}

#[test]
fn every_iteration_reaches_the_cloud_with_the_session_sequence_and_answers() {
    let cloud = Arc::new(Cloud::default());
    let web = web_pipeline(cloud.clone());

    // The page. The server supplies the visitor's address, JA4 and HTTP/2
    // settings as query parameters.
    let page = Request {
        query: pairs(&[
            ("client-ip", "203.0.113.7"),
            ("ja4", "t13d1516h2_8daaf6152771_02713d6af862"),
            ("h2", "1:65536;2:0;4:6291456;6:262144|15663105|0|m,a,s,p"),
        ]),
        ..Request::default()
    };
    let data = process(&web, &page);
    let first = cloud.last_form();
    let session_id = field(&first, "session-id")
        .expect("the first iteration sends a session id")
        .to_owned();
    assert!(!session_id.is_empty());
    assert_eq!(field(&first, "sequence"), Some("1"));
    assert_eq!(field(&first, "client-ip"), Some("203.0.113.7"));
    assert_eq!(
        field(&first, "ja4"),
        Some("t13d1516h2_8daaf6152771_02713d6af862")
    );
    assert_eq!(
        field(&first, "h2"),
        Some("1:65536;2:0;4:6291456;6:262144|15663105|0|m,a,s,p")
    );
    assert_eq!(field(&first, "license"), Some("test-license-key"));

    // The script the page is given carries the session id and the sequence,
    // and calls back to this server.
    let script = serve_javascript(&data, &page, &web.endpoint_options());
    let script = script.body_str().expect("a script body");
    // The script is minified, so only the values are looked for.
    assert!(
        script.contains(&session_id),
        "the script carries the session id"
    );
    assert!(
        script.contains("sequence:1"),
        "the script carries the sequence"
    );

    // The browser's answers come back on the JSON endpoint, in the form body
    // the script posts and in the cookie the browser tests write, with the
    // session id and sequence the script was given.
    let callback = Request {
        cookies: pairs(&[(ANSWER_NAME, ANSWERS), (SECOND_ANSWER_NAME, ANSWERS)]),
        query: pairs(&[
            ("client-ip", "203.0.113.7"),
            ("ja4", "t13d1516h2_8daaf6152771_02713d6af862"),
            ("h2", "1:65536;2:0;4:6291456;6:262144|15663105|0|m,a,s,p"),
        ]),
        form: pairs(&[
            (ANSWER_NAME, ANSWERS),
            ("session-id", &session_id),
            ("sequence", "1"),
        ]),
        ..Request::default()
    };
    process(&web, &callback);
    let second = cloud.last_form();
    assert_eq!(
        field(&second, "session-id"),
        Some(session_id.as_str()),
        "the same session id on the next iteration"
    );
    assert_eq!(field(&second, "sequence"), Some("2"));
    assert_eq!(
        field(&second, ANSWER_NAME),
        Some(ANSWERS),
        "the browser's answers reach the cloud: {second:?}"
    );
    assert_eq!(
        field(&second, SECOND_ANSWER_NAME),
        Some(ANSWERS),
        "the answers cookie reaches the cloud: {second:?}"
    );
    assert_eq!(field(&second, "client-ip"), Some("203.0.113.7"));
    assert_eq!(
        field(&second, "ja4"),
        Some("t13d1516h2_8daaf6152771_02713d6af862")
    );
}

#[test]
fn a_name_that_only_starts_like_an_answer_is_not_sent() {
    let cloud = Arc::new(Cloud::default());
    let web = web_pipeline(cloud.clone());
    let request = Request {
        cookies: pairs(&[("tracking", "1")]),
        form: pairs(&[("other", "value")]),
        ..Request::default()
    };
    process(&web, &request);
    let form = cloud.last_form();
    assert_eq!(field(&form, "tracking"), None, "{form:?}");
    assert_eq!(field(&form, "other"), None, "{form:?}");
}

/// A web request through the default web pipeline gives the cloud only what
/// the rules in the [specification](https://github.com/51Degrees/specifications/blob/3e83bc71b118402bc37299dd5de10366f23b1d05/pipeline-specification/pipeline-elements/cloud-request-engine.md#processing)
/// let through, even where the service lists more.
#[test]
fn a_web_request_gives_the_cloud_only_what_the_rules_let_through() {
    let cloud = Arc::new(Cloud {
        keys: Some(LEFT_OUT_KEYS),
        ..Cloud::default()
    });
    let web = web_pipeline(cloud.clone());
    let request = Request {
        cookies: pairs(&[("name", "cookie-left-out"), ("51D_name", "cookie-kept")]),
        query: pairs(&[("field", "query-left-out"), ("51D_field", "query-kept")]),
        form: pairs(&[
            ("posted", "posted-left-out"),
            ("51D_posted", "posted-kept"),
            ("session-id", "a-session"),
            ("sequence", "1"),
        ]),
        cookie_header: Some("name=header-left-out"),
        target: Some("/path-left-out?field=query-left-out"),
    };
    let data = process(&web, &request);
    // The web integration adds these, so it is the engine that leaves them out.
    for key in [
        "header.cookie",
        "cookie.name",
        "server.request-path",
        "server.request-query",
    ] {
        assert!(data.evidence().get(key).is_some(), "{key}");
    }
    let form = cloud.last_form();
    assert_eq!(field(&form, "user-agent"), Some("Mozilla/5.0"));
    assert_eq!(field(&form, "51D_name"), Some("cookie-kept"));
    assert_eq!(field(&form, "51D_field"), Some("query-kept"));
    assert_eq!(field(&form, "51D_posted"), Some("posted-kept"));
    assert_eq!(field(&form, "session-id"), Some("a-session"));
    for name in ["cookie", "request-path", "request-query"] {
        assert_eq!(field(&form, name), None, "{form:?}");
    }
    assert!(
        form.iter().all(|(_, value)| !value.contains("left-out")),
        "{form:?}"
    );
}

#[test]
fn a_response_cache_never_stands_in_for_an_iteration() {
    let cloud = Arc::new(Cloud::default());
    let cache = Arc::new(Stored::default());
    let web = web_pipeline_with(cloud.clone(), Some(cache.clone()));
    let supplied = [
        ("client-ip", "203.0.113.7"),
        ("ja4", "t13d1516h2_8daaf6152771_02713d6af862"),
    ];

    // The page, then two callbacks from the same session, the second with
    // the browser's answers. Each is a request of its own to the cloud,
    // whose answer depends on the session, the sequence and the visitor.
    process(
        &web,
        &Request {
            query: pairs(&supplied),
            ..Request::default()
        },
    );
    let session_id = field(&cloud.last_form(), "session-id").unwrap().to_owned();
    for (sequence, answers) in [("1", false), ("2", true)] {
        let mut form = pairs(&[("session-id", &session_id), ("sequence", sequence)]);
        if answers {
            form.extend(pairs(&[(ANSWER_NAME, ANSWERS)]));
        }
        process(
            &web,
            &Request {
                query: pairs(&supplied),
                form,
                ..Request::default()
            },
        );
    }
    assert_eq!(cloud.sent(), 3, "every iteration reaches the cloud");
    assert_eq!(cache.len(), 0, "no iteration's answer is stored");
}

#[test]
fn a_response_cache_still_serves_a_request_with_no_session() {
    let cloud = Arc::new(Cloud::default());
    let cache = Arc::new(Stored::default());
    let engine = CloudRequestEngine::builder()
        .resource_key("test-resource-key")
        .endpoint("https://cloud.example.test/api/v4/")
        .http_client(cloud.clone())
        .cache(cache.clone())
        .build()
        .expect("engine builds");
    let pipeline = fiftyone_pipeline_core::Pipeline::builder()
        .add_element(Arc::new(engine))
        .build()
        .expect("pipeline builds");
    for _ in 0..2 {
        let mut data = pipeline.create_flow_data_with(
            fiftyone_pipeline_core::Evidence::builder()
                .add("header.user-agent", "Mozilla/5.0")
                .build(),
        );
        data.process().expect("processes");
    }
    assert_eq!(
        cloud.sent(),
        1,
        "the second request is served from the cache"
    );
}

#[test]
fn a_response_cache_never_keeps_the_browser_tests_or_a_sealed_value() {
    for answer in [
        r#"{"device":{},"browserderived":{"k2mz9pjavascript":"run()"}}"#,
        r#"{"device":{},"derived":{"humanconfidence":"sealed","humanconfidencesource":"Active"}}"#,
    ] {
        let cloud = Arc::new(Cloud {
            answer: Some(answer),
            ..Cloud::default()
        });
        let cache = Arc::new(Stored::default());
        let engine = CloudRequestEngine::builder()
            .resource_key("test-resource-key")
            .endpoint("https://cloud.example.test/api/v4/")
            .http_client(cloud.clone())
            .cache(cache.clone())
            .build()
            .expect("engine builds");
        let pipeline = fiftyone_pipeline_core::Pipeline::builder()
            .add_element(Arc::new(engine))
            .build()
            .expect("pipeline builds");
        for _ in 0..2 {
            let mut data = pipeline.create_flow_data_with(
                fiftyone_pipeline_core::Evidence::builder()
                    .add("header.user-agent", "Mozilla/5.0")
                    .build(),
            );
            data.process().expect("processes");
        }
        assert_eq!(cloud.sent(), 2, "each visitor reaches the cloud: {answer}");
        assert_eq!(cache.len(), 0, "nothing is stored: {answer}");
    }
}

/// A page posts its sealed result and its page id to a web pipeline that holds
/// the derived engine. The result is redeemed once, with the transaction kept
/// for that page, and neither value is in the script or the `Vary` header.
#[test]
fn a_sealed_result_a_page_posts_is_redeemed() {
    const SEALED: &str = "sealed-marker";
    let cloud = Arc::new(Cloud {
        answer: Some(r#"{"derived":{"humanconfidence":"High","humanconfidencesource":"Active"}}"#),
        ..Cloud::default()
    });
    let engine = Arc::new(
        CloudRequestEngine::builder()
            .resource_key("test-resource-key")
            .license_key("test-license-key")
            .endpoint("https://cloud.example.test/api/v4/")
            .http_client(cloud.clone())
            .build()
            .expect("engine builds"),
    );
    let derived = DerivedCloudEngine::builder()
        .cloud_request_engine(engine.clone())
        .build()
        .expect("derived engine builds");
    let web = WebPipeline::build(
        vec![engine.clone(), Arc::new(derived)],
        WebIntegrationOptions::default(),
    )
    .expect("web pipeline builds");
    let page = engine.human_confidence_page().expect("a page");
    let url = page.script_url("https://cloud.example.test/", "a-key");
    let transaction = url.split("transaction=").nth(1).unwrap();
    let request = Request {
        form: pairs(&[
            ("humanconfidence", SEALED),
            ("humanconfidencepage", page.id()),
        ]),
        ..Request::default()
    };

    let data = process(&web, &request);
    let form = cloud.last_form();
    assert_eq!(field(&form, "humanconfidence"), Some(SEALED));
    assert_eq!(field(&form, "transaction"), Some(transaction));
    assert_eq!(field(&form, "humanconfidencepage"), None);
    let properties = data.get(DERIVED_DATA_KEY).expect("the derived data");
    assert_eq!(properties.human_confidence().value().unwrap(), "High");
    assert_eq!(
        properties.human_confidence_source().value().unwrap(),
        "Active"
    );

    let response = serve_javascript(&data, &request, &web.endpoint_options());
    let script = response.body_str().expect("a script body");
    assert!(!script.contains(SEALED) && !script.contains(page.id()));
    let vary = response.header("Vary").unwrap_or_default().to_lowercase();
    assert!(!vary.contains("humanconfidence"), "{vary}");

    process(&web, &request);
    let form = cloud.last_form();
    assert_eq!(field(&form, "humanconfidence"), None);
    assert_eq!(field(&form, "transaction"), None);
}
