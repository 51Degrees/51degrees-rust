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

//! A form posted to a page the middleware serves. The web integration
//! specification lists "All form parameters from POST requests. Key is
//! `query.[parameter name]`" among the Evidence a web integration gives, so
//! the fields reach the pipeline as they do from the JSON endpoint, and the
//! application still reads the body it was sent.

use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};

use axum::body::{to_bytes, Body, Bytes};
use axum::http::{Request, StatusCode};
use axum::routing::post;
use axum::Router;
use fiftyone_pipeline_core::{
    EvidenceKeyFilter, EvidenceKeyFilterWhitelist, FlowData, FlowElement, PropertyMetaData,
    Result as PipelineResult,
};
use fiftyone_pipeline_engines_fiftyone::{
    ShareUsageConfig, ShareUsageElement, UsageBatch, UsageSink,
};
use fiftyone_pipeline_web::{WebIntegrationOptions, WebPipeline};
use fiftyone_pipeline_web_axum::{register, FiftyOneResult, FiftyOneState};
use http_body::Frame;
use http_body_util::BodyExt;
use tower::ServiceExt;

const FORM: &str = "51D_Anything=from-the-form&accepted=yes&other=value+two";

/// The usage sharing document's line for the form's `51D_` field.
const SHARED: &str = "<query Name=\"51D_Anything\">from-the-form</query>";

/// Keeps each document the usage sharing element delivers.
#[derive(Default)]
struct Keep(Mutex<Vec<String>>);

impl UsageSink for Keep {
    fn receive(
        &self,
        batch: UsageBatch,
    ) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.0.lock().unwrap().push(batch.document().to_owned());
        Ok(())
    }
}

/// An element that accepts `query.accepted`, so that key becomes Evidence.
struct Accepts(EvidenceKeyFilterWhitelist);

impl FlowElement for Accepts {
    fn process(&self, _data: &mut FlowData) -> PipelineResult<()> {
        Ok(())
    }

    fn data_key(&self) -> &str {
        "accepts"
    }

    fn evidence_key_filter(&self) -> &dyn EvidenceKeyFilter {
        &self.0
    }

    fn properties(&self) -> &[PropertyMetaData] {
        &[]
    }
}

/// A body that gives some bytes, then an error, as one cut short does.
struct CutShort(Option<Bytes>);

impl http_body::Body for CutShort {
    type Data = Bytes;
    type Error = std::io::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, std::io::Error>>> {
        Poll::Ready(Some(match self.get_mut().0.take() {
            Some(bytes) => Ok(Frame::data(bytes)),
            None => Err(std::io::Error::other("cut short")),
        }))
    }
}

/// What the page saw: the form field in the request view, the accepted field
/// in the Evidence, and the body, or what reading it gave.
#[derive(Debug, PartialEq)]
struct Seen {
    view: String,
    accepted: String,
    body: String,
}

/// The page reports what it saw, on three lines.
async fn page(result: FiftyOneResult, body: Body) -> String {
    let (view, accepted) = result.with(|data| {
        let evidence = data.evidence();
        let view = evidence
            .http_request()
            .and_then(|request| request.get("query.51D_Anything"))
            .unwrap_or("none")
            .to_owned();
        let accepted = evidence.get("query.accepted").unwrap_or("none").to_owned();
        (view, accepted)
    });
    // Read one frame at a time, so the bytes before an error are seen too.
    let mut body = body;
    let mut read = Vec::new();
    let mut error = None;
    while let Some(frame) = body.frame().await {
        match frame {
            Ok(frame) => read.extend_from_slice(frame.data_ref().map_or(&[][..], |data| data)),
            Err(failure) => {
                error = Some(failure.to_string());
                break;
            }
        }
    }
    let mut body = String::from_utf8_lossy(&read).into_owned();
    if let Some(error) = error {
        body.push_str(&format!(" then error: {error}"));
    }
    format!("{view}\n{accepted}\n{body}")
}

/// A page that answers without reading the body.
async fn page_that_reads_no_body() -> &'static str {
    "answered"
}

/// A page that takes the body as a string, so axum chooses the answer when it
/// can't be read.
async fn page_that_takes_a_string(body: String) -> String {
    body
}

/// A page that answers with the size its body says it has.
async fn page_that_reports_the_size(body: Body) -> String {
    let hint = http_body::Body::size_hint(&body);
    format!("{} {:?}", hint.lower(), hint.upper())
}

