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

//! A form posted to a page the middleware serves. The web integration
//! specification lists "All form parameters from POST requests. Key is
//! `query.[parameter name]`" among the Evidence a web integration gives, so
//! the fields reach the pipeline as they do from the JSON endpoint, and the
//! application still reads the body it was sent.

use std::sync::{Arc, Mutex};

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use axum::routing::post;
use axum::Router;
use fiftyone_pipeline_core::FlowElement;
use fiftyone_pipeline_engines_fiftyone::{
    ShareUsageConfig, ShareUsageElement, UsageBatch, UsageSink,
};
use fiftyone_pipeline_web::{WebIntegrationOptions, WebPipeline};
use fiftyone_pipeline_web_axum::{register, FiftyOneResult, FiftyOneState};
use tower::ServiceExt;

const FORM: &str = "51D_Anything=from-the-form&other=value+two";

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

/// The page answers with the form field the request view holds, then the body
/// it was given, on two lines.
async fn page(result: FiftyOneResult, body: String) -> String {
    let field = result.with(|data| {
        data.evidence()
            .http_request()
            .and_then(|request| request.get("query.51D_Anything"))
            .unwrap_or("none")
            .to_owned()
    });
    format!("{field}\n{body}")
}

/// A POST of `body` to the page with the headers given. Gives the status, the
/// page's answer and the one usage sharing document.
async fn send(headers: &[(&str, String)], body: String) -> (StatusCode, String, String) {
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
        Router::new().route("/", post(page)),
        FiftyOneState::from_web_pipeline(&web),
    );

    let mut request = Request::builder()
        .method("POST")
        .uri("/")
        .header("host", "localhost")
        .header("User-Agent", "Mozilla/5.0");
    for (name, value) in headers {
        request = request.header(*name, value.as_str());
    }
    let response = app
        .oneshot(request.body(Body::from(body)).unwrap())
        .await
        .unwrap();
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

fn form_headers(content_type: &str) -> Vec<(&'static str, String)> {
    vec![
        ("content-type", content_type.to_owned()),
        ("content-length", FORM.len().to_string()),
    ]
}

const SHARED: &str = "<query Name=\"51D_Anything\">from-the-form</query>";

#[tokio::test]
async fn a_form_posted_to_a_page_is_evidence_and_the_page_still_reads_it() {
    let (status, answer, document) = send(
        &form_headers("application/x-www-form-urlencoded"),
        FORM.to_owned(),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(answer, format!("from-the-form\n{FORM}"));
    assert!(document.contains(SHARED), "{SHARED} in {document}");
}

#[tokio::test]
async fn the_content_type_may_have_a_charset_and_any_case() {
    let (status, answer, document) = send(
        &form_headers("Application/X-WWW-Form-URLEncoded; charset=UTF-8"),
        FORM.to_owned(),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(answer, format!("from-the-form\n{FORM}"));
    assert!(document.contains(SHARED), "{SHARED} in {document}");
}

#[tokio::test]
async fn another_body_is_left_unread() {
    let (status, answer, document) = send(&form_headers("text/plain"), FORM.to_owned()).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(answer, format!("none\n{FORM}"));
    assert!(!document.contains("51D_Anything"), "{document}");
}

#[tokio::test]
async fn a_form_with_no_length_is_passed_on_unread() {
    let (status, answer, document) = send(
        &[(
            "content-type",
            "application/x-www-form-urlencoded".to_owned(),
        )],
        FORM.to_owned(),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(answer, format!("none\n{FORM}"));
    assert!(!document.contains("51D_Anything"), "{document}");
}

#[tokio::test]
async fn a_form_larger_than_the_limit_is_passed_on_unread() {
    // 64 KiB is the most the middleware reads.
    let large = format!("{FORM}&padding={}", "x".repeat(64 * 1024));
    let (status, answer, document) = send(
        &[
            (
                "content-type",
                "application/x-www-form-urlencoded".to_owned(),
            ),
            ("content-length", large.len().to_string()),
        ],
        large.clone(),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(answer, format!("none\n{large}"));
    assert!(!document.contains("51D_Anything"), "{document}");
}
