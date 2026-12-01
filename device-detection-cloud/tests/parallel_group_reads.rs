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

//! The elements of a parallel group read the device data and the hardware
//! profiles the cloud engines added before the group with the reads of
//! `FlowData` that need no `unsafe`.
//!
//! The parallel processing specification makes a member responsible for the
//! thread safety of its reads only of element data that reads from a results
//! instance. Cloud data holds the values the response gave and reads
//! nothing, so its types are `Sync`, and `get`, `get_str`,
//! `get_from_element` and `get_evidence_or_property` give it to every member
//! of the group. The cloud is a fake transport, so no network is touched.

use std::sync::{Arc, Mutex};

use fiftyone_cloud_request_engine::{
    CloudHttpClient, CloudHttpRequest, CloudHttpResponse, CloudRequestEngine,
};
use fiftyone_device_detection_cloud::{
    DeviceData, DeviceDataCloud, DeviceDetectionCloudEngine, HardwareProfileCloudEngine,
    MultiDeviceDataCloud, DEVICE_DATA_KEY, HARDWARE_DATA_KEY,
};
use fiftyone_pipeline_core::{
    ElementData, Evidence, EvidenceKeyFilter, EvidenceKeyFilterWhitelist, FlowData, FlowElement,
    Pipeline, PropertyMetaData, PropertyValue, Result,
};

/// A response holding a device and two hardware profiles.
const RESPONSE: &str = r#"{
    "device": {
        "ismobile": true,
        "platformname": "Android",
        "browsername": "Chrome Mobile",
        "hardwarevendor": null,
        "hardwarevendornullreason": "The value cannot be determined until more evidence is provided."
    },
    "hardware": {
        "profiles": [
            { "hardwarevendor": "Apple", "hardwaremodel": "iPhone11,8" },
            { "hardwarevendor": "Samsung", "hardwaremodel": "SM-G960U" }
        ]
    },
    "javascriptProperties": []
}"#;

/// The products the resource key grants.
const ACCESSIBLE_PROPERTIES: &str = r#"{
    "Products": {
        "device": {
            "DataTier": "CloudV4",
            "Properties": [
                { "Name": "IsMobile", "Type": "Bool", "Category": "Device" },
                { "Name": "PlatformName", "Type": "String", "Category": "Software" },
                { "Name": "BrowserName", "Type": "String", "Category": "Browser" },
                { "Name": "HardwareVendor", "Type": "String", "Category": "Hardware" }
            ]
        },
        "hardware": {
            "DataTier": "CloudV4",
            "Properties": [
                {
                    "Name": "Profiles",
                    "Type": "Array",
                    "Category": "",
                    "ItemProperties": [
                        { "Name": "HardwareVendor", "Type": "String", "Category": "Hardware" },
                        { "Name": "HardwareModel", "Type": "String", "Category": "Hardware" }
                    ]
                }
            ]
        }
    }
}"#;

/// A transport that answers the cloud endpoints from the fixtures above.
struct FakeCloud;

