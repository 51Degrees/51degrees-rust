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

//! The element in a pipeline, reading what earlier elements produced.

use std::any::Any;
use std::collections::HashMap;
use std::sync::Arc;

use fiftyone_derived_properties::{
    BuiltInScript, DerivedPropertyElement, DERIVED_DEFAULT_ELEMENT_DATA_KEY,
};
use fiftyone_pipeline_core::{
    ElementData, EvidenceKeyFilter, EvidenceKeyFilterWhitelist, FlowData, FlowElement,
    MapElementData, NoValueError, Pipeline, PropertyMetaData, PropertyValue, PropertyValueType,
    Result, TypedKey,
};

/// Element data that can hold a value, a no value message, or neither, so a
/// test can put a source element into each of the three states a real one
/// reaches.
#[derive(Debug, Clone, Default)]
struct StubData {
    values: MapElementData,
    no_value: HashMap<String, String>,
    stored: HashMap<String, String>,
    names: Vec<String>,
}

impl StubData {
    /// A Boolean held as the text a data file stores, which is true only for
    /// `True`, as an on-premise engine reads it.
    fn with_stored_bool(mut self, name: &str, text: &str) -> Self {
        self.stored.insert(name.to_lowercase(), text.to_owned());
        self.with(name, text == "True")
    }

    fn with(mut self, name: &str, value: impl Into<PropertyValue>) -> Self {
        self.names.push(name.to_owned());
        self.values.insert(name, value.into());
        self
    }

    fn with_no_value(mut self, name: &str, message: &str) -> Self {
        self.names.push(name.to_owned());
        self.no_value
            .insert(name.to_lowercase(), message.to_owned());
        self
    }
}

impl ElementData for StubData {
    fn get(&self, name: &str) -> std::result::Result<PropertyValue, NoValueError> {
        if let Some(value) = self.values.get_value(name) {
            return Ok(value.clone());
        }
        if let Some(message) = self.no_value.get(&name.to_lowercase()) {
            return Err(NoValueError::new(message.clone()));
        }
        Err(NoValueError::new(format!(
            "No value for property '{name}'."
        )))
    }

    fn keys(&self) -> Vec<String> {
        self.names.clone()
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    fn stored_string(&self, name: &str) -> Option<String> {
        self.stored.get(&name.to_lowercase()).cloned()
    }
}

/// An element that publishes the data it was built with, standing in for
/// device detection or IP intelligence.
struct StubElement {
    key: &'static str,
    data: StubData,
    filter: EvidenceKeyFilterWhitelist,
    properties: Vec<PropertyMetaData>,
}

impl StubElement {
    fn new(key: &'static str, data: StubData) -> Self {
        Self::listing(key, data, &[])
    }

    /// An element listing `more` as well as the properties its data holds,
    /// as an engine lists every property it can supply whatever one request
    /// carries.
    fn listing(key: &'static str, data: StubData, more: &[&str]) -> Self {
        let properties = data
            .names
            .iter()
            .map(String::as_str)
            .chain(more.iter().copied())
            .map(|name| PropertyMetaData::new(name, key, PropertyValueType::String))
            .collect();
        StubElement {
            key,
            data,
            filter: EvidenceKeyFilterWhitelist::new(Vec::<&str>::new()),
            properties,
        }
    }
}

impl FlowElement for StubElement {
    fn process(&self, data: &mut FlowData) -> Result<()> {
        // The key is a compile time constant on each element, which is what a
        // typed key needs.
        let key: TypedKey<StubData> = TypedKey::new(match self.key {
            "device" => "device",
            _ => "ip",
        });
        data.get_or_add(key, || self.data.clone())?;
        Ok(())
    }

    fn data_key(&self) -> &str {
        self.key
    }

    fn evidence_key_filter(&self) -> &dyn EvidenceKeyFilter {
        &self.filter
    }

