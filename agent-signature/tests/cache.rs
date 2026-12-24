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

//! A results cache on device detection and the IsCrawler the element sets.
//! The specification lets an engine whose data another element writes keep
//! a cache that stores a copy of the data and gives each request a copy of
//! its own. The aspect engine's cache does that, so the value the element
//! sets stays with its own request.

use fiftyone_agent_signature_test_helpers as common;

use std::any::Any;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use fiftyone_agent_signature::AgentSignatureElement;
use fiftyone_pipeline_core::{
    ElementData, Evidence, EvidenceKeyFilter, EvidenceKeyFilterWhitelist, FlowData, FlowElement,
    MapElementData, NoValueError, Pipeline, PropertyMetaData, PropertyValue, PropertyValueType,
    Result, TypedKey,
};
use fiftyone_pipeline_engines::{
    AspectData, AspectEngine, AspectEngineBase, AspectPropertyMetaData,
};

use common::*;

/// Device data that takes a set value, as device detection's own data does,
/// and can be held in a results cache.
#[derive(Clone)]
struct CachedDevice {
    values: MapElementData,
    engine_keys: Vec<String>,
}

impl ElementData for CachedDevice {
    fn get(&self, name: &str) -> std::result::Result<PropertyValue, NoValueError> {
        self.values.get(name)
    }
    fn keys(&self) -> Vec<String> {
        self.values.keys()
    }
    fn set_value(&mut self, name: &str, value: PropertyValue) -> bool {
        self.values.set_value(name, value)
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

impl AspectData for CachedDevice {
    fn engine_keys(&self) -> &[String] {
        &self.engine_keys
    }
    fn cache_hit(&self) -> bool {
        false
    }
}

/// Device detection with a results cache, keyed by the user agent, that
/// counts how often it works a result out.
struct CachedDeviceDetection {
    base: AspectEngineBase<CachedDevice>,
    filter: EvidenceKeyFilterWhitelist,
    properties: Vec<PropertyMetaData>,
    aspect_properties: Vec<AspectPropertyMetaData>,
    calls: Arc<AtomicUsize>,
}

impl CachedDeviceDetection {
    const KEY: TypedKey<CachedDevice> = TypedKey::new("device");

    fn new(calls: Arc<AtomicUsize>) -> Self {
        CachedDeviceDetection {
            base: AspectEngineBase::new().with_cache(100, 1),
            filter: EvidenceKeyFilterWhitelist::new(["header.user-agent"]),
            properties: vec![PropertyMetaData::new(
                "IsCrawler",
                "device",
                PropertyValueType::Bool,
            )],
            aspect_properties: vec![AspectPropertyMetaData::new(
                "IsCrawler",
                "device",
                PropertyValueType::Bool,
            )],
            calls,
        }
    }
}

impl FlowElement for CachedDeviceDetection {
    fn process(&self, data: &mut FlowData) -> Result<()> {
        self.base
            .process_with_cache(data, &self.filter, Self::KEY, |_| {
                self.calls.fetch_add(1, Ordering::SeqCst);
                Ok(CachedDevice {
                    values: MapElementData::new().set("IsCrawler", false),
                    engine_keys: vec!["device".to_owned()],
                })
            })
    }
    fn data_key(&self) -> &str {
        "device"
    }
    fn evidence_key_filter(&self) -> &dyn EvidenceKeyFilter {
        &self.filter
    }
    fn properties(&self) -> &[PropertyMetaData] {
        &self.properties
    }
}

impl AspectEngine for CachedDeviceDetection {
    fn data_source_tier(&self) -> &str {
        "Lite"
    }
    fn aspect_properties(&self) -> &[AspectPropertyMetaData] {
        &self.aspect_properties
    }
}

fn is_crawler(data: &FlowData) -> PropertyValue {
    data.get_str("device")
        .expect("the device data")
        .get("IsCrawler")
        .expect("IsCrawler has a value")
}

/// A signed request and then an unsigned one with the same user agent. The
/// second is served from the cache, and IsCrawler is set only for the
/// first.
#[test]
fn a_cached_result_keeps_the_set_is_crawler_to_its_own_request() {
    let calls = Arc::new(AtomicUsize::new(0));
    let element = AgentSignatureElement::builder()
        .set_http_client(Arc::new(FakeClient::default().with(
            DIRECTORY_URL,
            FakeResponse::directory(test_key_directory(None)),
        )))
        .build()
        .expect("the element");
    let pipeline = Pipeline::builder()
        .add_element(Arc::new(CachedDeviceDetection::new(Arc::clone(&calls))))
        .add_element(Arc::new(element))
        .build()
        .expect("the pipeline");
    let user_agent = ("header.user-agent", "Mozilla/5.0 Chrome/131.0.0.0");

    let signed = Signer::default().sign();
    let mut evidence = Evidence::builder().add(user_agent.0, user_agent.1);
    for (key, value) in signed_evidence(&signed) {
        evidence = evidence.add(key, value);
    }
    let mut first = pipeline.create_flow_data_with(evidence.build());
    first.process().expect("the signed request");
    assert_eq!(is_crawler(&first), PropertyValue::Bool(true));

    let mut second =
        pipeline.create_flow_data_with(Evidence::builder().add(user_agent.0, user_agent.1).build());
    second.process().expect("the unsigned request");
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "the second was a cache hit"
    );
    assert_eq!(is_crawler(&second), PropertyValue::Bool(false));
    assert_eq!(is_crawler(&first), PropertyValue::Bool(true));
}
