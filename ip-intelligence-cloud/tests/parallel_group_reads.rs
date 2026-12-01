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

//! The elements of a parallel group read the IP Intelligence data the cloud
//! engine added before the group with the reads of `FlowData` that need no
//! `unsafe`.
//!
//! The parallel processing specification makes a member responsible for the
//! thread safety of its reads only of element data that reads from a results
//! instance. Cloud data holds the values the response gave and reads
//! nothing, so its type is `Sync`, and `get`, `get_str`, `get_from_element`
//! and `get_evidence_or_property` give it to every member of the group. The
//! cloud is a fake transport, so no network is touched.

use std::sync::{Arc, Mutex};

use fiftyone_cloud_request_engine::{
    CloudHttpClient, CloudHttpRequest, CloudHttpResponse, CloudRequestEngine,
};
use fiftyone_ip_intelligence_cloud::{
    IpIntelligenceCloudEngine, IpIntelligenceData, IpIntelligenceDataCloud, IP_DATA_KEY,
    IP_DATA_KEY_NAME,
};
use fiftyone_pipeline_core::{
    ElementData, Evidence, EvidenceKeyFilter, EvidenceKeyFilterWhitelist, FlowData, FlowElement,
    Pipeline, PropertyMetaData, PropertyValue, Result,
};

/// The products the resource key grants.
const ACCESSIBLE_PROPERTIES: &str = r#"{"Products":{"ip":{"DataTier":"CloudV4","Properties":[
    {"Name":"Country","Type":"String","Category":"Location"},
    {"Name":"RegisteredName","Type":"String","Category":"Network"},
    {"Name":"CountryCodesGeographical","Type":"WeightedString","Category":"Location"}]}}}"#;

/// A response giving Country and a weighted country list, and RegisteredName
/// as null with a reason.
const RESPONSE: &str = r#"{"ip":{
    "country":"United Kingdom",
    "registeredname":null,
    "registerednamenullreason":"No registration for this range.",
    "countrycodesgeographical":[
        {"rawweighting":49151,"value":"gb"},
        {"rawweighting":16384,"value":"ie"}]}}"#;

/// A transport that answers the cloud endpoints from the fixtures above.
struct FakeCloud;

impl CloudHttpClient for FakeCloud {
    fn send(&self, request: &CloudHttpRequest) -> std::result::Result<CloudHttpResponse, String> {
        let body = if request.url.contains("accessibleproperties") {
            ACCESSIBLE_PROPERTIES
        } else if request.url.contains("evidencekeys") {
            r#"["query.client-ip"]"#
        } else {
            RESPONSE
        };
        Ok(CloudHttpResponse {
            status: 200,
            body: body.to_owned(),
            retry_after: None,
        })
    }
}

/// What a member of the group read from the data added before the group.
#[derive(Debug, Clone, PartialEq)]
struct Reads {
    /// Country, through `get` and [`IP_DATA_KEY`].
    country: Option<String>,
    /// The first of CountryCodesGeographical, through `get` and the cloud
    /// engine's own key.
    first_country_code: Option<String>,
    /// Country, through `get_str` and the dynamic bag.
    by_name: Option<PropertyValue>,
    /// The reason RegisteredName has no value, through `get_from_element`.
    registered_name_reason: Option<String>,
    /// Country, through `get_evidence_or_property`.
    searched: Option<PropertyValue>,
}

/// What a member reading the data from before the group reads.
fn expected() -> Reads {
    Reads {
        country: Some("United Kingdom".to_owned()),
        first_country_code: Some("gb".to_owned()),
        by_name: Some(PropertyValue::String("United Kingdom".to_owned())),
        registered_name_reason: Some("No registration for this range.".to_owned()),
        searched: Some(PropertyValue::String("United Kingdom".to_owned())),
    }
}

