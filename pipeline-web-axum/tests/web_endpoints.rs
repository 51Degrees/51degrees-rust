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

//! In-process integration tests for the axum web adapter.
//!
//! No TCP socket is bound. A minimal web pipeline (sequence, JSON builder,
//! JavaScript builder, no engine or data file) is assembled, mounted on a
//! router, and driven with `tower::ServiceExt::oneshot`, which dispatches one
//! request through the full middleware-plus-handler stack and returns the
//! response.

use std::any::Any;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, ThreadId};

use axum::body::{to_bytes, Body};
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use axum::routing::get;
use axum::Router;
use fiftyone_javascript_builder::{JavaScriptBuilderElement, JAVASCRIPT_BUILDER_ELEMENT_DATA_KEY};
use fiftyone_json_builder::{JsonBuilderElement, JSON_BUILDER_ELEMENT_DATA_KEY};
use fiftyone_pipeline_core::{
    ElementData, EvidenceKeyFilter, EvidenceKeyFilterWhitelist, FlowData, FlowElement,
    MapElementData, NoValueError, PropertyMetaData, PropertyValue, PropertyValueType, Result,
    TypedKey,
};
use fiftyone_pipeline_engines_fiftyone::{SequenceElement, SetHeadersElement};
use fiftyone_pipeline_web::{WebIntegrationOptions, WebPipeline};
use fiftyone_pipeline_web_axum::{register, FiftyOneState};
use tower::ServiceExt;

/// Build a router with the minimal web pipeline mounted: sequence, JSON builder
/// and JavaScript builder. `WebPipeline` inserts the set-headers element too.
/// The builders give the two endpoints content to serve without needing a
/// detection engine or data file.
fn app() -> Router {
    // The application gives the sequence element and both builders, so
    // WebPipeline adds none of them again and adds only the set-headers
    // element after them.
    let elements: Vec<Arc<dyn FlowElement>> = vec![
        Arc::new(SequenceElement::new()),
        Arc::new(JsonBuilderElement::new()),
        Arc::new(JavaScriptBuilderElement::new()),
    ];

    let web = WebPipeline::build(elements, WebIntegrationOptions::default())
        .expect("web pipeline builds");
    let state = FiftyOneState::from_web_pipeline(&web);

    register(Router::new().route("/", get(|| async { "home" })), state)
}

/// Read the value of a response header as an owned string, if present.
fn header(response: &axum::response::Response, name: &str) -> Option<String> {
    response
        .headers()
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
}

#[tokio::test]
async fn javascript_endpoint_serves_200_with_object_name_and_etag() {
    let app = app();

    let request = Request::builder()
        .method("GET")
        .uri("/51Degrees.core.js")
        .header("host", "localhost")
        .body(Body::empty())
        .unwrap();

    let response = app.oneshot(request).await.unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        header(&response, "content-type").as_deref(),
        Some("application/x-javascript")
    );

    // An ETag is present (the caching validator), and it is weak because it
    // stands for the evidence rather than the content (RFC 9110 section 8.8.3).
    let etag = header(&response, "etag").expect("ETag header present");
    assert!(
        etag.starts_with("W/\"") && etag.ends_with('"'),
        "ETag is a weak entity tag, got {etag}"
    );

    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let body = String::from_utf8(body.to_vec()).unwrap();
    // The global `fod` object must be ASSIGNED, not merely mentioned: the
    // template ends with `var fod = new fiftyoneDegreesManager();` and a
    // mis-configured minifier once dropped that binding as unused while the
    // `fod_` prefix string kept a bare contains("fod") check green. Accept the
    // minified and unminified spacings.
    assert!(
        body.contains("fod=new fiftyoneDegreesManager")
            || body.contains("fod = new fiftyoneDegreesManager"),
        "body assigns the global fod manager object, got: {body}"
    );
}

#[tokio::test]
async fn javascript_endpoint_returns_304_for_matching_if_none_match() {
    // Both requests carry the same session id.
    // `requests_without_a_session_id_get_the_same_etag` sends none.
    //
    // First request: capture the ETag.
    let first = app()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/51Degrees.core.js?session-id=abc")
                .header("host", "localhost")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(first.status(), StatusCode::OK);
    let etag = header(&first, "etag").expect("ETag present on first response");

    // Second request: send the captured ETag, which is weak, as If-None-Match.
    // The same evidence yields the same ETag, so the endpoint returns 304.
    let second = app()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/51Degrees.core.js?session-id=abc")
                .header("host", "localhost")
                .header("if-none-match", &etag)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(second.status(), StatusCode::NOT_MODIFIED);
    // A 304 carries the caching fields the 200 would.
    assert_eq!(header(&second, "etag"), Some(etag));
    assert_eq!(
        header(&second, "cache-control"),
        header(&first, "cache-control")
    );
    assert!(header(&second, "cache-control").is_some());
    // A 304 carries no body.
    let body = to_bytes(second.into_body(), usize::MAX).await.unwrap();
    assert!(body.is_empty(), "304 has an empty body");
}