/// A router whose one page is `page` at `/`, behind the middleware, with a
/// usage sharing element that keeps its documents in `sink`.
fn app_with<H, T>(page: H, sink: &Arc<Keep>) -> (Router, WebPipeline)
where
    H: axum::handler::Handler<T, ()>,
    T: 'static,
{
    let share = Arc::new(ShareUsageElement::with_sink(
        ShareUsageConfig::builder().build(),
        Arc::clone(sink),
    ));
    let web = WebPipeline::build(
        vec![share as Arc<dyn FlowElement>],
        WebIntegrationOptions::default(),
    )
    .expect("web pipeline builds");
    let app = register(
        Router::new().route("/", post(page)),
        FiftyOneState::from_web_pipeline(&web),
    );
    (app, web)
}

/// A form POST to `/` with `body`, saying it has `length` bytes.
fn form_post(length: usize, body: Body) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri("/")
        .header("host", "localhost")
        .header("content-type", "application/x-www-form-urlencoded")
        .header("content-length", length.to_string())
        .body(body)
        .unwrap()
}

/// A POST of `body` to `uri` with the headers given. Gives the status, what
/// the page answered and the one usage sharing document.
async fn send_to(
    page_reads_body: bool,
    uri: &str,
    headers: &[(&str, String)],
    body: Body,
) -> (StatusCode, String, String) {
    let sink = Arc::new(Keep::default());
    let share = Arc::new(ShareUsageElement::with_sink(
        ShareUsageConfig::builder().build(),
        Arc::clone(&sink),
    ));
    let accepts = Arc::new(Accepts(EvidenceKeyFilterWhitelist::new([
        "query.accepted".to_owned()
    ])));
    let web = WebPipeline::build(
        vec![
            accepts as Arc<dyn FlowElement>,
            Arc::clone(&share) as Arc<dyn FlowElement>,
        ],
        WebIntegrationOptions::default(),
    )
    .expect("web pipeline builds");
    let router = if page_reads_body {
        Router::new().route("/", post(page))
    } else {
        Router::new().route("/", post(page_that_reads_no_body))
    };
    let app = register(router, FiftyOneState::from_web_pipeline(&web));

    let mut request = Request::builder()
        .method("POST")
        .uri(uri)
        .header("host", "localhost")
        .header("User-Agent", "Mozilla/5.0");
    for (name, value) in headers {
        request = request.header(*name, value.as_str());
    }
    let response = app.oneshot(request.body(body).unwrap()).await.unwrap();
    let status = response.status();
    let answer = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let answer = String::from_utf8(answer.to_vec()).unwrap();

    // The element delivers what it holds when the last reference to it goes.
    drop(web);
    drop(share);
    let documents = sink.0.lock().unwrap();
    assert_eq!(documents.len(), 1, "{documents:?}");
    (status, answer, documents[0].clone())
}

/// [`send_to`] the page that reads the body, at `/`, with `body` as it is.
async fn send(headers: &[(&str, String)], body: String) -> (StatusCode, Seen, String) {
    let (status, answer, document) = send_to(true, "/", headers, Body::from(body)).await;
    (status, seen(&answer), document)
}

fn seen(answer: &str) -> Seen {
    let mut lines = answer.splitn(3, '\n');
    let mut next = || lines.next().unwrap_or("").to_owned();
    Seen {
        view: next(),
        accepted: next(),
        body: next(),
    }
}

fn form_headers(content_type: &str, length: usize) -> Vec<(&'static str, String)> {
    vec![
        ("content-type", content_type.to_owned()),
        ("content-length", length.to_string()),
    ]
}

/// What the page sees when the form was read, with the body it was sent.
fn read(body: &str) -> Seen {
    Seen {
        view: "from-the-form".to_owned(),
        accepted: "yes".to_owned(),
        body: body.to_owned(),
    }
}

/// What the page sees when the form was left unread.
fn unread(body: &str) -> Seen {
    Seen {
        view: "none".to_owned(),
        accepted: "none".to_owned(),
        body: body.to_owned(),
    }
}