/// An element of the group that reads the cloud data from before the group
/// with each of the reads that need no `unsafe`, and keeps what it read.
struct Member {
    key: &'static str,
    engine: Arc<IpIntelligenceCloudEngine>,
    filter: EvidenceKeyFilterWhitelist,
    read: Mutex<Option<Reads>>,
}

impl Member {
    fn new(key: &'static str, engine: &Arc<IpIntelligenceCloudEngine>) -> Arc<Self> {
        Arc::new(Member {
            key,
            engine: Arc::clone(engine),
            filter: EvidenceKeyFilterWhitelist::default(),
            read: Mutex::new(None),
        })
    }

    fn last_read(&self) -> Option<Reads> {
        self.read.lock().unwrap().clone()
    }
}

impl FlowElement for Member {
    fn process(&self, data: &mut FlowData) -> Result<()> {
        let engine: &dyn FlowElement = self.engine.as_ref();
        let reads = Reads {
            country: data
                .get(IP_DATA_KEY)
                .and_then(|ip| ip.country().value().ok().cloned()),
            first_country_code: data
                .get(IpIntelligenceCloudEngine::DATA_KEY)
                .and_then(|ip| {
                    ip.country_codes_geographical()
                        .value()
                        .ok()
                        .and_then(|codes| codes.first().map(|code| code.value.clone()))
                }),
            by_name: data
                .get_str(IP_DATA_KEY_NAME)
                .and_then(|ip| ip.get("country").ok()),
            registered_name_reason: data
                .get_from_element(engine)
                .and_then(|ip| ip.get("registeredname").err())
                .map(|reason| reason.message),
            searched: data.get_evidence_or_property("country").ok(),
        };
        *self.read.lock().unwrap() = Some(reads);
        Ok(())
    }

    fn data_key(&self) -> &str {
        self.key
    }

    fn evidence_key_filter(&self) -> &dyn EvidenceKeyFilter {
        &self.filter
    }

    fn properties(&self) -> &[PropertyMetaData] {
        &[]
    }
}

/// Every member of a group reads the cloud IP Intelligence data from before
/// the group, with the reads that need no `unsafe`, and gets the values the
/// response gave.
#[test]
fn group_members_read_the_cloud_data_from_before_the_group() {
    let request_engine = Arc::new(
        CloudRequestEngine::builder()
            .resource_key("test-resource-key")
            .http_client(Arc::new(FakeCloud))
            .build()
            .expect("the request engine builds"),
    );
    let engine = Arc::new(
        IpIntelligenceCloudEngine::builder()
            .cloud_request_engine(Arc::clone(&request_engine))
            .build()
            .expect("the engine builds"),
    );
    let members = [
        Member::new("first", &engine),
        Member::new("second", &engine),
        Member::new("third", &engine),
    ];
    let pipeline = Pipeline::builder()
        .add_element(request_engine)
        .add_element(Arc::clone(&engine) as Arc<dyn FlowElement>)
        .add_parallel_elements(
            members
                .iter()
                .map(|member| Arc::clone(member) as Arc<dyn FlowElement>),
        )
        .build()
        .expect("the pipeline builds");

    for _ in 0..20 {
        let mut data = pipeline.create_flow_data_with(
            Evidence::builder()
                .add("query.client-ip", "192.0.2.1")
                .build(),
        );
        data.process().expect("processing succeeds");
        assert!(data.errors().is_empty(), "{:?}", data.errors());
        for member in &members {
            assert_eq!(member.last_read(), Some(expected()), "{}", member.key);
        }
    }
}

/// The cloud data type is `Sync` and says so, so the safe reads give it to
/// a member of a group, as the test above shows through a pipeline.
#[test]
fn the_cloud_data_type_is_sync_and_says_so() {
    fn assert_sync<T: Sync>() {}
    assert_sync::<IpIntelligenceDataCloud>();
    assert!(IpIntelligenceDataCloud::new(IP_DATA_KEY_NAME)
        .as_sync()
        .is_some());
}