/// The Sequence element gives each request with no session id a new one, but
/// the ETag is worked out from the evidence the request supplied, so the same
/// request sent again with the tag gets a `304` from the JavaScript endpoint
/// and a `412` from the JSON endpoint's `POST`.
#[tokio::test]
async fn requests_without_a_session_id_get_the_same_etag() {
    let get = |etag: Option<&str>| {
        let mut builder = Request::builder()
            .method("GET")
            .uri("/51Degrees.core.js")
            .header("host", "localhost");
        if let Some(etag) = etag {
            builder = builder.header("if-none-match", etag);
        }
        builder.body(Body::empty()).unwrap()
    };
    let post = |etag: Option<&str>| {
        let mut builder = Request::builder()
            .method("POST")
            .uri("/51dpipeline/json")
            .header("content-type", "application/x-www-form-urlencoded")
            .header("host", "localhost");
        if let Some(etag) = etag {
            builder = builder.header("if-none-match", etag);
        }
        builder.body(Body::empty()).unwrap()
    };

    let first = app().oneshot(get(None)).await.unwrap();
    assert_eq!(first.status(), StatusCode::OK);
    let etag = header(&first, "etag").expect("ETag present on first response");
    let second = app().oneshot(get(Some(&etag))).await.unwrap();
    assert_eq!(second.status(), StatusCode::NOT_MODIFIED);
    assert_eq!(header(&second, "etag"), Some(etag));

    let first = app().oneshot(post(None)).await.unwrap();
    assert_eq!(first.status(), StatusCode::OK);
    let etag = header(&first, "etag").expect("ETag present on first response");
    let second = app().oneshot(post(Some(&etag))).await.unwrap();
    assert_eq!(second.status(), StatusCode::PRECONDITION_FAILED);
}

/// The adapter gives every `If-None-Match` line, so the field is read whole
/// (RFC 9110 section 5.3): the tag on a second line matches, and a field that
/// is not a list of entity tags gets the script (section 13.1.2).
#[tokio::test]
async fn javascript_endpoint_reads_the_whole_if_none_match_field() {
    let fetch = |lines: &[&str]| {
        let mut builder = Request::builder()
            .method("GET")
            .uri("/51Degrees.core.js?session-id=abc")
            .header("host", "localhost");
        for line in lines {
            builder = builder.header("if-none-match", *line);
        }
        app().oneshot(builder.body(Body::empty()).unwrap())
    };

    let first = fetch(&[]).await.unwrap();
    assert_eq!(first.status(), StatusCode::OK);
    let etag = header(&first, "etag").expect("ETag present on first response");

    let two_lines = fetch(&["\"other\"", etag.as_str()]).await.unwrap();
    assert_eq!(two_lines.status(), StatusCode::NOT_MODIFIED);

    let not_a_list = format!("{etag}, other");
    for lines in [vec![not_a_list.as_str()], vec![etag.as_str(), "other"]] {
        let response = fetch(&lines).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{lines:?}");
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        assert!(!body.is_empty(), "{lines:?} gets the script");
    }
}

#[tokio::test]
async fn json_endpoint_serves_200_with_json_body() {
    let app = app();

    let request = Request::builder()
        .method("POST")
        .uri("/51dpipeline/json")
        .header("content-type", "application/x-www-form-urlencoded")
        .header("host", "localhost")
        .body(Body::from("session-id=abc&sequence=1"))
        .unwrap();

    let response = app.oneshot(request).await.unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        header(&response, "content-type").as_deref(),
        Some("application/json")
    );

    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let body = String::from_utf8(body.to_vec()).unwrap();
    // The JSON builder produces a JSON object.
    let value: serde_json::Value = serde_json::from_str(&body)
        .unwrap_or_else(|error| panic!("body is JSON: {error}; body was: {body}"));
    assert!(value.is_object(), "JSON body is an object, got: {body}");
}