#[tokio::test]
async fn a_form_posted_to_a_page_is_evidence_and_the_page_still_reads_it() {
    let (status, seen, document) = send(
        &form_headers("application/x-www-form-urlencoded", FORM.len()),
        FORM.to_owned(),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(seen, read(FORM));
    assert!(document.contains(SHARED), "{SHARED} in {document}");
}

#[tokio::test]
async fn a_form_field_no_element_accepts_and_not_named_51d_is_not_shared() {
    let (_, _, document) = send(
        &form_headers("application/x-www-form-urlencoded", FORM.len()),
        FORM.to_owned(),
    )
    .await;

    assert!(!document.contains("Name=\"other\""), "{document}");
    assert!(!document.contains("value two"), "{document}");
}

#[tokio::test]
async fn the_content_type_may_have_a_charset_and_any_case() {
    let (status, seen, document) = send(
        &form_headers(
            "Application/X-WWW-Form-URLEncoded; charset=UTF-8",
            FORM.len(),
        ),
        FORM.to_owned(),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(seen, read(FORM));
    assert!(document.contains(SHARED), "{SHARED} in {document}");
}

#[tokio::test]
async fn a_form_field_and_a_query_parameter_of_the_same_name_give_the_form_field() {
    let (status, answer, _) = send_to(
        true,
        "/?51D_Anything=from-the-query",
        &form_headers("application/x-www-form-urlencoded", FORM.len()),
        Body::from(FORM),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(seen(&answer), read(FORM));
}

#[tokio::test]
async fn a_form_of_exactly_the_limit_is_read() {
    // 64 KiB is the most the middleware reads.
    let mut form = format!("{FORM}&padding=");
    form.push_str(&"x".repeat(64 * 1024 - form.len()));
    assert_eq!(form.len(), 64 * 1024);

    let (status, seen, _) = send(
        &form_headers("application/x-www-form-urlencoded", form.len()),
        form.clone(),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(seen, read(&form));
}

#[tokio::test]
async fn a_form_larger_than_the_limit_is_passed_on_unread() {
    let large = format!("{FORM}&padding={}", "x".repeat(64 * 1024));
    let (status, seen, document) = send(
        &form_headers("application/x-www-form-urlencoded", large.len()),
        large.clone(),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(seen, unread(&large));
    assert!(!document.contains("51D_Anything"), "{document}");
}

#[tokio::test]
async fn another_body_is_left_unread() {
    let (status, seen, document) =
        send(&form_headers("text/plain", FORM.len()), FORM.to_owned()).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(seen, unread(FORM));
    assert!(!document.contains("51D_Anything"), "{document}");
}

#[tokio::test]
async fn a_form_with_no_length_is_passed_on_unread() {
    let (status, seen, document) = send(
        &[(
            "content-type",
            "application/x-www-form-urlencoded".to_owned(),
        )],
        FORM.to_owned(),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(seen, unread(FORM));
    assert!(!document.contains("51D_Anything"), "{document}");
}

#[tokio::test]
async fn an_encoded_form_is_passed_on_unread() {
    let mut headers = form_headers("application/x-www-form-urlencoded", FORM.len());
    headers.push(("content-encoding", "gzip".to_owned()));
    let (status, seen, document) = send(&headers, FORM.to_owned()).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(seen, unread(FORM));
    assert!(!document.contains("51D_Anything"), "{document}");
}

#[tokio::test]
async fn a_form_cut_short_gives_the_page_the_same_bytes_then_the_error() {
    let part = "51D_Anything=from";
    let (status, answer, document) = send_to(
        true,
        "/",
        &form_headers("application/x-www-form-urlencoded", FORM.len()),
        Body::new(CutShort(Some(Bytes::from_static(part.as_bytes())))),
    )
    .await;

    // The page reads the body itself, so it chooses the answer.
    assert_eq!(status, StatusCode::OK);
    let seen = seen(&answer);
    assert_eq!(seen.view, "none", "a part of a form is not evidence");
    assert_eq!(seen.body, format!("{part} then error: cut short"));
    assert!(!document.contains("51D_Anything"), "{document}");
}

#[tokio::test]
async fn a_form_cut_short_still_reaches_a_page_that_reads_no_body() {
    let (status, answer, _) = send_to(
        false,
        "/",
        &form_headers("application/x-www-form-urlencoded", FORM.len()),
        Body::new(CutShort(Some(Bytes::from_static(b"51D_Anything=from")))),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(answer, "answered");
}

#[tokio::test]
async fn a_limit_on_the_body_outside_the_middleware_still_gives_413() {
    // An outer limit of 10 bytes, as a layer around the application would set.
    let limited = http_body_util::Limited::new(Body::from(FORM), 10);
    let sink = Arc::new(Keep::default());
    let (app, _web) = app_with(page_that_takes_a_string, &sink);

    let response = app
        .oneshot(form_post(FORM.len(), Body::new(limited)))
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn the_page_is_told_the_size_of_the_body() {
    let sink = Arc::new(Keep::default());
    let (app, _web) = app_with(page_that_reports_the_size, &sink);

    let response = app
        .oneshot(form_post(FORM.len(), Body::from(FORM)))
        .await
        .unwrap();
    let answer = to_bytes(response.into_body(), usize::MAX).await.unwrap();

    assert_eq!(
        String::from_utf8(answer.to_vec()).unwrap(),
        format!("{} Some({})", FORM.len(), FORM.len())
    );
}
