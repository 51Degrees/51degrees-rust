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

//! The JSON of a flow data uses the property list its element data was made
//! from, as well as the one the flow element has when the JSON is written.

use std::any::Any;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use fiftyone_json_builder::{JsonBuilderElement, JSON_BUILDER_DATA_KEY};
use fiftyone_pipeline_core::{
    ElementData, EvidenceKeyFilter, EvidenceKeyFilterWhitelist, FlowData, FlowElement,
    MapElementData, NoValueError, Pipeline, PropertyMetaData, PropertyValue, PropertyValueType,
    Result, TypedKey,
};
use fiftyone_pipeline_engines_fiftyone::SequenceElement;
use serde_json::{json, Value};

const KEY: &str = "device";

/// Element data that holds the property list it was made from, or none.
struct ListedData {
    values: MapElementData,
    source_properties: Option<Arc<[PropertyMetaData]>>,
}

impl ElementData for ListedData {
    fn get(&self, name: &str) -> std::result::Result<PropertyValue, NoValueError> {
        self.values.get(name)
    }

    fn keys(&self) -> Vec<String> {
        self.values.keys()
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    fn source_properties(&self) -> Option<&[PropertyMetaData]> {
        self.source_properties.as_deref()
    }
}

/// An engine that changes its property list once it is refreshed.
struct RefreshingEngine {
    filter: EvidenceKeyFilterWhitelist,
    first: Arc<[PropertyMetaData]>,
    second: Arc<[PropertyMetaData]>,
    refreshed: AtomicBool,
    data_holds_list: bool,
}

impl RefreshingEngine {
    fn new(data_holds_list: bool) -> Self {
        let javascript =
            |name: &str| PropertyMetaData::new(name, KEY, PropertyValueType::JavaScript);
        let model = || PropertyMetaData::new("Model", KEY, PropertyValueType::String);
        RefreshingEngine {
            filter: EvidenceKeyFilterWhitelist::new(Vec::<String>::new()),
            first: Arc::new([
                javascript("Dropped"),
                javascript("Delayed").with_delay_execution(true),
                model().with_evidence_properties(["Delayed"]),
                javascript("Kept"),
                javascript("Excluded").with_available(false),
            ]),
            second: Arc::new([javascript("Kept"), model(), javascript("Added")]),
            refreshed: AtomicBool::new(false),
            data_holds_list,
        }
    }

    fn current(&self) -> &Arc<[PropertyMetaData]> {
        if self.refreshed.load(Ordering::SeqCst) {
            &self.second
        } else {
            &self.first
        }
    }
}

impl FlowElement for RefreshingEngine {
    fn process(&self, data: &mut FlowData) -> Result<()> {
        let list = self.current();
        let values = list
            .iter()
            .filter(|property| property.available)
            .fold(MapElementData::new(), |values, property| {
                values.set(&property.name, "value")
            });
        data.get_or_add(TypedKey::<ListedData>::new(KEY), || ListedData {
            values,
            source_properties: self.data_holds_list.then(|| Arc::clone(list)),
        })?;
        Ok(())
    }

    fn data_key(&self) -> &str {
        KEY
    }

    fn evidence_key_filter(&self) -> &dyn EvidenceKeyFilter {
        &self.filter
    }

    fn properties(&self) -> &[PropertyMetaData] {
        self.current()
    }
}

/// The engine, and a processed flow data whose data it made.
fn processed(engine: RefreshingEngine) -> (Arc<RefreshingEngine>, FlowData) {
    let engine = Arc::new(engine);
    let pipeline = Pipeline::builder()
        .add_element(Arc::new(SequenceElement::new()))
        .add_element(Arc::clone(&engine) as Arc<dyn FlowElement>)
        .add_element(Arc::new(JsonBuilderElement::new()))
        .build()
        .unwrap();
    let mut data = pipeline.create_flow_data();
    data.process().unwrap();
    (engine, data)
}

fn parsed(json: &str) -> Value {
    serde_json::from_str(json).unwrap()
}

#[test]
fn a_refresh_leaves_the_json_of_an_earlier_flow_data_as_it_was() {
    let (engine, data) = processed(RefreshingEngine::new(true));
    let before = data.get(JSON_BUILDER_DATA_KEY).unwrap().json().to_owned();
    assert_eq!(
        parsed(&before)["javascriptProperties"],
        json!(["device.dropped", "device.delayed", "device.kept"])
    );
    assert_eq!(parsed(&before)["device"]["delayeddelayexecution"], true);
    assert_eq!(
        parsed(&before)["device"]["modelevidenceproperties"],
        json!(["device.delayed"])
    );

    engine.refreshed.store(true, Ordering::SeqCst);

    assert_eq!(JsonBuilderElement::new().json_for(&data), before);
}

#[test]
fn a_flow_data_made_after_a_refresh_uses_the_new_list() {
    let engine = RefreshingEngine::new(true);
    engine.refreshed.store(true, Ordering::SeqCst);
    let (_engine, data) = processed(engine);
    assert_eq!(
        parsed(&JsonBuilderElement::new().json_for(&data))["javascriptProperties"],
        json!(["device.kept", "device.added"])
    );
}

#[test]
fn data_that_holds_no_list_uses_the_one_the_element_has_now() {
    let (engine, data) = processed(RefreshingEngine::new(false));
    engine.refreshed.store(true, Ordering::SeqCst);
    assert_eq!(
        parsed(&JsonBuilderElement::new().json_for(&data))["javascriptProperties"],
        json!(["device.kept"])
    );
}

/// An element that declares a JavaScript property of the engine's data and
/// adds no data itself.
struct Declares {
    filter: EvidenceKeyFilterWhitelist,
    properties: Vec<PropertyMetaData>,
}

impl FlowElement for Declares {
    fn process(&self, _data: &mut FlowData) -> Result<()> {
        Ok(())
    }

    fn data_key(&self) -> &str {
        KEY
    }

    fn evidence_key_filter(&self) -> &dyn EvidenceKeyFilter {
        &self.filter
    }

    fn properties(&self) -> &[PropertyMetaData] {
        &self.properties
    }
}

#[test]
fn another_element_with_the_same_key_still_adds_its_own_properties() {
    let pipeline = Pipeline::builder()
        .add_element(Arc::new(SequenceElement::new()))
        .add_element(Arc::new(RefreshingEngine::new(true)))
        .add_element(Arc::new(Declares {
            filter: EvidenceKeyFilterWhitelist::new(Vec::<String>::new()),
            properties: vec![
                PropertyMetaData::new("Kept", KEY, PropertyValueType::JavaScript)
                    .with_delay_execution(true),
                PropertyMetaData::new("Model", KEY, PropertyValueType::JavaScript),
            ],
        }))
        .add_element(Arc::new(JsonBuilderElement::new()))
        .build()
        .unwrap();
    let mut data = pipeline.create_flow_data();
    data.process().unwrap();
    let json = parsed(data.get(JSON_BUILDER_DATA_KEY).unwrap().json());
    assert_eq!(
        json["javascriptProperties"],
        json!([
            "device.dropped",
            "device.delayed",
            "device.kept",
            "device.model"
        ])
    );
    assert_eq!(json["device"]["keptdelayexecution"], true);
}
