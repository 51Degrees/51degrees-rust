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

//! [`BrowserDerivedCloudEngine`], which gives the `browserderived`
//! Properties of the cloud response as Element Data.
//!
//! HumanConfidence comes with browser tests. Each one is a Property of
//! `browserderived` that has the JavaScript type in its metadata. See
//! [When a page's results complete](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/features/human-confidence.md#when-a-pages-results-complete).
//!
//! The engine reads `browserderived` the way any
//! [Cloud Aspect Engine](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/pipeline-elements/cloud-aspect-engine.md#processing)
//! reads its Element. The type of each Property comes from the Cloud
//! Request Engine's accessible Properties. JavaScript Properties are then
//! listed by the JSON Builder and run by the client script. This module
//! names none of them.

use std::any::Any;
use std::sync::{Arc, OnceLock};

use serde_json::{Map, Value};

use fiftyone_pipeline_core::{
    ElementData, Error, EvidenceKeyFilter, EvidenceKeyFilterWhitelist, FlowData, FlowElement,
    MapElementData, NoValueError, PropertyMetaData, PropertyValue, PropertyValueType, Result,
    TypedKey,
};
use fiftyone_pipeline_engines::{
    default_missing_property_reason, AspectData, AspectDataBase, AspectEngine,
    AspectPropertyMetaData, AspectPropertyValue, EngineDeployment, MissingPropertyResult,
    MissingPropertySource,
};

use crate::aspect::{aspect_response, aspect_values, AspectResponse, AspectValue};
use crate::derived::property_value;
use crate::{CloudPropertyMetaData, CloudRequestEngine};

/// Data key for the `browserderived` Properties. Also the name of the cloud
/// response member they are read from.
pub const BROWSER_DERIVED_ELEMENT_DATA_KEY: &str = "browserderived";

/// Flow data key that the [`BrowserDerivedData`] is stored under.
pub const BROWSER_DERIVED_DATA_KEY: TypedKey<BrowserDerivedData> =
    TypedKey::new(BROWSER_DERIVED_ELEMENT_DATA_KEY);

/// Engine name used in log records and messages.
const ENGINE_NAME: &str = "BrowserDerivedCloudEngine";

/// Type name of a JavaScript Property in the accessible Properties.
pub(crate) const JAVASCRIPT_TYPE: &str = "JavaScript";

/// The `browserderived` Properties of the cloud response. A Property with
/// no value has a message that says why.
#[derive(Debug, Clone)]
pub struct BrowserDerivedData {
    base: AspectDataBase,
    /// Properties with no value, and the message for each.
    no_values: MapElementData,
}

impl BrowserDerivedData {
    fn new() -> Self {
        Self {
            base: AspectDataBase::new(BROWSER_DERIVED_ELEMENT_DATA_KEY),
            no_values: MapElementData::new(),
        }
    }

    /// The Property `name` as text (a JavaScript Property is text). Where
    /// there is no value, the message that says why.
    pub fn text(&self, name: &str) -> AspectPropertyValue<String> {
        match self.get(name) {
            Ok(value) => match value.as_str() {
                Some(text) => AspectPropertyValue::new(text.to_owned()),
                None => {
                    AspectPropertyValue::no_value(format!("The value of '{name}' is not text."))
                }
            },
            Err(no_value) => AspectPropertyValue::no_value(no_value.message),
        }
    }

    /// Borrows the [`AspectDataBase`] holding the Values.
    pub fn base(&self) -> &AspectDataBase {
        &self.base
    }
}

impl ElementData for BrowserDerivedData {
    /// The Value if there is one. Failing that, the message held for a
    /// Property with no value, or the reason the Property is missing.
    fn get(&self, name: &str) -> std::result::Result<PropertyValue, NoValueError> {
        if let Some(value) = self.base.values().get_value(name) {
            return Ok(value.clone());
        }
        if let Some(message) = self.no_values.get_value(name) {
            return Err(NoValueError::new(
                message.as_str().unwrap_or_default().to_owned(),
            ));
        }
        self.base.get(name)
    }