/// RFC 9110 section 13.1.2: a matching `If-None-Match` on the JSON endpoint's
/// `POST` gets a `412`, never a `304` (section 9.3.3), with only the CORS
/// header.
#[tokio::test]
async fn json_endpoint_returns_412_for_matching_if_none_match() {
    let post = |etag: Option<&str>| {
        let mut builder = Request::builder()
            .method("POST")
            .uri("/51dpipeline/json")
            .header("content-type", "application/x-www-form-urlencoded")
            .header("host", "localhost")
            .header("origin", "https://example.com");
        if let Some(etag) = etag {
            builder = builder.header("if-none-match", etag);
        }
        // The same session and sequence in both, so the evidence and the ETag
        // are the same.
        builder
            .body(Body::from("session-id=abc&sequence=1"))
            .unwrap()
    };

    let first = app().oneshot(post(None)).await.unwrap();
    assert_eq!(first.status(), StatusCode::OK);
    let etag = header(&first, "etag").expect("ETag present on first response");

    let second = app().oneshot(post(Some(&etag))).await.unwrap();

    assert_eq!(second.status(), StatusCode::PRECONDITION_FAILED);
    assert_eq!(
        header(&second, "access-control-allow-origin").as_deref(),
        Some("https://example.com")
    );
    for name in ["etag", "cache-control", "vary", "content-type"] {
        assert_eq!(header(&second, name), None, "the 412 has no {name}");
    }
    let body = to_bytes(second.into_body(), usize::MAX).await.unwrap();
    assert!(body.is_empty(), "412 has an empty body");
}

#[tokio::test]
async fn non_endpoint_request_passes_through_to_application() {
    let app = app();
    let response = app
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    assert_eq!(&body[..], b"home");
}

/// An element that learns the evidence it accepts after it is built, as the
/// cloud request engine does after a transient discovery failure. Its filter
/// is complete once `learned` is set.
#[derive(Default)]
struct LearningElement {
    learned: OnceLock<EvidenceKeyFilterWhitelist>,
    nothing: EvidenceKeyFilterWhitelist,
}

impl FlowElement for LearningElement {
    fn process(&self, _data: &mut FlowData) -> Result<()> {
        Ok(())
    }
    fn data_key(&self) -> &str {
        "learning"
    }
    fn evidence_key_filter(&self) -> &dyn EvidenceKeyFilter {
        self.learned.get().unwrap_or(&self.nothing)
    }
    fn is_evidence_key_filter_complete(&self) -> bool {
        self.learned.get().is_some()
    }
    fn properties(&self) -> &[PropertyMetaData] {
        &[]
    }
}

/// The state built from a web pipeline follows the pipeline's `Vary` list, so
/// it gains the evidence an element learns after the build. A copy of the
/// list taken at build would not.
#[test]
fn the_state_follows_the_vary_list_once_an_element_completes() {
    let element = Arc::new(LearningElement::default());
    let web = WebPipeline::build(vec![element.clone()], WebIntegrationOptions::default())
        .expect("web pipeline builds");
    let state = FiftyOneState::from_web_pipeline(&web);
    assert!(!state.vary_whitelist().include("header.x-learned"));

    element
        .learned
        .set(EvidenceKeyFilterWhitelist::new(["header.x-learned"]))
        .unwrap();

    assert!(state.vary_whitelist().include("header.x-learned"));
    assert!(state
        .endpoint_options()
        .current_vary_whitelist()
        .is_some_and(|list| list.include("header.x-learned")));
}

// ----------------------------------------------------------------------------
// Where an endpoint is served when its builder left no data.
// ----------------------------------------------------------------------------

/// Keeps each record at warning level and above with the thread that logged
/// it.
struct ThreadLogger {
    entries: Mutex<Vec<(ThreadId, String)>>,
}

impl log::Log for ThreadLogger {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= log::Level::Warn
    }

    fn log(&self, record: &log::Record) {
        if self.enabled(record.metadata()) {
            self.entries
                .lock()
                .unwrap()
                .push((thread::current().id(), record.args().to_string()));
        }
    }

    fn flush(&self) {}
}

fn logger() -> &'static ThreadLogger {
    static LOGGER: OnceLock<&'static ThreadLogger> = OnceLock::new();
    LOGGER.get_or_init(|| {
        let logger: &'static ThreadLogger = Box::leak(Box::new(ThreadLogger {
            entries: Mutex::new(Vec::new()),
        }));
        log::set_logger(logger).expect("no other logger is installed in this binary");
        log::set_max_level(log::LevelFilter::Warn);
        logger
    })
}

