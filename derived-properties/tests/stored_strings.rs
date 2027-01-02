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

//! Scripts over Device Detection's own data, which reads a Boolean from the
//! text a data file stores.

use std::sync::Arc;

use fiftyone_derived_properties::{
    BuiltInScript, DerivedPropertyElement, DERIVED_DEFAULT_ELEMENT_DATA_KEY,
};
use fiftyone_device_detection_shared::{DeviceDataBase, DevicePropertyReader, DEVICE_DATA_KEY};
use fiftyone_pipeline_core::{
    EvidenceKeyFilter, EvidenceKeyFilterWhitelist, FlowData, FlowElement, MapElementData, Pipeline,
    PropertyMetaData, PropertyValue, PropertyValueType, Result, TypedKey,
};

/// What a data file stores for each property once the browser is measured.
const STORED: [(&str, &str); 8] = [
    ("iscrawler", "False"),
    ("isheadless", "False"),
    ("haswebdriver", "False"),
    ("isvisible", "True"),
    ("browserreleaseyear", "2026"),
    ("browserreleaseage", "1"),
    ("browserpreviewyear", "2026"),
    ("browserpreviewage", "2"),
];

/// Reads each property as the on-premise engine does: a number as an integer
/// and the rest as a Boolean that is true only for `True`.
struct StoredReader {
    names: Vec<String>,
    texts: Vec<String>,
}

impl StoredReader {
    /// The properties of [`STORED`], with `text` for the two the JavaScript
    /// measures.
    fn measured_as(text: &str) -> Self {
        StoredReader {
            names: STORED.iter().map(|(name, _)| (*name).to_owned()).collect(),
            texts: STORED
                .iter()
                .map(|(name, stored)| match *name {
                    "haswebdriver" | "isvisible" => text.to_owned(),
                    _ => (*stored).to_owned(),
                })
                .collect(),
        }
    }
}

impl DevicePropertyReader for StoredReader {
    fn property_names(&self) -> &[String] {
        &self.names
    }

    fn position(&self, name: &str) -> Option<usize> {
        self.names.iter().position(|known| known == name)
    }

    fn read_property(&self, position: usize) -> std::result::Result<Option<PropertyValue>, String> {
        let text = &self.texts[position];
        Ok(Some(match text.parse::<i64>() {
            Ok(number) => PropertyValue::Integer(number),
            Err(_) => PropertyValue::Bool(text == "True"),
        }))
    }

    fn holds_values_as_strings(&self) -> bool {
        true
    }

    fn read_stored_string(
        &self,
        position: usize,
    ) -> Option<std::result::Result<std::result::Result<String, Option<String>>, String>> {
        Some(Ok(Ok(self.texts[position].clone())))
    }
}

/// An element that writes Device Detection's own data.
struct DeviceElement {
    text: Option<&'static str>,
    filter: EvidenceKeyFilterWhitelist,
    properties: Vec<PropertyMetaData>,
}

impl DeviceElement {
    /// Data that stores `text` for the two properties the JavaScript
    /// measures, or for [`None`] data that holds each as a `false` with no
    /// text, as a cloud engine's does.
    fn new(text: Option<&'static str>) -> Self {
        DeviceElement {
            text,
            filter: EvidenceKeyFilterWhitelist::new(Vec::<&str>::new()),
            properties: STORED
                .iter()
                .map(|(name, _)| PropertyMetaData::new(*name, "device", PropertyValueType::String))
                .collect(),
        }
    }
}

