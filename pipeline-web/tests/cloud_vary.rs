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

//! The `Vary` header of a web pipeline whose cloud request engine could not
//! reach the cloud service when it was built, and of one with an element that
//! adds headers to its list.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use fiftyone_cloud_request_engine::{
    CloudHttpClient, CloudHttpRequest, CloudHttpResponse, CloudRequestEngine,
};
use fiftyone_pipeline_core::{
    Evidence, EvidenceKeyFilter, EvidenceKeyFilterWhitelist, FlowData, FlowElement,
    PropertyMetaData, Result,
};
use fiftyone_pipeline_web::{serve_json, RequestData, WebIntegrationOptions, WebPipeline};

/// A transport whose evidence keys request fails until `reachable` is set.
#[derive(Default)]
struct Cloud {
    reachable: AtomicBool,
}

impl CloudHttpClient for Cloud {
    fn send(&self, request: &CloudHttpRequest) -> std::result::Result<CloudHttpResponse, String> {
        let ok = |body: &str| {
            Ok(CloudHttpResponse {
                status: 200,
                body: body.to_owned(),
                retry_after: None,
            })
        };
        if request.url.contains("evidencekeys") {
            if self.reachable.load(Ordering::SeqCst) {
                ok(r#"["header.user-agent","header.sec-ch-ua"]"#)
            } else {
                Err("connection refused".to_owned())
            }
        } else if request.url.contains("accessibleproperties") {
            ok(r#"{"Products":{}}"#)
        } else {
            ok(r#"{"device":{"ismobile":true}}"#)
        }
    }
}

struct Request;

impl RequestData for Request {
    fn headers(&self) -> Vec<(String, String)> {
        Vec::new()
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

/// An element that names one header and adds two more for `Vary`, one of them
/// in no list it gives.
struct Unlisted(UnlistedFilter);

struct UnlistedFilter(Option<EvidenceKeyFilterWhitelist>);

impl EvidenceKeyFilter for UnlistedFilter {
    fn include(&self, key: &str) -> bool {
        ["header.user-agent", "header.x-one", "header.x-two"].contains(&key)
    }
    fn named_keys(&self) -> Option<Vec<String>> {
        self.0.as_ref().and_then(EvidenceKeyFilter::named_keys)
    }
    fn unlisted_vary_keys(&self) -> Vec<String> {
        vec!["header.x-two".to_owned(), "header.user-agent".to_owned()]
    }
}

impl FlowElement for Unlisted {
    fn process(&self, _data: &mut FlowData) -> Result<()> {
        Ok(())
    }
    fn data_key(&self) -> &str {
        "unlisted"
    }
    fn evidence_key_filter(&self) -> &dyn EvidenceKeyFilter {
        &self.0
    }
    fn properties(&self) -> &[PropertyMetaData] {
        &[]
    }
}

/// The `Vary` header names the headers an element adds to its list, each
/// once, whether or not the element has a list and whether or not the request
/// had the header. A header the element accepts and gives nowhere is not named.
#[test]
fn vary_names_the_headers_an_element_adds_to_its_list() {
    for named in [
        Some(EvidenceKeyFilterWhitelist::new(["header.user-agent"])),
        None,
    ] {
        let web = WebPipeline::build(
            vec![Arc::new(Unlisted(UnlistedFilter(named)))],
            WebIntegrationOptions::default(),
        )
        .expect("web pipeline builds");
        let mut data = web
            .pipeline()
            .create_flow_data_with(Evidence::builder().build());
        data.process().expect("process errors are suppressed");
        let response = serve_json(&data, &Request, &web.endpoint_options());
        let vary = names(response.header("Vary"));
        for (name, times) in [("x-two", 1), ("user-agent", 1), ("x-one", 0)] {
            assert_eq!(
                vary.iter().filter(|n| *n == name).count(),
                times,
                "{vary:?}"
            );
        }
        let keys = web.pipeline().evidence_key_filter().unlisted_vary_keys();
        assert_eq!(keys, ["header.user-agent", "header.x-two"]);
    }
}

fn names(vary: Option<&str>) -> Vec<String> {
    vary.map(|vary| vary.split(',').map(str::to_owned).collect())
        .unwrap_or_default()
}

#[test]
fn vary_gains_the_cloud_headers_once_discovery_recovers() {
    let cloud = Arc::new(Cloud::default());
    let engine = CloudRequestEngine::builder()
        .resource_key("test-resource-key")
        .endpoint("https://cloud.example.test/api/v4/")
        .http_client(cloud.clone())
        .build()
        .expect("an unreachable cloud does not fail the build");
    assert!(!engine.is_evidence_key_filter_complete());
    let web = WebPipeline::build(vec![Arc::new(engine)], WebIntegrationOptions::default())
        .expect("web pipeline builds");
    let options = web.endpoint_options();
    let serve = || {
        let evidence = Evidence::builder().add("header.user-agent", "UA").build();
        let mut data = web.pipeline().create_flow_data_with(evidence);
        data.process().expect("process errors are suppressed");
        serve_json(&data, &Request, &options)
    };

    let failed = serve();
    assert_eq!(failed.header("Cache-Control"), Some("private, no-cache"));
    let before = names(failed.header("Vary"));
    assert!(before.iter().any(|h| h == "host"), "{before:?}");
    assert!(!before.iter().any(|h| h == "user-agent"), "{before:?}");

    cloud.reachable.store(true, Ordering::SeqCst);
    let answered = serve();
    assert_eq!(
        answered.header("Cache-Control"),
        Some("private, max-age=1800")
    );
    let after = names(answered.header("Vary"));
    assert!(after.iter().any(|h| h == "user-agent"), "{after:?}");
    assert!(after.iter().any(|h| h == "sec-ch-ua"), "{after:?}");
    assert!(after.iter().any(|h| h == "host"), "{after:?}");
    assert!(web.vary_whitelist().include("header.sec-ch-ua"));
}

/// The `Vary` header names `cookie` where the Cloud Request Engine is used.
#[test]
fn vary_names_cookie_where_the_cloud_request_engine_is_used() {
    let cloud = Arc::new(Cloud::default());
    cloud.reachable.store(true, Ordering::SeqCst);
    let engine = CloudRequestEngine::builder()
        .resource_key("test-resource-key")
        .endpoint("https://cloud.example.test/api/v4/")
        .http_client(cloud)
        .build()
        .expect("engine builds");
    let web = WebPipeline::build(vec![Arc::new(engine)], WebIntegrationOptions::default())
        .expect("web pipeline builds");
    let mut data = web
        .pipeline()
        .create_flow_data_with(Evidence::builder().build());
    data.process().expect("process errors are suppressed");
    let response = serve_json(&data, &Request, &web.endpoint_options());
    let vary = names(response.header("Vary"));
    assert_eq!(
        vary.iter().filter(|n| *n == "cookie").count(),
        1,
        "{vary:?}"
    );
}