    fn has_property(&self, name: &str) -> bool {
        self.base.values().get_value(name).is_some()
            || self.no_values.get_value(name).is_some()
            || self.base.has_property(name)
    }

    fn keys(&self) -> Vec<String> {
        let mut keys = self.base.keys();
        for key in self.no_values.keys() {
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
        keys
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    fn as_sync(&self) -> Option<&(dyn ElementData + Sync)> {
        Some(self)
    }
}

impl AspectData for BrowserDerivedData {
    fn engine_keys(&self) -> &[String] {
        self.base.engine_keys()
    }

    fn cache_hit(&self) -> bool {
        self.base.cache_hit()
    }
}

/// Metadata for the `browserderived` product, as the request engine lists
/// it.
struct Metadata {
    properties: Vec<PropertyMetaData>,
    aspect_properties: Vec<AspectPropertyMetaData>,
    /// Reason a Property is missing from a response. Needs a Resource Key.
    missing: Option<Arc<MissingPropertySource>>,
}

/// Gives the `browserderived` member of the cloud response as
/// [`BrowserDerivedData`], under [`BROWSER_DERIVED_DATA_KEY`].
///
/// Property types come from the request engine's accessible Properties. A
/// Property with the JavaScript type there is held as a
/// [`PropertyValue::JavaScript`]. The JSON Builder puts it in
/// `javascriptProperties` and the client script runs it. Every other
/// Property gets the type of its value and is never run. The same goes for
/// all Properties until the accessible Properties have been read.
///
/// ```
/// use std::sync::Arc;
///
/// use fiftyone_cloud_request_engine::{
///     BrowserDerivedCloudEngine, CloudEngineState, CloudHttpClient, CloudHttpRequest,
///     CloudHttpResponse, CloudRequestEngine, LicensedProducts, BROWSER_DERIVED_DATA_KEY,
/// };
/// use fiftyone_pipeline_core::{Evidence, Pipeline, PropertyValue};
///
/// // Stands in for the cloud service and answers the json call.
/// struct StandIn;
///
/// impl CloudHttpClient for StandIn {
///     fn send(&self, _: &CloudHttpRequest) -> Result<CloudHttpResponse, String> {
///         Ok(CloudHttpResponse {
///             status: 200,
///             body: r#"{"browserderived":{"examplejavascript":"run();"}}"#.to_owned(),
///             retry_after: None,
///         })
///     }
/// }
///
/// let state = CloudEngineState {
///     evidence_keys: Vec::new(),
///     accessible_properties: LicensedProducts::parse(
///         r#"{"Products":{"browserderived":{"Properties":[
///             {"Name":"ExampleJavaScript","Type":"JavaScript"}]}}}"#,
///     )?,
/// };
/// let request_engine = Arc::new(
///     CloudRequestEngine::builder()
///         .resource_key("my-resource-key")
///         .http_client(Arc::new(StandIn))
///         .set_state(state)
///         .build()?,
/// );
/// let browser_derived = BrowserDerivedCloudEngine::builder()
///     .cloud_request_engine(request_engine.clone())
///     .build()?;
/// let pipeline = Pipeline::builder()
///     .add_element(request_engine)
///     .add_element(Arc::new(browser_derived))
///     .build()?;
///
/// let mut data = pipeline.create_flow_data_with(Evidence::builder().build());
/// data.process()?;
/// let values = data.get(BROWSER_DERIVED_DATA_KEY).expect("the browserderived data");
/// assert_eq!(
///     fiftyone_pipeline_core::ElementData::get(values, "ExampleJavaScript").ok(),
///     Some(PropertyValue::JavaScript("run();".to_owned()))
/// );
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub struct BrowserDerivedCloudEngine {
    request_engine: Arc<CloudRequestEngine>,
    evidence_filter: EvidenceKeyFilterWhitelist,
    metadata: OnceLock<Metadata>,
}

impl BrowserDerivedCloudEngine {
    /// Returns a builder for a `browserderived` cloud engine.
    pub fn builder() -> BrowserDerivedCloudEngineBuilder {
        BrowserDerivedCloudEngineBuilder::new()
    }

    /// Reads the `browserderived` product's metadata from the request
    /// engine after its discovery has completed. Makes no cloud request.
    fn ensure_metadata(&self) {
        if self.metadata.get().is_some() {
            return;
        }
        let Ok(products) = self.request_engine.public_properties() else {
            return;
        };
        let cloud_properties = products
            .products
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(BROWSER_DERIVED_ELEMENT_DATA_KEY))
            .map(|(_, product)| product.properties.as_slice())
            .unwrap_or_default();
        let properties: Vec<PropertyMetaData> =
            cloud_properties.iter().map(core_metadata).collect();
        let aspect_properties: Vec<AspectPropertyMetaData> = properties
            .iter()
            .cloned()
            .map(AspectPropertyMetaData::from_core)
            .collect();
        // The reasons a source gives all name a Resource Key. With a License
        // Key alone there are none, as in the other cloud engines.
        let missing = self.request_engine.resource_key().map(|_| {
            Arc::new(MissingPropertySource::new(
                BROWSER_DERIVED_ELEMENT_DATA_KEY,
                ENGINE_NAME,
                EngineDeployment::Cloud,
                "",
                aspect_properties.clone(),
            ))
        });
        let _ = self.metadata.set(Metadata {
            properties,
            aspect_properties,
            missing,
        });
    }

    /// True if the Property `name` has the JavaScript type in the
    /// accessible Properties. The name is matched in any letter case.
    fn is_javascript(&self, name: &str) -> bool {
        self.metadata.get().is_some_and(|metadata| {
            metadata.properties.iter().any(|property| {
                property.name.eq_ignore_ascii_case(name)
                    && property.value_type == PropertyValueType::JavaScript
            })
        })
    }

    /// The data for a response's `browserderived` member. Each Property
    /// has its Value or its null reason. A Property the member leaves out
    /// has the reason it is missing.
    fn portion_data(&self, portion: &Map<String, Value>) -> BrowserDerivedData {
        let mut data = BrowserDerivedData::new();
        for (name, value) in aspect_values(portion) {
            match value {
                AspectValue::NoValue(reason) => {
                    data.no_values.insert(name, PropertyValue::String(reason));
                }
                AspectValue::Value(Value::String(script)) if self.is_javascript(name) => {
                    data.base
                        .insert(name, PropertyValue::JavaScript(script.clone()));
                }
                AspectValue::Value(value) => {
                    if let Some(value) = property_value(value) {
                        data.base.insert(name, value);
                    }
                }
            }
        }
        if let Some(missing) = self.metadata.get().and_then(|m| m.missing.as_ref()) {
            data.base.add_missing_property_source(Arc::clone(missing));
        }
        data
    }

    fn browser_derived_data(&self, data: &mut FlowData) -> Result<BrowserDerivedData> {
        Ok(
            match aspect_response(data, BROWSER_DERIVED_ELEMENT_DATA_KEY, ENGINE_NAME)? {
                AspectResponse::Portion(portion) => self.portion_data(&portion),
                AspectResponse::NoResponse => {
                    CloudRequestEngine::record_not_processed(
                        data,
                        ENGINE_NAME,
                        BROWSER_DERIVED_ELEMENT_DATA_KEY,
                        module_path!(),
                    );
                    let mut values = BrowserDerivedData::new();
                    values.base.mark_cloud_request_failed();
                    values
                }
            },
        )
    }
}

/// Core metadata for one `browserderived` Property, with the type the
/// accessible Properties give it.
fn core_metadata(property: &CloudPropertyMetaData) -> PropertyMetaData {
    let value_type = value_type(&property.value_type);
    let mut core =
        PropertyMetaData::new(&property.name, BROWSER_DERIVED_ELEMENT_DATA_KEY, value_type)
            .with_delay_execution(property.delay_execution)
            .with_evidence_properties(property.evidence_properties.iter().cloned());
    if let Some(category) = &property.category {
        core = core.with_category(category.clone());
    }
    core
}

/// The [`PropertyValueType`] for a type name from the accessible
/// Properties, in any letter case. An unknown name maps to text, because
/// any value can be read as text.
fn value_type(cloud_type: &str) -> PropertyValueType {
    match cloud_type.to_ascii_lowercase().as_str() {
        "bool" | "boolean" => PropertyValueType::Bool,
        "int32" | "integer" | "int" | "long" | "int64" => PropertyValueType::Integer,
        "double" | "single" | "float" => PropertyValueType::Double,
        "array" => PropertyValueType::StringList,
        "javascript" => PropertyValueType::JavaScript,
        _ => PropertyValueType::String,
    }
}

impl FlowElement for BrowserDerivedCloudEngine {
    fn process(&self, data: &mut FlowData) -> Result<()> {
        self.ensure_metadata();
        let values = self.browser_derived_data(data)?;
        data.get_or_add(BROWSER_DERIVED_DATA_KEY, || values)?;
        Ok(())
    }

