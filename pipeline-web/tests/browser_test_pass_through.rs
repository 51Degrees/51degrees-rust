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
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use fiftyone_caching::{Cache, PutCache};
use fiftyone_cloud_request_engine::{
    CloudHttpClient, CloudHttpRequest, CloudHttpResponse, CloudRequestEngine,
};
use fiftyone_pipeline_core::{EvidenceKeyFilter, FlowData};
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
    /// Fails the request for the evidence keys.
    down: AtomicBool,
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
            if self.down.load(Ordering::SeqCst) {
                return Err("connection refused".to_owned());
            }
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
    web_pipeline_and_engine(cloud, cache).0
}

/// The web pipeline and its engine, which issues the pages that ask for Human
/// Confidence.
fn web_pipeline_and_engine(
    cloud: Arc<Cloud>,
    cache: Option<Arc<Stored>>,
) -> (WebPipeline, Arc<CloudRequestEngine>) {
    let mut builder = CloudRequestEngine::builder()
        .resource_key("test-resource-key")
        .license_key("test-license-key")
        .endpoint("https://cloud.example.test/api/v4/")
        .http_client(cloud);
    if let Some(cache) = cache {
        builder = builder.cache(cache);
    }
    let engine = Arc::new(builder.build().expect("engine builds"));
    let web = WebPipeline::build(vec![engine.clone()], WebIntegrationOptions::default())
        .expect("web pipeline builds");
    (web, engine)
}

/// Process one request through the web pipeline as an adapter does.
fn process(web: &WebPipeline, request: &Request) -> FlowData {
    process_accepting(web, request, web.pipeline().evidence_key_filter())
}

/// Accepts every key.
struct EveryKey;

impl EvidenceKeyFilter for EveryKey {
    fn include(&self, _key: &str) -> bool {
        true
    }
}

/// Process one request with every value of it as evidence, as an application
/// that adds its own does.
fn process_every_value(web: &WebPipeline, request: &Request) -> FlowData {
    process_accepting(web, request, &EveryKey)
}