impl CloudHttpClient for FakeCloud {
    fn send(&self, request: &CloudHttpRequest) -> std::result::Result<CloudHttpResponse, String> {
        let body = if request.url.contains("accessibleproperties") {
            ACCESSIBLE_PROPERTIES
        } else if request.url.contains("evidencekeys") {
            r#"["header.user-agent","query.tac"]"#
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
    /// IsMobile, through `get` and [`DEVICE_DATA_KEY`].
    is_mobile: Option<bool>,
    /// PlatformName, through `get` and the cloud engine's own key.
    platform_name: Option<String>,
    /// BrowserName, through `get_str` and the dynamic bag.
    browser_name: Option<PropertyValue>,
    /// The reason HardwareVendor has no value, through `get_from_element`.
    hardware_vendor_reason: Option<String>,
    /// PlatformName, through `get_evidence_or_property`.
    searched: Option<PropertyValue>,
    /// The vendor of each hardware profile, through `get` and
    /// [`HARDWARE_DATA_KEY`].
    profile_vendors: Option<Vec<String>>,
    /// How many profiles the dynamic bag lists, through `get_str`.
    listed_profiles: Option<usize>,
}

/// What a member reading the data from before the group reads.
fn expected() -> Reads {
    Reads {
        is_mobile: Some(true),
        platform_name: Some("Android".to_owned()),
        browser_name: Some(PropertyValue::String("Chrome Mobile".to_owned())),
        hardware_vendor_reason: Some(
            "The value cannot be determined until more evidence is provided.".to_owned(),
        ),
        searched: Some(PropertyValue::String("Android".to_owned())),
        profile_vendors: Some(vec!["Apple".to_owned(), "Samsung".to_owned()]),
        listed_profiles: Some(2),
    }
}

/// An element of the group that reads the cloud data from before the group
/// with each of the reads that need no `unsafe`, and keeps what it read.
struct Member {
    key: &'static str,
    device_engine: Arc<DeviceDetectionCloudEngine>,
    filter: EvidenceKeyFilterWhitelist,
    read: Mutex<Option<Reads>>,
}

impl Member {
    fn new(key: &'static str, device_engine: &Arc<DeviceDetectionCloudEngine>) -> Arc<Self> {
        Arc::new(Member {
            key,
            device_engine: Arc::clone(device_engine),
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
        let device_engine: &dyn FlowElement = self.device_engine.as_ref();
        let reads = Reads {
            is_mobile: data
                .get(DEVICE_DATA_KEY)
                .and_then(|device| device.is_mobile().value().ok().copied()),
            platform_name: data
                .get(DeviceDetectionCloudEngine::DATA_KEY)
                .and_then(|device| device.platform_name().value().ok().cloned()),
            browser_name: data
                .get_str("device")
                .and_then(|device| device.get("browsername").ok()),
            hardware_vendor_reason: data
                .get_from_element(device_engine)
                .and_then(|device| device.get("hardwarevendor").err())
                .map(|reason| reason.message),
            searched: data.get_evidence_or_property("platformname").ok(),
            profile_vendors: data.get(HARDWARE_DATA_KEY).map(|hardware| {
                hardware
                    .profiles()
                    .iter()
                    .filter_map(|profile| profile.hardware_vendor().value().ok().cloned())
                    .collect()
            }),
            listed_profiles: data.get_str("hardware").and_then(|hardware| {
                match hardware.get("profiles") {
                    Ok(PropertyValue::ElementDataList(profiles)) => Some(profiles.len()),
                    _ => None,
                }
            }),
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

/// Every member of a group reads the cloud device data and hardware profiles
/// from before the group, with the reads that need no `unsafe`, and gets the
/// values the response gave.
#[test]
fn group_members_read_the_cloud_data_from_before_the_group() {
    let request_engine = Arc::new(
        CloudRequestEngine::builder()
            .resource_key("test-resource-key")
            .http_client(Arc::new(FakeCloud))
            .build()
            .expect("the request engine builds"),
    );
    let device_engine = Arc::new(
        DeviceDetectionCloudEngine::builder()
            .cloud_request_engine(Arc::clone(&request_engine))
            .build(),
    );
    let hardware_engine = HardwareProfileCloudEngine::builder()
        .cloud_request_engine(Arc::clone(&request_engine))
        .build();
    let members = [
        Member::new("first", &device_engine),
        Member::new("second", &device_engine),
        Member::new("third", &device_engine),
    ];
    let pipeline = Pipeline::builder()
        .add_element(request_engine)
        .add_element(Arc::clone(&device_engine) as Arc<dyn FlowElement>)
        .add_element(Arc::new(hardware_engine))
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
                .add("header.user-agent", "Mozilla/5.0 (Linux; Android 8.0)")
                .add("query.tac", "35925406")
                .build(),
        );
        data.process().expect("processing succeeds");
        assert!(data.errors().is_empty(), "{:?}", data.errors());
        for member in &members {
            assert_eq!(member.last_read(), Some(expected()), "{}", member.key);
        }
    }
}

/// The cloud data types are `Sync` and say so, so the safe reads give them
/// to a member of a group, as the test above shows through a pipeline.
#[test]
fn the_cloud_data_types_are_sync_and_say_so() {
    fn assert_sync<T: Sync>() {}
    assert_sync::<DeviceDataCloud>();
    assert_sync::<MultiDeviceDataCloud>();
    assert!(DeviceDataCloud::new().as_sync().is_some());
    assert!(MultiDeviceDataCloud::new().as_sync().is_some());
}