    fn data_key(&self) -> &str {
        BROWSER_DERIVED_ELEMENT_DATA_KEY
    }

    fn evidence_key_filter(&self) -> &dyn EvidenceKeyFilter {
        // No evidence is used. The input is the request engine's response.
        &self.evidence_filter
    }

    fn properties(&self) -> &[PropertyMetaData] {
        self.metadata
            .get()
            .map_or(&[], |metadata| metadata.properties.as_slice())
    }

    fn properties_loaded(&self) -> bool {
        self.ensure_metadata();
        self.has_loaded_properties()
    }
}

impl AspectEngine for BrowserDerivedCloudEngine {
    fn engine_type_name(&self) -> &str {
        ENGINE_NAME
    }

    fn data_source_tier(&self) -> &str {
        ""
    }

    fn deployment(&self) -> EngineDeployment {
        EngineDeployment::Cloud
    }

    fn aspect_properties(&self) -> &[AspectPropertyMetaData] {
        self.metadata
            .get()
            .map_or(&[], |metadata| metadata.aspect_properties.as_slice())
    }

    fn has_loaded_properties(&self) -> bool {
        self.metadata.get().is_some()
    }

    fn property_list_request_failed(&self) -> bool {
        !self.has_loaded_properties() && self.request_engine.public_properties().is_err()
    }