/// The threads that logged this message.
fn threads_logging(message: &str) -> Vec<ThreadId> {
    logger()
        .entries
        .lock()
        .unwrap()
        .iter()
        .filter(|(_, logged)| logged == message)
        .map(|(id, _)| *id)
        .collect()
}

/// Records the thread each request is processed on.
#[derive(Default)]
struct ThreadElement {
    threads: Mutex<Vec<ThreadId>>,
    nothing: EvidenceKeyFilterWhitelist,
}

impl FlowElement for ThreadElement {
    fn process(&self, _data: &mut FlowData) -> Result<()> {
        self.threads.lock().unwrap().push(thread::current().id());
        Ok(())
    }
    fn data_key(&self) -> &str {
        "thread"
    }
    fn evidence_key_filter(&self) -> &dyn EvidenceKeyFilter {
        &self.nothing
    }
    fn properties(&self) -> &[PropertyMetaData] {
        &[]
    }
}

struct ClashData(MapElementData);

impl ElementData for ClashData {
    fn get(&self, name: &str) -> std::result::Result<PropertyValue, NoValueError> {
        self.0.get(name)
    }
    fn keys(&self) -> Vec<String> {
        self.0.keys()
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

/// Puts data of another type under a builder's data key, so the builder fails
/// to add its own and leaves no data.
struct ClashElement {
    builder_key: &'static str,
    nothing: EvidenceKeyFilterWhitelist,
}

impl FlowElement for ClashElement {
    fn process(&self, data: &mut FlowData) -> Result<()> {
        data.get_or_add(TypedKey::<ClashData>::new(self.builder_key), || {
            ClashData(MapElementData::new())
        })?;
        Ok(())
    }
    fn data_key(&self) -> &str {
        "clash"
    }
    fn evidence_key_filter(&self) -> &dyn EvidenceKeyFilter {
        &self.nothing
    }
    fn properties(&self) -> &[PropertyMetaData] {
        &[]
    }
}

/// When a builder left no data, serving builds its output again, so each
/// endpoint is served on the blocking thread that processed the request and
/// never on the runtime's own thread, which runs this test.
#[tokio::test]
async fn an_endpoint_is_served_on_the_thread_that_processed_it() {
    let cases = [
        (
            JAVASCRIPT_BUILDER_ELEMENT_DATA_KEY,
            Request::builder()
                .method("GET")
                .uri("/51Degrees.core.js")
                .header("host", "localhost")
                .body(Body::empty())
                .unwrap(),
        ),
        (
            JSON_BUILDER_ELEMENT_DATA_KEY,
            Request::builder()
                .method("POST")
                .uri("/51dpipeline/json")
                .header("content-type", "application/x-www-form-urlencoded")
                .header("host", "localhost")
                .body(Body::from("session-id=abc&sequence=1"))
                .unwrap(),
        ),
    ];
    for (builder_key, request) in cases {
        let processed = Arc::new(ThreadElement::default());
        let elements: Vec<Arc<dyn FlowElement>> = vec![
            processed.clone(),
            Arc::new(ClashElement {
                builder_key,
                nothing: EvidenceKeyFilterWhitelist::default(),
            }),
        ];
        let web = WebPipeline::build(elements, WebIntegrationOptions::default())
            .expect("web pipeline builds");
        let app = register(Router::new(), FiftyOneState::from_web_pipeline(&web));
        let message = format!(
            "Failed to get data from element '{builder_key}', so the response is not cached."
        );
        // Installs the logger before the request logs anything.
        logger();

        let response = app.oneshot(request).await.unwrap();

        assert_eq!(response.status(), StatusCode::OK, "{builder_key}");
        let processed_on = processed.threads.lock().unwrap().clone();
        assert_eq!(processed_on.len(), 1, "{builder_key} is processed once");
        assert_ne!(processed_on[0], thread::current().id(), "{builder_key}");
        assert_eq!(threads_logging(&message), processed_on, "{builder_key}");
    }
}

// ----------------------------------------------------------------------------
// What an endpoint takes from the request and the pipeline.
// ----------------------------------------------------------------------------

/// Records the client IP evidence each request carries, and accepts the
/// `User-Agent` header so the pipeline's `Vary` list names it.
struct ClientIpElement {
    seen: Mutex<Vec<Option<String>>>,
    filter: EvidenceKeyFilterWhitelist,
}

impl ClientIpElement {
    fn new() -> Self {
        ClientIpElement {
            seen: Mutex::new(Vec::new()),
            filter: EvidenceKeyFilterWhitelist::new(["server.client-ip", "header.user-agent"]),
        }
    }
}

impl FlowElement for ClientIpElement {
    fn process(&self, data: &mut FlowData) -> Result<()> {
        let ip = data.evidence().get("server.client-ip").map(str::to_owned);
        self.seen.lock().unwrap().push(ip);
        Ok(())
    }
    fn data_key(&self) -> &str {
        "clientip"
    }
    fn evidence_key_filter(&self) -> &dyn EvidenceKeyFilter {
        &self.filter
    }
    fn properties(&self) -> &[PropertyMetaData] {
        &[]
    }
}

/// Each endpoint gives the pipeline the connection's peer address as the
/// client IP, and sends the `Vary` header from the pipeline's list.
#[tokio::test]
async fn an_endpoint_takes_the_peer_address_and_the_pipeline_vary_list() {
    let peer: SocketAddr = "203.0.113.7:50000".parse().unwrap();
    let requests = [
        Request::builder().method("GET").uri("/51Degrees.core.js"),
        Request::builder()
            .method("POST")
            .uri("/51dpipeline/json")
            .header("content-type", "application/x-www-form-urlencoded"),
    ];
    for request in requests {
        let recorder = Arc::new(ClientIpElement::new());
        let elements: Vec<Arc<dyn FlowElement>> = vec![recorder.clone()];
        let web = WebPipeline::build(elements, WebIntegrationOptions::default())
            .expect("web pipeline builds");
        let app = register(Router::new(), FiftyOneState::from_web_pipeline(&web));
        let request = request
            .header("host", "localhost")
            .header("user-agent", "test-agent")
            .extension(ConnectInfo(peer))
            .body(Body::empty())
            .unwrap();
        let path = request.uri().path().to_owned();

        let response = app.oneshot(request).await.unwrap();

        assert_eq!(response.status(), StatusCode::OK, "{path}");
        assert_eq!(
            *recorder.seen.lock().unwrap(),
            vec![Some("203.0.113.7".to_owned())],
            "{path}"
        );
        let vary = header(&response, "vary").unwrap_or_default();
        assert!(
            vary.split(',')
                .any(|name| name.trim().eq_ignore_ascii_case("user-agent")),
            "{path} sends Vary: {vary}"
        );
    }
}

/// A `HEAD` to the JavaScript endpoint gives the headers a `GET` gives, with
/// no body. One whose `If-None-Match` matches gets a `304`.
#[tokio::test]
async fn a_head_to_the_javascript_endpoint_is_answered_as_a_get_is() {
    let recorder = Arc::new(ClientIpElement::new());
    let elements: Vec<Arc<dyn FlowElement>> = vec![recorder.clone()];
    let web = WebPipeline::build(elements, WebIntegrationOptions::default())
        .expect("web pipeline builds");
    let app = register(Router::new(), FiftyOneState::from_web_pipeline(&web));
    let send = |method: &str, etag: Option<&str>| {
        let mut request = Request::builder()
            .method(method)
            .uri("/51Degrees.core.js?session-id=abc")
            .header("host", "localhost");
        if let Some(etag) = etag {
            request = request.header("if-none-match", etag);
        }
        app.clone().oneshot(request.body(Body::empty()).unwrap())
    };
    let processed = || recorder.seen.lock().unwrap().len();

    let get = send("GET", None).await.unwrap();
    assert_eq!(processed(), 1);

    let head = send("HEAD", None).await.unwrap();
    assert_eq!(head.status(), StatusCode::OK);
    assert_eq!(processed(), 2);
    for name in ["content-type", "content-length", "etag", "vary"] {
        assert!(header(&head, name).is_some(), "{name}");
        assert_eq!(header(&head, name), header(&get, name), "{name}");
    }
    let etag = header(&head, "etag").unwrap();
    let body = to_bytes(head.into_body(), usize::MAX).await.unwrap();
    assert!(body.is_empty());

    let matched = send("HEAD", Some(&etag)).await.unwrap();
    assert_eq!(matched.status(), StatusCode::NOT_MODIFIED);
    assert_eq!(header(&matched, "etag"), Some(etag));
    assert_eq!(processed(), 2);
}

// ----------------------------------------------------------------------------
// The set-headers output on a page response.
// ----------------------------------------------------------------------------

/// The data of [`HintsElement`].
struct HintsData(MapElementData);

impl ElementData for HintsData {
    fn get(&self, name: &str) -> std::result::Result<PropertyValue, NoValueError> {
        self.0.get(name)
    }
    fn has_property(&self, name: &str) -> bool {
        self.0.has_property(name)
    }
    fn keys(&self) -> Vec<String> {
        self.0.keys()
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

/// Asks for the `Sec-CH-UA` client hint through a `SetHeader` property, so a
/// set-headers element after it gives `Accept-CH: Sec-CH-UA`.
struct HintsElement {
    properties: Vec<PropertyMetaData>,
    nothing: EvidenceKeyFilterWhitelist,
}

impl HintsElement {
    const KEY: TypedKey<HintsData> = TypedKey::new("hints");
    const PROPERTY: &'static str = "SetHeaderBrowserAccept-CH";

    fn new() -> Self {
        HintsElement {
            properties: vec![PropertyMetaData::new(
                Self::PROPERTY,
                "hints",
                PropertyValueType::String,
            )],
            nothing: EvidenceKeyFilterWhitelist::default(),
        }
    }
}

impl FlowElement for HintsElement {
    fn process(&self, data: &mut FlowData) -> Result<()> {
        data.get_or_add(Self::KEY, || {
            HintsData(MapElementData::new().set(Self::PROPERTY, "Sec-CH-UA"))
        })?;
        Ok(())
    }
    fn data_key(&self) -> &str {
        "hints"
    }
    fn evidence_key_filter(&self) -> &dyn EvidenceKeyFilter {
        &self.nothing
    }
    fn properties(&self) -> &[PropertyMetaData] {
        &self.properties
    }
}

/// Serve one page request with a set-headers element the application gives,
/// and return the response's `Accept-CH` header.
async fn accept_ch(use_set_header_properties: bool) -> Option<String> {
    let elements: Vec<Arc<dyn FlowElement>> = vec![
        Arc::new(HintsElement::new()),
        Arc::new(SetHeadersElement::new()),
    ];
    let options = WebIntegrationOptions {
        use_set_header_properties,
        ..WebIntegrationOptions::default()
    };
    let web = WebPipeline::build(elements, options).expect("web pipeline builds");
    let app = register(
        Router::new().route("/", get(|| async { "home" })),
        FiftyOneState::from_web_pipeline(&web),
    );
    let request = Request::builder()
        .method("GET")
        .uri("/")
        .body(Body::empty())
        .unwrap();

    let response = app.oneshot(request).await.unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    header(&response, "accept-ch")
}

/// The headers a set-headers element asks for are written to the response
/// only when `use_set_header_properties` is on, even when the application
/// gives the element itself.
#[tokio::test]
async fn the_set_headers_output_is_written_only_with_the_option_on() {
    assert_eq!(accept_ch(true).await.as_deref(), Some("Sec-CH-UA"));
    assert_eq!(accept_ch(false).await, None);
}

// ----------------------------------------------------------------------------
// A matching If-None-Match is answered before the pipeline processes it.
// ----------------------------------------------------------------------------

/// Counts the requests it processes and fails each one while `failing` is
/// set. It accepts the `User-Agent` header, so the `ETag` and `Vary` cover it.
struct CountingElement {
    processed: AtomicUsize,
    failing: AtomicBool,
    filter: EvidenceKeyFilterWhitelist,
}

impl CountingElement {
    fn new() -> Self {
        CountingElement {
            processed: AtomicUsize::new(0),
            failing: AtomicBool::new(false),
            filter: EvidenceKeyFilterWhitelist::new(["header.user-agent"]),
        }
    }

    fn processed(&self) -> usize {
        self.processed.load(Ordering::SeqCst)
    }
}

impl FlowElement for CountingElement {
    fn process(&self, _data: &mut FlowData) -> Result<()> {
        self.processed.fetch_add(1, Ordering::SeqCst);
        if self.failing.load(Ordering::SeqCst) {
            return Err(fiftyone_pipeline_core::Error::CloudRequest {
                status_code: 0,
                retry_after_seconds: None,
                message: "the request timed out".to_owned(),
            });
        }
        Ok(())
    }
    fn data_key(&self) -> &str {
        "counting"
    }
    fn evidence_key_filter(&self) -> &dyn EvidenceKeyFilter {
        &self.filter
    }
    fn properties(&self) -> &[PropertyMetaData] {
        &[]
    }
}

/// A router over a web pipeline holding `counting`, to which `WebPipeline`
/// adds the sequence, set-headers and builder elements.
fn counting_app(counting: &Arc<CountingElement>) -> Router {
    let elements: Vec<Arc<dyn FlowElement>> = vec![counting.clone()];
    let web = WebPipeline::build(elements, WebIntegrationOptions::default())
        .expect("web pipeline builds");
    register(Router::new(), FiftyOneState::from_web_pipeline(&web))
}

/// A `GET` of the JavaScript endpoint, with `If-None-Match` when given.
fn get_javascript(if_none_match: Option<&str>) -> Request<Body> {
    let mut builder = Request::builder()
        .method("GET")
        .uri("/51Degrees.core.js?session-id=abc")
        .header("host", "localhost")
        .header("user-agent", "Mozilla/5.0 (test)");
    if let Some(tag) = if_none_match {
        builder = builder.header("if-none-match", tag);
    }
    builder.body(Body::empty()).unwrap()
}

/// A `POST` to the JSON endpoint, with `If-None-Match` when given.
fn post_json(if_none_match: Option<&str>) -> Request<Body> {
    let mut builder = Request::builder()
        .method("POST")
        .uri("/51dpipeline/json")
        .header("content-type", "application/x-www-form-urlencoded")
        .header("host", "localhost")
        .header("user-agent", "Mozilla/5.0 (test)");
    if let Some(tag) = if_none_match {
        builder = builder.header("if-none-match", tag);
    }
    builder
        .body(Body::from("session-id=abc&sequence=1"))
        .unwrap()
}

/// The web integration specification says the endpoint compares
/// `If-None-Match` with the `ETag` before the pipeline processes the request,
/// and must not process a request whose `If-None-Match` matches. So the
/// JavaScript endpoint's `304` and the JSON endpoint's `412` are given with
/// the pipeline's elements not run again.
#[tokio::test]
async fn a_matching_if_none_match_is_answered_without_processing() {
    let counting = Arc::new(CountingElement::new());
    let app = counting_app(&counting);

    let first = app.clone().oneshot(get_javascript(None)).await.unwrap();
    assert_eq!(first.status(), StatusCode::OK);
    assert_eq!(counting.processed(), 1);
    let etag = header(&first, "etag").expect("the 200 has an ETag");

    let second = app
        .clone()
        .oneshot(get_javascript(Some(&etag)))
        .await
        .unwrap();
    assert_eq!(second.status(), StatusCode::NOT_MODIFIED);
    assert_eq!(
        counting.processed(),
        1,
        "the GET revalidation was processed"
    );

    let third = app.clone().oneshot(post_json(None)).await.unwrap();
    assert_eq!(third.status(), StatusCode::OK);
    assert_eq!(counting.processed(), 2);
    let etag = header(&third, "etag").expect("the 200 has an ETag");

    let fourth = app.oneshot(post_json(Some(&etag))).await.unwrap();
    assert_eq!(fourth.status(), StatusCode::PRECONDITION_FAILED);
    assert_eq!(
        counting.processed(),
        2,
        "the POST revalidation was processed"
    );
}

/// A browser that holds a good response keeps it through an outage. Its
/// revalidation is not processed, so the `304` carries the `Cache-Control`,
/// `Vary` and `ETag` a `200` carries when processing records no errors, as
/// the web integration specification says.
#[tokio::test]
async fn a_304_during_an_outage_keeps_the_etag_and_max_age() {
    let counting = Arc::new(CountingElement::new());
    let app = counting_app(&counting);

    let good = app.clone().oneshot(get_javascript(None)).await.unwrap();
    assert_eq!(good.status(), StatusCode::OK);
    let etag = header(&good, "etag").expect("the good 200 has an ETag");
    assert!(header(&good, "vary").is_some());

    counting.failing.store(true, Ordering::SeqCst);
    let failed = app.clone().oneshot(get_javascript(None)).await.unwrap();
    assert_eq!(failed.status(), StatusCode::OK);
    assert_eq!(
        header(&failed, "cache-control").as_deref(),
        Some("private, no-cache"),
        "processing is failing"
    );
    assert_eq!(header(&failed, "etag"), None);

    let during = app.oneshot(get_javascript(Some(&etag))).await.unwrap();
    assert_eq!(during.status(), StatusCode::NOT_MODIFIED);
    assert_eq!(
        header(&during, "cache-control").as_deref(),
        Some("private, max-age=1800")
    );
    assert_eq!(header(&during, "etag"), Some(etag));
    assert_eq!(header(&during, "vary"), header(&good, "vary"));
}

// ----------------------------------------------------------------------------
// The endpoints' paths and the JSON they serve.
// ----------------------------------------------------------------------------

/// Send one request with no body to the router. A `POST` carries the form
/// content type the client-side script sends.
async fn send(app: &Router, method: &str, uri: &str) -> axum::response::Response {
    let mut request = Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "localhost")
        .header("user-agent", "test-agent");
    if method == "POST" {
        request = request.header("content-type", "application/x-www-form-urlencoded");
    }
    app.clone()
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap()
}

/// The two endpoints are served from the paths the options give, and the
/// default paths are then left to the application.
#[tokio::test]
async fn the_endpoints_are_served_from_the_paths_the_options_give() {
    let elements: Vec<Arc<dyn FlowElement>> = vec![Arc::new(HintsElement::new())];
    let options = WebIntegrationOptions {
        javascript_endpoint: "/assets/fod.js".to_owned(),
        json_endpoint: "/api/fod.json".to_owned(),
        ..WebIntegrationOptions::default()
    };
    let web = WebPipeline::build(elements, options).expect("web pipeline builds");
    let app = register(Router::new(), FiftyOneState::from_web_pipeline(&web));

    let javascript = send(&app, "GET", "/assets/fod.js").await;
    assert_eq!(javascript.status(), StatusCode::OK);
    assert_eq!(
        header(&javascript, "content-type").as_deref(),
        Some("application/x-javascript")
    );
    let json = send(&app, "POST", "/api/fod.json").await;
    assert_eq!(json.status(), StatusCode::OK);
    assert_eq!(
        header(&json, "content-type").as_deref(),
        Some("application/json")
    );
    for (method, path) in [("GET", "/51Degrees.core.js"), ("POST", "/51dpipeline/json")] {
        assert_eq!(
            send(&app, method, path).await.status(),
            StatusCode::NOT_FOUND,
            "{method} {path} reaches the application, which has no such route"
        );
    }
}

/// The JSON endpoint answers with the JSON the JavaScript embeds for the same
/// Evidence, so the script's call back to it gets data of the same form.
#[tokio::test]
async fn the_json_endpoint_gives_the_json_the_javascript_embeds() {
    // The application gives an unminified JavaScript builder, so the JSON it
    // embeds is the JSON builder's text as written.
    let elements: Vec<Arc<dyn FlowElement>> = vec![
        Arc::new(HintsElement::new()),
        Arc::new(
            JavaScriptBuilderElement::builder()
                .set_minify(false)
                .build(),
        ),
    ];
    let web = WebPipeline::build(elements, WebIntegrationOptions::default())
        .expect("web pipeline builds");
    let app = register(Router::new(), FiftyOneState::from_web_pipeline(&web));
    let evidence = "session-id=abc&sequence=1";

    let javascript = send(&app, "GET", &format!("/51Degrees.core.js?{evidence}")).await;
    assert_eq!(javascript.status(), StatusCode::OK);
    let javascript = to_bytes(javascript.into_body(), usize::MAX).await.unwrap();
    let javascript = String::from_utf8(javascript.to_vec()).unwrap();
    let (_, after) = javascript
        .split_once("var json = ")
        .unwrap_or_else(|| panic!("the JavaScript embeds its JSON, got: {javascript}"));
    let embedded = serde_json::Deserializer::from_str(after)
        .into_iter::<serde_json::Value>()
        .next()
        .expect("a JSON value follows `var json = `")
        .unwrap_or_else(|error| panic!("the embedded JSON parses: {error}"));
    assert!(
        embedded.get("hints").is_some(),
        "the embedded JSON holds the element's data, got: {embedded}"
    );

    let json = Request::builder()
        .method("POST")
        .uri("/51dpipeline/json")
        .header("host", "localhost")
        .header("user-agent", "test-agent")
        .header("content-type", "application/x-www-form-urlencoded")
        .body(Body::from(evidence))
        .unwrap();
    let json = app.oneshot(json).await.unwrap();
    assert_eq!(json.status(), StatusCode::OK);
    let json = to_bytes(json.into_body(), usize::MAX).await.unwrap();
    let served: serde_json::Value = serde_json::from_slice(&json).unwrap();

    assert_eq!(served, embedded);
}
