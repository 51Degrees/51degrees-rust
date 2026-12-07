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

//! Usage sharing through the axum integration. The usage sharing element
//! accepts no evidence and shares what it finds in the web request, so a
//! request to a page the middleware serves must reach it with the whole
//! request, headers no element reads included.

use std::sync::{Arc, Mutex};

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use axum::routing::get;
use axum::Router;
use fiftyone_pipeline_core::FlowElement;
use fiftyone_pipeline_engines_fiftyone::{
    ShareUsageConfig, ShareUsageElement, UsageBatch, UsageSink,
};
use fiftyone_pipeline_web::{WebIntegrationOptions, WebPipeline};
use fiftyone_pipeline_web_axum::{register, FiftyOneResult, FiftyOneState};
use tower::ServiceExt;

/// The session id the request carries, which the shared document records.
const SESSION_ID: &str = "0f8fad5b-d9cb-469f-a165-70867728950e";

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

#[tokio::test]
async fn a_page_request_shares_the_headers_no_element_reads() {
    let sink = Arc::new(Keep::default());
    let share = Arc::new(ShareUsageElement::with_sink(
        ShareUsageConfig::builder().build(),
        Arc::clone(&sink),
    ));
    let web = WebPipeline::build(
        vec![Arc::clone(&share) as Arc<dyn FlowElement>],
        WebIntegrationOptions::default(),
    )
    .expect("web pipeline builds");
    let app = register(
        Router::new().route("/", get(|| async { "home" })),
        FiftyOneState::from_web_pipeline(&web),
    );

    let request = Request::builder()
        .method("GET")
        .uri(format!("/?session-id={SESSION_ID}"))
        .header("host", "localhost")
        .header("User-Agent", "Mozilla/5.0")
        .header("X-Test", "test")
        .header("Cookie", "51D_Test=kept; other=dropped")
        .body(Body::empty())
        .unwrap();
    let response = app.oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    drop(response);

    // The element delivers what it holds when the last reference to it goes.
    drop(web);
    drop(share);
    let documents = sink.0.lock().unwrap();
    assert_eq!(documents.len(), 1, "{documents:?}");
    // The http crate gives every header name in lower case, so the document
    // is read without case.
    let document = documents[0].to_lowercase();
    let session = format!("<sessionid>{SESSION_ID}</sessionid>");
    for shared in [
        "<header name=\"user-agent\">mozilla/5.0</header>",
        "<header name=\"x-test\">test</header>",
        "<cookie name=\"51d_test\">kept</cookie>",
        session.as_str(),
    ] {
        assert!(document.contains(shared), "{shared} in {document}");
    }
    for left_out in ["name=\"cookie\"", "name=\"other\""] {
        assert!(!document.contains(left_out), "{left_out} in {document}");
    }
}

/// The JA4 value of the TLS connection, which an application works out and
/// puts in the request extensions.
#[derive(Clone)]
struct Ja4(&'static str);

const JA4: &str = "t13d1516h2_8daaf6152771_02713d6af862";
const RESOURCE_KEY: &str = "resource-key-value";

/// A router whose state adds the JA4 value of the TLS connection from the
/// request extensions and a Resource Key to each request, and whose page
/// answers with the JA4 value its flow data holds.
fn adding_evidence(web: &WebPipeline) -> Router {
    let state = FiftyOneState::from_web_pipeline(web).with_evidence(|parts| {
        let mut added = vec![("fiftyone.resource-key", RESOURCE_KEY.to_owned())];
        if let Some(Ja4(ja4)) = parts.extensions.get::<Ja4>() {
            added.push(("server.ja4", (*ja4).to_owned()));
        }
        added
    });
    async fn page(result: FiftyOneResult) -> String {
        result.with(|data| {
            data.evidence()
                .get("server.ja4")
                .unwrap_or("none")
                .to_owned()
        })
    }
    register(Router::new().route("/", get(page)), state)
}

/// Sends `request` with the JA4 extension through an application that adds
/// evidence, and gives the response body and the one usage sharing document.
async fn shared_with_added_evidence(mut request: Request<Body>) -> (StatusCode, String, String) {
    let sink = Arc::new(Keep::default());
    let share = Arc::new(ShareUsageElement::with_sink(
        ShareUsageConfig::builder().build(),
        Arc::clone(&sink),
    ));
    let web = WebPipeline::build(
        vec![Arc::clone(&share) as Arc<dyn FlowElement>],
        WebIntegrationOptions::default(),
    )
    .expect("web pipeline builds");
    request.extensions_mut().insert(Ja4(JA4));
    let response = adding_evidence(&web).oneshot(request).await.unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let body = String::from_utf8(body.to_vec()).unwrap();

    drop(web);
    drop(share);
    let documents = sink.0.lock().unwrap();
    assert_eq!(documents.len(), 1, "{documents:?}");
    (status, body, documents[0].clone())
}

#[tokio::test]
async fn evidence_the_application_adds_reaches_the_handler_and_is_shared() {
    let request = Request::builder()
        .method("GET")
        .uri(format!("/?session-id={SESSION_ID}"))
        .header("host", "localhost")
        .header("User-Agent", "Mozilla/5.0")
        .body(Body::empty())
        .unwrap();
    let (status, body, document) = shared_with_added_evidence(request).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, JA4, "the handler reads the added value");
    for shared in [
        format!("<server Name=\"ja4\">{JA4}</server>"),
        format!("<fiftyone Name=\"resource-key\">{RESOURCE_KEY}</fiftyone>"),
    ] {
        assert!(document.contains(&shared), "{shared} in {document}");
    }
}

#[tokio::test]
async fn evidence_the_application_adds_is_shared_from_the_json_endpoint() {
    let request = Request::builder()
        .method("POST")
        .uri("/51dpipeline/json")
        .header("host", "localhost")
        .header("User-Agent", "Mozilla/5.0")
        .header("content-type", "application/x-www-form-urlencoded")
        .body(Body::from(format!("session-id={SESSION_ID}")))
        .unwrap();
    let (status, _, document) = shared_with_added_evidence(request).await;
    assert_eq!(status, StatusCode::OK);
    for shared in [
        format!("<server Name=\"ja4\">{JA4}</server>"),
        format!("<fiftyone Name=\"resource-key\">{RESOURCE_KEY}</fiftyone>"),
    ] {
        assert!(document.contains(&shared), "{shared} in {document}");
    }
}