    fn missing_property_reason(&self, property_name: &str) -> MissingPropertyResult {
        self.ensure_metadata();
        default_missing_property_reason(self, property_name)
    }
}

/// Fluent builder for [`BrowserDerivedCloudEngine`].
#[derive(Default)]
pub struct BrowserDerivedCloudEngineBuilder {
    request_engine: Option<Arc<CloudRequestEngine>>,
}

impl BrowserDerivedCloudEngineBuilder {
    /// A new builder, with no request engine set.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the [`CloudRequestEngine`] to read the response and accessible
    /// Properties from. The same request engine has to be added to the
    /// Pipeline ahead of this engine.
    pub fn cloud_request_engine(mut self, engine: Arc<CloudRequestEngine>) -> Self {
        self.request_engine = Some(engine);
        self
    }

    /// Builds the engine. Fails with [`Error::PipelineConfiguration`] if
    /// no request engine was set.
    pub fn build(self) -> Result<BrowserDerivedCloudEngine> {
        let request_engine = self.request_engine.ok_or_else(|| {
            Error::configuration(format!(
                "The '{ENGINE_NAME}' requires a 'CloudRequestEngine'. Set one with \
                 cloud_request_engine and add it to the Pipeline before this engine."
            ))
        })?;
        let engine = BrowserDerivedCloudEngine {
            request_engine,
            evidence_filter: EvidenceKeyFilterWhitelist::new(Vec::<String>::new()),
            metadata: OnceLock::new(),
        };
        engine.ensure_metadata();
        Ok(engine)
    }
}