/// Process one request with the evidence the filter includes.
fn process_accepting(
    web: &WebPipeline,
    request: &Request,
    filter: &dyn EvidenceKeyFilter,
) -> FlowData {
    let evidence = build_evidence(request, filter);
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

/// The text a form body's encoding stands for.
fn decoded(text: &str) -> String {
    let mut bytes = Vec::new();
    let mut rest = text.bytes();
    while let Some(byte) = rest.next() {
        bytes.push(match byte {
            b'+' => b' ',
            b'%' => {
                let digit = |b: Option<u8>| (b.unwrap() as char).to_digit(16).unwrap() as u8;
                digit(rest.next()) * 16 + digit(rest.next())
            }
            other => other,
        });
    }
    String::from_utf8(bytes).unwrap()
}

/// The parameters a served script holds, in order of name, as the values of
/// the form body it posts, or none where it doesn't hold the one named. The
/// script is minified, so a name that needs no quotes has none.
fn script_parameters(script: &str, name: &str) -> Vec<(String, String)> {
    let Some(at) = script.find(&format!("\"{name}\":")) else {
        return Vec::new();
    };
    let start = script[..at].rfind('{').unwrap() + 1;
    let end = at + script[at..].find('}').unwrap();
    let text = |part: &str| decoded(part.trim_matches(['"', '\'', '`']));
    let mut parameters: Vec<_> = script[start..end]
        .split(',')
        .map(|entry| entry.split_once(':').expect("a name and a value"))
        .map(|(name, value)| (text(name), text(value)))
        .collect();
    parameters.sort();
    parameters
}

/// What a server knows of the visitor, given in the script's address.
const SUPPLIED: [(&str, &str); 3] = [
    ("client-ip", "203.0.113.7"),
    ("h2", "1:65536;2:0;4:6291456;6:262144|15663105|0|m,a,s,p"),
    ("ja4", "t13d1516h2_8daaf6152771_02713d6af862"),
];

/// Values that an element accepts without the cloud service's list, being an
/// answer of the page's script and the JavaScript builder's own.
const ALWAYS_ACCEPTED: [(&str, &str); 3] = [
    ("51D_field", "a-51d-value"),
    ("fod-js-enable-cookies", "true"),
    ("fod-js-object-name", "named"),
];

/// Until the keys the cloud service lists are known, no element accepts the
/// values that only that list names, so a script made then holds none of
/// them, and holds those that are accepted without it. It is not cached, and
/// a script made for a request that comes once the list is known holds them
/// all.
#[test]
fn a_script_made_before_the_list_is_known_holds_no_listed_value() {
    let cloud = Arc::new(Cloud::default());
    cloud.down.store(true, Ordering::SeqCst);
    let web = web_pipeline(cloud.clone());
    let mut all = [pairs(&ALWAYS_ACCEPTED), pairs(&SUPPLIED)].concat();
    all.sort();
    let request = Request {
        query: all.clone(),
        ..Request::default()
    };
    let serve = |data| serve_javascript(&data, &request, &web.endpoint_options());

    let first = serve(process_every_value(&web, &request));
    let script = first.body_str().expect("a script body");
    assert!(!script.contains("203.0.113.7"));
    assert!(!script.contains("t13d1516h2_8daaf6152771"));
    assert!(!script.contains("262144"));
    assert_eq!(
        script_parameters(script, "51D_field"),
        pairs(&ALWAYS_ACCEPTED)
    );
    assert_eq!(first.header("Cache-Control"), Some("private, no-cache"));
    assert_eq!(first.header("ETag"), None);

    // The next request gets the list, so the one after it comes with the list
    // known.
    cloud.down.store(false, Ordering::SeqCst);
    process(&web, &request);
    let second = serve(process(&web, &request));
    let script = second.body_str().expect("a script body");
    assert_eq!(script_parameters(script, "client-ip"), all);
}

/// The page's script carries the query values an element in the pipeline
/// accepts, as [Process](https://github.com/51Degrees/specifications/blob/4f84037bbbeaa2253681e3f3c0b913b42c244755/pipeline-specification/pipeline-elements/javascript-builder.md#process)
/// says, and each round of the page still brings the server the browser test
/// answers, the `51D_` values and the Human Confidence values it posts.
#[test]
fn the_page_keeps_its_values_on_every_round() {
    const SEALED: &str = "a-made-up-sealed-value";
    let cloud = Arc::new(Cloud::default());
    let (web, engine) = web_pipeline_and_engine(cloud.clone(), None);
    let page = engine.human_confidence_page().expect("a page");
    let url = page.script_url("https://cloud.example.test/", "a-key");
    let transaction = url.split("transaction=").nth(1).unwrap();
    let mut expected = pairs(&SUPPLIED);
    expected.insert(0, ("51D_field".to_owned(), "a-51d-value".to_owned()));

    let mut query = expected.clone();
    query.extend(pairs(&[("field", "left-out")]));
    let request = Request {
        query,
        ..Request::default()
    };
    let data = process_every_value(&web, &request);
    let script = serve_javascript(&data, &request, &web.endpoint_options());
    let script = script.body_str().expect("a script body");
    let parameters = script_parameters(script, "client-ip");
    assert_eq!(parameters, expected);
    assert!(!script.contains("left-out"));
    let session_id = field(&cloud.last_form(), "session-id").unwrap().to_owned();

    // The script posts its parameters, the answers it has stored, the values
    // the page gives it, and the session id and sequence. The page gives the
    // sealed result once.
    for round in 1..=3 {
        let sequence = round.to_string();
        let mut form = parameters.clone();
        form.extend(pairs(&[
            (ANSWER_NAME, ANSWERS),
            ("session-id", &session_id),
            ("sequence", &sequence),
        ]));
        if round == 2 {
            form.extend(pairs(&[
                ("humanconfidence", SEALED),
                ("humanconfidencepage", page.id()),
            ]));
        }
        let request = Request {
            cookies: pairs(&[(SECOND_ANSWER_NAME, ANSWERS)]),
            form,
            ..Request::default()
        };
        // No element here accepts the page id, so the application adds it, as
        // the Human Confidence example does.
        if round == 2 {
            process_every_value(&web, &request);
        } else {
            process(&web, &request);
        }
        let sent = cloud.last_form();
        assert_eq!(cloud.sent(), round + 1);
        for (name, value) in &expected {
            assert_eq!(
                field(&sent, name),
                Some(value.as_str()),
                "round {round}: {name}"
            );
        }
        assert_eq!(field(&sent, ANSWER_NAME), Some(ANSWERS));
        assert_eq!(field(&sent, SECOND_ANSWER_NAME), Some(ANSWERS));
        assert_eq!(field(&sent, "session-id"), Some(session_id.as_str()));
        assert_eq!(
            field(&sent, "sequence"),
            Some((round + 1).to_string().as_str())
        );
        let redeems = round == 2;
        assert_eq!(field(&sent, "humanconfidence"), redeems.then_some(SEALED));
        assert_eq!(field(&sent, "transaction"), redeems.then_some(transaction));
        assert_eq!(field(&sent, "humanconfidencepage"), None);
    }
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
/// the rules in the [specification](https://github.com/51Degrees/specifications/blob/4f84037bbbeaa2253681e3f3c0b913b42c244755/pipeline-specification/pipeline-elements/cloud-request-engine.md#processing)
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