impl FlowElement for DeviceElement {
    fn process(&self, data: &mut FlowData) -> Result<()> {
        data.get_or_add(DEVICE_DATA_KEY, || match self.text {
            Some(text) => DeviceDataBase::new().with_reader(StoredReader::measured_as(text)),
            None => {
                STORED
                    .iter()
                    .fold(DeviceDataBase::new(), |device, (name, stored)| match stored
                        .parse::<i64>()
                    {
                        Ok(number) => device.set(name, number),
                        Err(_) => device.set(name, false),
                    })
            }
        })?;
        Ok(())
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

/// An element that writes the IP Intelligence properties HumanConfidence
/// reads, for an address people browse from.
struct IpElement {
    filter: EvidenceKeyFilterWhitelist,
    properties: Vec<PropertyMetaData>,
}

impl IpElement {
    fn new() -> Self {
        IpElement {
            filter: EvidenceKeyFilterWhitelist::new(Vec::<&str>::new()),
            properties: ["HumanProbability", "ConnectionType"]
                .iter()
                .map(|name| PropertyMetaData::new(*name, "ip", PropertyValueType::String))
                .collect(),
        }
    }
}

impl FlowElement for IpElement {
    fn process(&self, data: &mut FlowData) -> Result<()> {
        data.get_or_add(TypedKey::<MapElementData>::new("ip"), || {
            MapElementData::new()
                .set("HumanProbability", 9i64)
                .set("ConnectionType", "Broadband")
        })?;
        Ok(())
    }

    fn data_key(&self) -> &str {
        "ip"
    }

    fn evidence_key_filter(&self) -> &dyn EvidenceKeyFilter {
        &self.filter
    }

    fn properties(&self) -> &[PropertyMetaData] {
        &self.properties
    }
}

/// A script of one rule on `device.IsVisible`, which gives `yes` where the
/// rule passes and `no` otherwise.
fn script(name: &str, when: &str) -> String {
    format!(
        "Format: 1\n\
         Name: {name}\n\
         Version: \"1.0.0\"\n\
         Output:\n\
         \x20 Name: {name}\n\
         \x20 Description: Whether the rule passes.\n\
         \x20 ValueType: string\n\
         \x20 IsList: false\n\
         Rules:\n\
         \x20 - When: {when}\n\
         \x20   Then: \"yes\"\n\
         \x20 - Else: \"no\"\n"
    )
}

/// The flow data once `element` has run over the device data.
fn processed(text: Option<&'static str>, element: DerivedPropertyElement) -> FlowData {
    let pipeline = Pipeline::builder()
        .add_element(Arc::new(DeviceElement::new(text)))
        .add_element(Arc::new(IpElement::new()))
        .add_element(Arc::new(element))
        .build()
        .expect("the pipeline builds");
    let mut data = pipeline.create_flow_data();
    data.process().expect("processing succeeds");
    data
}

/// What each derived property gives over the device data, in order.
fn derived(text: Option<&'static str>, scripts: &[(&str, String)]) -> Vec<Option<String>> {
    let builder = scripts.iter().fold(
        DerivedPropertyElement::builder(),
        |builder, (name, text)| builder.add_script(name, text),
    );
    let element = builder.build().expect("the scripts are sound");
    let data = processed(text, element);
    let derived = data
        .get_str(DERIVED_DEFAULT_ELEMENT_DATA_KEY)
        .expect("derived data");
    scripts
        .iter()
        .map(|(name, _)| {
            derived
                .get(name)
                .ok()
                .and_then(|value| value.as_str().map(str::to_owned))
        })
        .collect()
}

#[test]
fn your_own_script_on_a_boolean_has_no_value_where_the_data_stores_unknown() {
    let scripts = [
        (
            "InView",
            script("InView", "{ Property: device.IsVisible, Eq: true }"),
        ),
        (
            "NotInView",
            script(
                "NotInView",
                "{ Not: { Property: device.IsVisible, Eq: true } }",
            ),
        ),
    ];
    let yes = || Some("yes".to_owned());
    let no = || Some("no".to_owned());
    assert_eq!(derived(Some("True"), &scripts), [yes(), no()]);
    assert_eq!(derived(Some("False"), &scripts), [no(), yes()]);
    assert_eq!(derived(Some("Unknown"), &scripts), [None, None]);
    // A false with no stored text stays false.
    assert_eq!(derived(None, &scripts), [no(), yes()]);
}

#[test]
fn human_confidence_has_no_value_where_device_data_stores_unknown() {
    let human_confidence = |text| {
        let element = DerivedPropertyElement::builder()
            .add_built_in(BuiltInScript::HumanConfidence)
            .build()
            .expect("the shipped script is sound");
        let data = processed(text, element);
        let derived = data
            .get_str(DERIVED_DEFAULT_ELEMENT_DATA_KEY)
            .expect("derived data");
        derived
            .get("HumanConfidence")
            .map(|value| value.as_str().map(str::to_owned))
            .map_err(|no_value| no_value.message)
    };
    let message = human_confidence(Some("Unknown")).expect_err("nothing measured the window");
    assert!(message.contains("device.IsVisible"), "{message}");
    assert!(message.contains("device.HasWebDriver"), "{message}");
    assert!(!message.contains("device.IsCrawler"), "{message}");
    // A false with no stored text was measured, as far as the script can tell.
    assert_eq!(human_confidence(None), Ok(Some("Medium".to_owned())));
}
