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

//! What the Agent Signature element's scheme and settings do to the `ETag` and
//! the `Vary` header of the client-side endpoints, and a signature passed on in
//! a form.

use std::sync::Arc;

use fiftyone_agent_signature::constants::{REASON_FORWARDED_NOT_TRUSTED, STATUS_UNVERIFIED};
use fiftyone_agent_signature::{AgentSignatureElement, HttpClient, HttpRequest, HttpResponse};
use fiftyone_pipeline_core::{
    Evidence, EvidenceKeyFilter, EvidenceKeyFilterWhitelist, FlowData, FlowElement,
    PropertyMetaData, Result as PipelineResult,
};
use fiftyone_pipeline_web::{
    build_evidence, compute_etag, serve_json, WebIntegrationOptions, WebPipeline,
};
use fiftyone_pipeline_web_axum::AxumRequestData;

const GATEWAY_HEADERS: [&str; 3] = ["forwarded", "x-origin-proto", "x-forwarded-proto"];

/// Reaches nothing, as no request here has a signature.
struct NoNetwork;

impl HttpClient for NoNetwork {
    fn get(&self, _request: &HttpRequest<'_>) -> Result<HttpResponse, String> {
        Err("no network here".to_owned())
    }
}

/// An element that accepts and publishes `header.x-forwarded-proto`.
struct Publishes(EvidenceKeyFilterWhitelist);

impl FlowElement for Publishes {
    fn process(&self, _data: &mut FlowData) -> PipelineResult<()> {
        Ok(())
    }

    fn data_key(&self) -> &str {
        "publishes"
    }

    fn evidence_key_filter(&self) -> &dyn EvidenceKeyFilter {
        &self.0
    }

    fn properties(&self) -> &[PropertyMetaData] {
        &[]
    }
}

fn web_pipeline(fixed: Option<&str>, trusted: bool) -> WebPipeline {
    web_pipeline_with(fixed, trusted, Vec::new())
}

fn web_pipeline_with(
    fixed: Option<&str>,
    trusted: bool,
    others: Vec<Arc<dyn FlowElement>>,
) -> WebPipeline {
    let mut builder = AgentSignatureElement::builder()
        .set_http_client(Arc::new(NoNetwork))
        .set_trust_forwarded_evidence(trusted);
    if let Some(scheme) = fixed {
        builder = builder.set_fixed_scheme(scheme);
    }
    let mut elements: Vec<Arc<dyn FlowElement>> = vec![Arc::new(builder.build().unwrap())];
    elements.extend(others);
    WebPipeline::build(elements, WebIntegrationOptions::default()).unwrap()
}

const SETTINGS: [(Option<&str>, bool); 4] = [
    (None, true),
    (None, false),
    (Some("https"), true),
    (Some("https"), false),
];

/// The four keys that settle the scheme are in the ETag where no fixed scheme
/// is set, and out of it where one is. An empty value is not a missing key.
#[test]
fn the_etag_covers_what_settles_the_scheme() {
    for (fixed, trusted) in SETTINGS {
        let web = web_pipeline(fixed, trusted);
        let tag = |key: &str, value: Option<&str>| {
            let mut evidence = Evidence::builder()
                .add("header.host", "example.com")
                .add("header.protocol", "https");
            if let Some(value) = value {
                evidence = evidence.add(key, value);
            }
            let data = web.pipeline().create_flow_data_with(evidence.build());
            compute_etag(&data, data.evidence_key_filter())
        };
        for (key, first, second) in [
            ("server.request-scheme", Some("http"), Some("https")),
            ("server.request-scheme", Some(""), None),
            ("header.forwarded", Some("proto=http"), Some("proto=https")),
            ("header.x-origin-proto", Some("http"), Some("https")),
            ("header.x-forwarded-proto", Some("http"), Some("https")),
        ] {
            assert_eq!(
                tag(key, first) == tag(key, second),
                fixed.is_some(),
                "{key} {fixed:?} {trusted}"
            );
            assert_eq!(tag(key, first), tag(key, first));
        }
    }
}

/// The Vary header names a gateway's three headers where they count, whether
/// or not the request has them, and one of them wherever another element
/// publishes it.
#[test]
fn the_vary_header_names_a_gateways_headers_where_they_count() {
    for (fixed, trusted) in SETTINGS {
        for published in [None, Some("x-forwarded-proto")] {
            let others = published.map(|name| {
                Arc::new(Publishes(EvidenceKeyFilterWhitelist::new([format!(
                    "header.{name}"
                )]))) as Arc<dyn FlowElement>
            });
            check_vary(fixed, trusted, published, others.into_iter().collect());
        }
    }
}

fn check_vary(
    fixed: Option<&str>,
    trusted: bool,
    published: Option<&str>,
    others: Vec<Arc<dyn FlowElement>>,
) {
    let web = web_pipeline_with(fixed, trusted, others);
    let mut data = web
        .pipeline()
        .create_flow_data_with(Evidence::builder().build());
    data.process().unwrap();
    let headers = axum::http::HeaderMap::new();
    let uri = axum::http::Uri::from_static("/51dpipeline/json");
    let request = AxumRequestData::new(&headers, &uri);
    let response = serve_json(&data, &request, &web.endpoint_options());
    let vary: Vec<&str> = response.header("Vary").unwrap().split(',').collect();
    assert!(vary.contains(&"signature"), "{vary:?}");
    for name in GATEWAY_HEADERS {
        assert_eq!(
            vary.contains(&name),
            (trusted && fixed.is_none()) || published == Some(name),
            "{name} {fixed:?} {trusted} {published:?} {vary:?}"
        );
    }
}

/// A form field is evidence under the same prefix as a query parameter, so a
/// signature passed on in a form says so too.
#[test]
fn a_signature_passed_on_in_a_form_says_so() {
    let web = web_pipeline(None, false);
    let headers = axum::http::HeaderMap::new();
    let uri = axum::http::Uri::from_static("/");
    let request = AxumRequestData::new(&headers, &uri).with_form_body(
        "signature=sig1%3D%3AYQ%3D%3D%3A\
         &signature-input=sig1%3D%28%22%40authority%22%29%3Btag%3D%22web-bot-auth%22",
    );
    let evidence = build_evidence(&request, web.pipeline().evidence_key_filter());
    assert_eq!(evidence.get("query.signature"), Some("sig1=:YQ==:"));
    let mut data = web.pipeline().create_flow_data_with(evidence);
    data.process().unwrap();
    let result = data.get(AgentSignatureElement::KEY).unwrap();
    assert_eq!(result.agent_signature().value().unwrap(), STATUS_UNVERIFIED);
    assert_eq!(
        result.agent_signature_reason().value().unwrap(),
        REASON_FORWARDED_NOT_TRUSTED
    );
}