    fn properties(&self) -> &[PropertyMetaData] {
        &self.properties
    }
}

fn device_data() -> StubData {
    StubData::default()
        .with("IsCrawler", false)
        .with("IsHeadless", false)
        .with("HasWebDriver", "False")
        .with("IsVisible", "True")
        .with("BrowserReleaseYear", 2026i64)
        .with("BrowserReleaseAge", 1i64)
        .with("BrowserPreviewYear", 2026i64)
        .with("BrowserPreviewAge", 2i64)
}

fn ip_data() -> StubData {
    StubData::default()
        .with("HumanProbability", 9i64)
        .with("ConnectionType", "Broadband")
}

fn pipeline_with(device: StubData, ip: StubData) -> Arc<Pipeline> {
    pipeline_of(
        StubElement::new("device", device),
        StubElement::new("ip", ip),
    )
}

fn pipeline_of(device: StubElement, ip: StubElement) -> Arc<Pipeline> {
    let derived = DerivedPropertyElement::builder()
        .add_built_in(BuiltInScript::HumanConfidence)
        .build()
        .expect("the shipped script is sound");
    Pipeline::builder()
        .add_element(Arc::new(device))
        .add_element(Arc::new(ip))
        .add_element(Arc::new(derived))
        .build()
        .expect("the pipeline")
}

#[test]
fn the_element_publishes_its_property_under_the_derived_key() {
    let pipeline = pipeline_with(device_data(), ip_data());
    let mut data = pipeline.create_flow_data();
    data.process().unwrap();

    let derived = data
        .get_str(DERIVED_DEFAULT_ELEMENT_DATA_KEY)
        .expect("the derived element data");
    assert_eq!(
        derived.get("HumanConfidence").unwrap(),
        PropertyValue::String("High".to_owned())
    );
    // Property names are matched without regard to letter case, as they are
    // everywhere else in the pipeline.
    assert!(derived.get("humanconfidence").is_ok());
    assert_eq!(derived.keys(), vec!["HumanConfidence".to_owned()]);
}

#[test]
fn a_missing_source_property_leaves_the_output_with_no_value() {
    // The ip element lists both properties but this request's data holds
    // neither, as a cloud engine's data does when its request failed.
    let pipeline = pipeline_of(
        StubElement::new("device", device_data()),
        StubElement::listing(
            "ip",
            StubData::default(),
            &["HumanProbability", "ConnectionType"],
        ),
    );
    let mut data = pipeline.create_flow_data();
    data.process().unwrap();

    let derived = data.get_str(DERIVED_DEFAULT_ELEMENT_DATA_KEY).unwrap();
    let error = derived
        .get("HumanConfidence")
        .expect_err("the property is present with no value");
    assert!(
        error.message.contains(
            "Derived property 'HumanConfidence' has no value because 2 source properties were \
             not available."
        ),
        "{}",
        error.message
    );
    assert!(
        error.message.contains("'ip.HumanProbability'"),
        "{}",
        error.message
    );
    assert!(
        error.message.contains("'ip.ConnectionType'"),
        "{}",
        error.message
    );
    // The property is still listed, because it is present with no value rather
    // than absent.
    assert_eq!(derived.keys(), vec!["HumanConfidence".to_owned()]);
}

/// Device data whose two JavaScript properties store these texts.
fn device_measured_as(is_visible: &str, has_web_driver: &str) -> StubData {
    StubData::default()
        .with_stored_bool("IsCrawler", "False")
        .with_stored_bool("IsHeadless", "False")
        .with_stored_bool("HasWebDriver", has_web_driver)
        .with_stored_bool("IsVisible", is_visible)
        .with("BrowserReleaseYear", 2026i64)
        .with("BrowserReleaseAge", 1i64)
        .with("BrowserPreviewYear", 2026i64)
        .with("BrowserPreviewAge", 2i64)
}

#[test]
fn a_boolean_that_stores_true_or_false_gives_the_usual_answer() {
    for (is_visible, expected) in [("True", "High"), ("False", "Medium")] {
        let pipeline = pipeline_with(device_measured_as(is_visible, "False"), ip_data());
        let data = derived_with(&pipeline, &[]);
        let value = read(&data, "HumanConfidence").expect("every source has a value");
        assert_eq!(value.as_str(), Some(expected), "{is_visible}");
    }
}

#[test]
fn a_boolean_that_stores_unknown_leaves_the_output_with_no_value() {
    let pipeline = pipeline_with(device_measured_as("Unknown", "Unknown"), ip_data());
    let data = derived_with(&pipeline, &[]);

    let message = read(&data, "HumanConfidence").expect_err("the JavaScript has not run");
    assert!(message.contains("device.IsVisible"), "{message}");
    assert!(message.contains("device.HasWebDriver"), "{message}");
    assert!(!message.contains("device.IsCrawler"), "{message}");
}

#[test]
fn a_source_that_carries_its_own_no_value_message_has_it_repeated() {
    let device = StubData::default()
        .with("IsCrawler", false)
        .with("IsHeadless", false)
        .with("HasWebDriver", "False")
        .with("IsVisible", "True")
        .with_no_value("BrowserReleaseYear", "the browser was not matched")
        .with("BrowserReleaseAge", 1i64)
        .with("BrowserPreviewYear", 2026i64)
        .with("BrowserPreviewAge", 2i64);
    let pipeline = pipeline_with(device, ip_data());
    let mut data = pipeline.create_flow_data();
    data.process().unwrap();

    let derived = data.get_str(DERIVED_DEFAULT_ELEMENT_DATA_KEY).unwrap();
    let error = derived.get("HumanConfidence").expect_err("no value");
    assert!(
        error.message.contains(
            "'device.BrowserReleaseYear' (element 'device' has no value for \
             'BrowserReleaseYear': the browser was not matched)."
        ),
        "{}",
        error.message
    );
}

/// The pipeline is refused when it is built, rather than every request
/// giving no value. `tests/pipeline_check.rs` checks the whole message.
#[test]
fn an_element_that_is_not_in_the_pipeline_at_all_is_named() {
    let derived = DerivedPropertyElement::builder()
        .add_built_in(BuiltInScript::HumanConfidence)
        .build()
        .unwrap();
    let result = Pipeline::builder()
        .add_element(Arc::new(StubElement::new("device", device_data())))
        .add_element(Arc::new(derived))
        .build();
    let message = match result {
        Err(fiftyone_pipeline_core::Error::PipelineConfiguration { message }) => message,
        Err(other) => panic!("not a configuration error: {other}"),
        Ok(_) => panic!("the pipeline was built"),
    };
    for property in ["ip.HumanProbability", "ip.ConnectionType"] {
        assert!(
            message.contains(&format!(
                "The script 'HumanConfidence' needs the property '{property}', and no element \
                 in the pipeline supplies it."
            )),
            "{message}"
        );
    }
    assert!(!message.contains("'device."), "{message}");
}

#[test]
fn one_script_can_read_a_property_another_script_produced() {
    let first = "Format: 1\n\
                 Name: Band\n\
                 Version: \"1.0.0\"\n\
                 Output:\n\
                 \x20 Name: Band\n\
                 \x20 Description: The band a probability falls in.\n\
                 \x20 ValueType: string\n\
                 \x20 IsList: false\n\
                 Rules:\n\
                 \x20 - When: { Property: ip.HumanProbability, Ge: 7 }\n\
                 \x20   Then: High\n\
                 \x20 - Else: Low\n";
    let second = "Format: 1\n\
                  Name: BandIsHigh\n\
                  Version: \"1.0.0\"\n\
                  Output:\n\
                  \x20 Name: BandIsHigh\n\
                  \x20 Description: Whether the band is High.\n\
                  \x20 ValueType: bool\n\
                  \x20 IsList: false\n\
                  Rules:\n\
                  \x20 - When: { Property: derived.Band, Eq: \"High\" }\n\
                  \x20   Then: true\n\
                  \x20 - Else: false\n";
    let derived = DerivedPropertyElement::builder()
        .add_script("Band", first)
        .add_script("BandIsHigh", second)
        .build()
        .expect("both scripts");
    let pipeline = Pipeline::builder()
        .add_element(Arc::new(StubElement::new("ip", ip_data())))
        .add_element(Arc::new(derived))
        .build()
        .unwrap();
    let mut data = pipeline.create_flow_data();
    data.process().unwrap();

    let derived = data.get_str(DERIVED_DEFAULT_ELEMENT_DATA_KEY).unwrap();
    assert_eq!(
        derived.get("Band").unwrap(),
        PropertyValue::String("High".to_owned())
    );
    assert_eq!(
        derived.get("BandIsHigh").unwrap(),
        PropertyValue::Bool(true)
    );
}

#[test]
fn a_32_bit_float_is_read_as_a_number() {
    // A float on its own, and a float as the value of a weighted record, are
    // both read as the number they hold rather than as a list.
    let script = |name: &str, property: &str| {
        format!(
            "Format: 1\n\
             Name: {name}\n\
             Version: \"1.0.0\"\n\
             Output:\n\
             \x20 Name: {name}\n\
             \x20 Description: Whether the value is above 51.3.\n\
             \x20 ValueType: string\n\
             \x20 IsList: false\n\
             Rules:\n\
             \x20 - When: {{ Property: ip.{property}, Gt: 51.3 }}\n\
             \x20   Then: Above\n\
             \x20 - Else: Below\n"
        )
    };
    let weighted = |value: f32, raw_weighting: i64| {
        let mut record = std::collections::BTreeMap::new();
        record.insert("value".to_owned(), PropertyValue::Float(value));
        record.insert(
            "rawweighting".to_owned(),
            PropertyValue::Integer(raw_weighting),
        );
        record
    };
    let ip = StubData::default()
        .with("Latitude", PropertyValue::Float(51.352))
        .with(
            "Weighted",
            PropertyValue::KeyValueList(vec![weighted(50.5, 1), weighted(51.5, 2)]),
        );
    let derived = DerivedPropertyElement::builder()
        .add_script("FloatAbove", &script("FloatAbove", "Latitude"))
        .add_script("WeightedAbove", &script("WeightedAbove", "Weighted"))
        .build()
        .expect("both scripts");
    let pipeline = Pipeline::builder()
        .add_element(Arc::new(StubElement::new("ip", ip)))
        .add_element(Arc::new(derived))
        .build()
        .unwrap();
    let mut data = pipeline.create_flow_data();
    data.process().unwrap();

    let derived = data.get_str(DERIVED_DEFAULT_ELEMENT_DATA_KEY).unwrap();
    assert_eq!(
        derived.get("FloatAbove").unwrap(),
        PropertyValue::String("Above".to_owned())
    );
    assert_eq!(
        derived.get("WeightedAbove").unwrap(),
        PropertyValue::String("Above".to_owned())
    );
}

#[test]
fn a_weighted_value_is_read_by_its_raw_weighting_or_its_weight() {
    // The IP Intelligence data gives a raw weighting from 0 to 65,535 under
    // rawweighting. Element data written by other code may give a weight from
    // 0 to 1 under weight instead. Either way the highest wins, here the
    // second record.
    let script = "Format: 1\n\
                  Name: Highest\n\
                  Version: \"1.0.0\"\n\
                  Output:\n\
                  \x20 Name: Highest\n\
                  \x20 Description: The value with the highest weight.\n\
                  \x20 ValueType: string\n\
                  \x20 IsList: false\n\
                  Rules:\n\
                  \x20 - When: { Property: ip.Weighted, Eq: second }\n\
                  \x20   Then: Second\n\
                  \x20 - Else: First\n";
    let records = |key: &str, low: PropertyValue, high: PropertyValue| {
        PropertyValue::KeyValueList(
            [("first", low), ("second", high)]
                .into_iter()
                .map(|(value, weight)| {
                    std::collections::BTreeMap::from([
                        ("value".to_owned(), PropertyValue::from(value)),
                        (key.to_owned(), weight),
                    ])
                })
                .collect(),
        )
    };
    for weighted in [
        records(
            "rawweighting",
            PropertyValue::Integer(20_000),
            PropertyValue::Integer(45_535),
        ),
        records(
            "weight",
            PropertyValue::Double(0.25),
            PropertyValue::Double(0.75),
        ),
    ] {
        let ip = StubData::default().with("Weighted", weighted.clone());
        let derived = DerivedPropertyElement::builder()
            .add_script("Highest", script)
            .build()
            .expect("the script");
        let pipeline = Pipeline::builder()
            .add_element(Arc::new(StubElement::new("ip", ip)))
            .add_element(Arc::new(derived))
            .build()
            .unwrap();
        let mut data = pipeline.create_flow_data();
        data.process().unwrap();

        let derived = data.get_str(DERIVED_DEFAULT_ELEMENT_DATA_KEY).unwrap();
        assert_eq!(
            derived.get("Highest").unwrap(),
            PropertyValue::String("Second".to_owned()),
            "{weighted:?}"
        );
    }
}

#[test]
fn a_32_bit_float_equals_the_decimal_it_holds() {
    // A latitude given to 3 decimal places is the f32 nearest 18.543. Widened
    // to a double it is 18.542999267578125, so it would be neither equal to
    // nor at least the 18.543 a script holds.
    let script = |name: &str, property: &str, test: &str| {
        format!(
            "Format: 1\n\
             Name: {name}\n\
             Version: \"1.0.0\"\n\
             Output:\n\
             \x20 Name: {name}\n\
             \x20 Description: Whether the latitude is 18.543.\n\
             \x20 ValueType: string\n\
             \x20 IsList: false\n\
             Rules:\n\
             \x20 - When: {{ Property: ip.{property}, {test}: 18.543 }}\n\
             \x20   Then: Yes\n\
             \x20 - Else: No\n"
        )
    };
    let weighted = |value: f32, raw_weighting: i64| {
        let mut record = std::collections::BTreeMap::new();
        record.insert("value".to_owned(), PropertyValue::Float(value));
        record.insert(
            "rawweighting".to_owned(),
            PropertyValue::Integer(raw_weighting),
        );
        record
    };
    let ip = StubData::default()
        .with("Latitude", PropertyValue::Float(18.543))
        .with(
            "Weighted",
            PropertyValue::KeyValueList(vec![weighted(18.543, 2), weighted(51.5, 1)]),
        );
    let derived = DerivedPropertyElement::builder()
        .add_script("LatitudeEq", &script("LatitudeEq", "Latitude", "Eq"))
        .add_script("LatitudeGe", &script("LatitudeGe", "Latitude", "Ge"))
        .add_script("LatitudeLe", &script("LatitudeLe", "Latitude", "Le"))
        .add_script("WeightedEq", &script("WeightedEq", "Weighted", "Eq"))
        .build()
        .expect("every script");
    let pipeline = Pipeline::builder()
        .add_element(Arc::new(StubElement::new("ip", ip)))
        .add_element(Arc::new(derived))
        .build()
        .unwrap();
    let mut data = pipeline.create_flow_data();
    data.process().unwrap();

    let derived = data.get_str(DERIVED_DEFAULT_ELEMENT_DATA_KEY).unwrap();
    for name in ["LatitudeEq", "LatitudeGe", "LatitudeLe", "WeightedEq"] {
        assert_eq!(
            derived.get(name).unwrap(),
            PropertyValue::String("Yes".to_owned()),
            "{name}"
        );
    }
}

#[test]
fn the_element_publishes_metadata_for_every_script() {
    let element = DerivedPropertyElement::builder()
        .add_built_in(BuiltInScript::HumanConfidence)
        .build()
        .unwrap();
    assert_eq!(element.data_key(), DERIVED_DEFAULT_ELEMENT_DATA_KEY);
    let properties = element.properties();
    assert_eq!(properties.len(), 1);
    assert_eq!(properties[0].name, "HumanConfidence");
    assert_eq!(properties[0].element_data_key, "derived");
    assert_eq!(properties[0].value_type, PropertyValueType::String);
    assert_eq!(properties[0].category, "Human Detection");
    // The element reads no evidence, so it advertises none.
    assert!(!element.evidence_key_filter().include("header.user-agent"));
}

#[test]
fn a_builder_reports_what_is_wrong_rather_than_building() {
    let faults = DerivedPropertyElement::builder()
        .build()
        .expect_err("an element with no scripts is a fault");
    assert!(
        faults.to_string().contains("no scripts were added"),
        "{faults}"
    );

    let same = "Format: 1\n\
                Name: Demo\n\
                Version: \"1.0.0\"\n\
                Output:\n\
                \x20 Name: Demo\n\
                \x20 Description: A demonstration.\n\
                \x20 ValueType: string\n\
                \x20 IsList: false\n\
                Rules:\n\
                \x20 - Else: only\n";
    let faults = DerivedPropertyElement::builder()
        .add_script("Demo", same)
        .add_script("Demo", same)
        .build()
        .expect_err("two scripts cannot produce one property");
    assert!(
        faults
            .to_string()
            .contains("two scripts both produce the property 'Demo'"),
        "{faults}"
    );

    let faults = DerivedPropertyElement::builder()
        .add_script("Demo", "Format: 2\n")
        .build()
        .expect_err("a script that does not validate");
    assert!(faults.to_string().contains("Format must be 1"), "{faults}");
}

// A test on WebAssembly has no file system to read from.
#[cfg(not(target_family = "wasm"))]
#[test]
fn a_script_can_be_read_from_a_file() {
    // The shipped scripts are compiled in, and this is the one path that needs
    // a file system, so it is worth proving on its own.
    let folder = std::env::temp_dir().join(format!(
        "fiftyone-derived-properties-test-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("Band.yaml");
    std::fs::write(
        &path,
        "Format: 1\n\
         Name: Band\n\
         Version: \"1.0.0\"\n\
         Output:\n\
         \x20 Name: Band\n\
         \x20 Description: The band a probability falls in.\n\
         \x20 ValueType: string\n\
         \x20 IsList: false\n\
         Rules:\n\
         \x20 - When: { Property: ip.HumanProbability, Ge: 7 }\n\
         \x20   Then: High\n\
         \x20 - Else: Low\n",
    )
    .unwrap();

    let derived = DerivedPropertyElement::builder()
        .add_script_file(&path)
        .build()
        .expect("the script file");
    let pipeline = Pipeline::builder()
        .add_element(Arc::new(StubElement::new("ip", ip_data())))
        .add_element(Arc::new(derived))
        .build()
        .unwrap();
    let mut data = pipeline.create_flow_data();
    data.process().unwrap();
    assert_eq!(
        data.get_str(DERIVED_DEFAULT_ELEMENT_DATA_KEY)
            .unwrap()
            .get("Band")
            .unwrap(),
        PropertyValue::String("High".to_owned())
    );

    // A file that is not there is reported rather than ignored, and the fault
    // names the path it was given, with .NET's wording.
    let missing = folder.join("NotThere.yaml");
    let faults = DerivedPropertyElement::builder()
        .add_script_file(&missing)
        .build()
        .expect_err("a file that is not there");
    assert_eq!(
        faults.to_string(),
        format!(
            "script ({}) at (document): the file does not exist",
            missing.display()
        )
    );
    assert_eq!(faults.faults()[0].script, None);

    std::fs::remove_dir_all(&folder).ok();
}

/// Element data is read only once its element has finished, as the
/// thread-safety specification's Element Data section requires.
#[test]
fn its_element_data_is_read_only_once_processed() {
    let pipeline = pipeline_with(device_data(), ip_data());
    let mut data = pipeline.create_flow_data();
    data.process().unwrap();
    assert!(
        data.get(DerivedPropertyElement::KEY).is_some(),
        "no data under '{}'",
        DerivedPropertyElement::KEY.name()
    );
    match data.get_or_add(DerivedPropertyElement::KEY, || {
        unreachable!("the element added its data")
    }) {
        Err(fiftyone_pipeline_core::Error::PipelineConfiguration { message }) => {
            assert!(message.contains("cannot be written"), "{message}")
        }
        Err(other) => panic!("not a configuration error: {other}"),
        Ok(_) => panic!(
            "the data under '{}' was written after processing",
            DerivedPropertyElement::KEY.name()
        ),
    }
}

// A sealed Human Confidence result can't be redeemed by this element, so on a
// request that carries one, HumanConfidence is Medium and
// HumanConfidenceSource has no value, with the message that says why, never
// the script's value. See
// https://github.com/51Degrees/specifications/blob/main/pipeline-specification/features/human-confidence.md#where-the-sealed-result-is-not-redeemed

/// The derived element data of a request carrying this evidence, through
/// `pipeline`.
fn derived_with(pipeline: &Arc<Pipeline>, evidence: &[(&str, &str)]) -> FlowData {
    let mut builder = fiftyone_pipeline_core::Evidence::builder();
    for (key, value) in evidence {
        builder = builder.add(*key, *value);
    }
    let mut data = pipeline.create_flow_data_with(builder.build());
    data.process().unwrap();
    data
}

fn read(data: &FlowData, name: &str) -> std::result::Result<PropertyValue, String> {
    data.get_str(DERIVED_DEFAULT_ELEMENT_DATA_KEY)
        .expect("the derived element data")
        .get(name)
        .map_err(|no_value| no_value.message)
}

/// Why HumanConfidenceSource has no value from this element on a request
/// that carries a sealed result, with or without a Cloud Request Engine in
/// the Pipeline.
const NOTHING_REDEEMS: &str = "No value: nothing in the Pipeline redeems the sealed result. Add a Cloud Request Engine with a License Key valid for Human Confidence, as the package documentation shows.";

/// An element under the Cloud Request Engine's data key that makes no
/// request, so nothing in the Pipeline redeems a sealed result.
struct RequestEngineStandIn(EvidenceKeyFilterWhitelist);

impl FlowElement for RequestEngineStandIn {
    fn process(&self, _: &mut FlowData) -> Result<()> {
        Ok(())
    }

    fn data_key(&self) -> &str {
        "cloud-response"
    }

    fn evidence_key_filter(&self) -> &dyn EvidenceKeyFilter {
        &self.0
    }

    fn properties(&self) -> &[PropertyMetaData] {
        &[]
    }
}

#[test]
fn with_a_cloud_request_engine_a_sealed_result_gives_medium_and_nothing_redeems() {
    let derived = DerivedPropertyElement::builder()
        .add_built_in(BuiltInScript::HumanConfidence)
        .build()
        .expect("the shipped script is sound");
    let pipeline = Pipeline::builder()
        .add_element(Arc::new(RequestEngineStandIn(
            EvidenceKeyFilterWhitelist::new(Vec::<&str>::new()),
        )))
        .add_element(Arc::new(StubElement::new("device", device_data())))
        .add_element(Arc::new(StubElement::new("ip", ip_data())))
        .add_element(Arc::new(derived))
        .build()
        .expect("the pipeline");
    let data = derived_with(&pipeline, &[("query.humanconfidence", "sealed")]);
    assert_eq!(
        read(&data, "HumanConfidence"),
        Ok(PropertyValue::String("Medium".to_owned()))
    );
    assert_eq!(
        read(&data, "HumanConfidenceSource"),
        Err(NOTHING_REDEEMS.to_owned())
    );
}

#[test]
fn a_sealed_result_gives_medium_and_no_source_not_the_scripts_value() {
    let pipeline = pipeline_with(device_data(), ip_data());
    let data = derived_with(
        &pipeline,
        &[(
            "query.humanconfidence",
            "c2VhbGVkLXJlc3VsdC1mb3ItdGhpcy1wYWdl",
        )],
    );
    assert_eq!(
        read(&data, "HumanConfidence"),
        Ok(PropertyValue::String("Medium".to_owned()))
    );
    assert_eq!(
        read(&data, "HumanConfidenceSource"),
        Err(NOTHING_REDEEMS.to_owned())
    );
}

#[test]
fn a_sealed_result_gives_medium_and_no_source_where_the_script_has_no_value() {
    let device = StubData::default()
        .with_no_value("IsCrawler", "No matching profiles")
        .with("IsHeadless", false)
        .with("HasWebDriver", "False")
        .with("IsVisible", "True")
        .with("BrowserReleaseYear", 2026i64)
        .with("BrowserReleaseAge", 1i64)
        .with("BrowserPreviewYear", 2026i64)
        .with("BrowserPreviewAge", 2i64);
    let pipeline = pipeline_with(device, ip_data());
    // Without a sealed result the script has no value.
    assert!(read(&derived_with(&pipeline, &[]), "HumanConfidence").is_err());
    let data = derived_with(&pipeline, &[("query.humanconfidence", "sealed")]);
    assert_eq!(
        read(&data, "HumanConfidence"),
        Ok(PropertyValue::String("Medium".to_owned()))
    );
    assert_eq!(
        read(&data, "HumanConfidenceSource"),
        Err(NOTHING_REDEEMS.to_owned())
    );
}

#[test]
fn without_a_sealed_result_the_script_decides() {
    let pipeline = pipeline_with(device_data(), ip_data());
    for evidence in [
        &[][..],
        &[("query.humanconfidence", "")][..],
        &[("query.humanconfidence", " ")][..],
        &[("query.humanconfidence", "\t ")][..],
    ] {
        let data = derived_with(&pipeline, evidence);
        assert_eq!(
            read(&data, "HumanConfidence"),
            Ok(PropertyValue::String("High".to_owned())),
            "{evidence:?}"
        );
        assert!(
            read(&data, "HumanConfidenceSource").is_err(),
            "{evidence:?}"
        );
    }
}
