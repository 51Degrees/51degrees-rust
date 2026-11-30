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

//! The error an engine gives for a missing property carries the description
//! the engine's missing property reason gives, which that reason builds from
//! the missing properties table of the properties specification.
//! See https://github.com/51Degrees/specifications/blob/0dbb50966a22658724e32f407fc95c5ff4776a99/pipeline-specification/features/properties.md?plain=1#L111-L140

use fiftyone_pipeline_core::{
    Error, EvidenceKeyFilter, EvidenceKeyFilterWhitelist, FlowData, FlowElement, PropertyMetaData,
    PropertyValueType, Result,
};
use fiftyone_pipeline_engines::{
    AspectEngine, AspectPropertyMetaData, EngineDeployment, MissingPropertyReason,
};

/// The engine's data key, which every message names.
const DATA_KEY: &str = "device";

/// An engine whose deployment, data tier, metadata and typed accessors are
/// set by the test.
struct TestEngine {
    filter: EvidenceKeyFilterWhitelist,
    properties: Vec<PropertyMetaData>,
    aspect_properties: Vec<AspectPropertyMetaData>,
    deployment: EngineDeployment,
    tier: &'static str,
    loaded: bool,
    list_request_failed: bool,
    typed: bool,
}

impl TestEngine {
    /// An on-premise engine on the Lite tier whose metadata lists
    /// `properties`.
    fn on_premise(properties: Vec<AspectPropertyMetaData>) -> Self {
        TestEngine {
            filter: EvidenceKeyFilterWhitelist::new(["header.user-agent"]),
            properties: Vec::new(),
            aspect_properties: properties,
            deployment: EngineDeployment::OnPremise,
            tier: "Lite",
            loaded: true,
            list_request_failed: false,
            typed: false,
        }
    }

    /// A cloud engine whose metadata lists `properties`.
    fn cloud(properties: Vec<AspectPropertyMetaData>) -> Self {
        TestEngine {
            deployment: EngineDeployment::Cloud,
            tier: "",
            ..Self::on_premise(properties)
        }
    }
}

impl FlowElement for TestEngine {
    fn process(&self, _data: &mut FlowData) -> Result<()> {
        Ok(())
    }
    fn data_key(&self) -> &str {
        DATA_KEY
    }
    fn evidence_key_filter(&self) -> &dyn EvidenceKeyFilter {
        &self.filter
    }
    fn properties(&self) -> &[PropertyMetaData] {
        &self.properties
    }
}

impl AspectEngine for TestEngine {
    fn data_source_tier(&self) -> &str {
        self.tier
    }
    fn deployment(&self) -> EngineDeployment {
        self.deployment
    }
    fn aspect_properties(&self) -> &[AspectPropertyMetaData] {
        &self.aspect_properties
    }
    fn has_loaded_properties(&self) -> bool {
        self.loaded
    }
    fn property_list_request_failed(&self) -> bool {
        self.list_request_failed
    }
    fn has_typed_property(&self, _property_name: &str) -> bool {
        self.typed
    }
}

/// A property of the engine's aspect.
fn property(name: &str) -> AspectPropertyMetaData {
    AspectPropertyMetaData::new(name, DATA_KEY, PropertyValueType::String)
}

/// An engine for each row of the missing properties table, with the reason
/// the row gives, and the name of the property each asks for.
fn rows() -> Vec<(&'static str, TestEngine, MissingPropertyReason)> {
    let mut no_tiers = TestEngine::on_premise(Vec::new());
    no_tiers.typed = true;
    let mut not_loaded = TestEngine::cloud(Vec::new());
    not_loaded.loaded = false;
    not_loaded.list_request_failed = true;
    vec![
        (
            "data tiers known",
            TestEngine::on_premise(vec![
                property("HardwareName").with_data_tiers(["Enterprise", "TAC"])
            ]),
            MissingPropertyReason::DataFileUpgradeRequired,
        ),
        (
            "data tiers not known",
            no_tiers,
            MissingPropertyReason::DataFileUpgradeRequired,
        ),
        (
            "excluded in configuration",
            TestEngine::on_premise(vec![property("HardwareName")
                .with_data_tiers(["Lite"])
                .map_core(|core| core.with_available(false))]),
            MissingPropertyReason::PropertyExcludedFromConfig,
        ),
        (
            "product not included with the resource key",
            TestEngine::cloud(Vec::new()),
            MissingPropertyReason::ProductNotAccessibleWithResourceKey,
        ),
        (
            "property not included with the resource key",
            TestEngine::cloud(vec![property("IsMobile"), property("PlatformName")]),
            MissingPropertyReason::PropertyNotAccessibleWithResourceKey,
        ),
        (
            "request to the remote server failed",
            not_loaded,
            MissingPropertyReason::CloudRequestFailed,
        ),
        (
            "unknown",
            TestEngine::on_premise(Vec::new()),
            MissingPropertyReason::Unknown,
        ),
    ]
}

/// For each row of the table, the error's text is the description the
/// engine's missing property reason gives, and the error carries the row's
/// reason.
#[test]
fn the_error_gives_the_description_for_each_row() {
    for (row, engine, reason) in rows() {
        let result = engine.missing_property_reason("HardwareName");
        assert_eq!(result.reason, reason, "{row}: the reason");
        let error = engine.property_missing_error("HardwareName");
        assert_eq!(error.to_string(), result.description, "{row}: the text");
        assert!(
            error
                .to_string()
                .starts_with("Property 'HardwareName' not found in data for element 'device'. "),
            "{row}: the text names the property and the element: {error}"
        );
    }
}

/// The error carries the property, the element, the reason and the
/// description, so a caller can act on the reason without reading the text.
#[test]
fn the_error_carries_the_reason_and_the_description() {
    for (row, engine, reason) in rows() {
        let result = engine.missing_property_reason("HardwareName");
        match engine.property_missing_error("HardwareName") {
            Error::MissingProperty {
                property,
                element_data_key,
                reason: carried,
                description,
            } => {
                assert_eq!(property, "HardwareName", "{row}: the property");
                assert_eq!(element_data_key, DATA_KEY, "{row}: the element");
                assert_eq!(carried, reason, "{row}: the reason");
                assert_eq!(description, result.description, "{row}: the description");
            }
            other => panic!("{row}: unexpected error: {other:?}"),
        }
    }
}
