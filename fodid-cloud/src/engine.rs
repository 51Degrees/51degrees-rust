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

//! The cloud 51Degrees-identifier engine and its builder.

use std::sync::Arc;

use once_cell::sync::OnceCell;

#[cfg(test)]
use fiftyone_cloud_request_engine::aspect::aspect_portion;
use fiftyone_cloud_request_engine::aspect::{aspect_response, AspectResponse};
use fiftyone_cloud_request_engine::{CloudRequestEngine, LicensedProducts};
use fiftyone_fodid_core::{
    default_aspect_property_metadata, default_property_metadata, FodIdDataBase, FodIdEngine,
    FODID_DATA_KEY, FODID_ELEMENT_DATA_KEY,
};
use fiftyone_pipeline_core::{
    Error, EvidenceKeyFilter, EvidenceKeyFilterWhitelist, FlowData, FlowElement, PropertyMetaData,
    PropertyValueType, Result,
};
use fiftyone_pipeline_engines::{
    default_missing_property_reason, AspectEngine, AspectPropertyMetaData, EngineDeployment,
    MissingPropertyResult, MissingPropertySource,
};

use crate::dto::map_fodid_portion;

/// The engine's name in log records and messages.
const ENGINE_NAME: &str = "FodIdCloudEngine";

/// The cloud 51Degrees-identifier engine.
///
/// The engine consumes the JSON response stored by a [`CloudRequestEngine`]
/// earlier in the same pipeline, slices out the `fodid` member it owns and maps
/// it into a [`FodIdDataBase`], stored under [`FODID_DATA_KEY`]. That data
/// carries each of the six 51Dids the response gave as a raw base64 OWID string
/// and, on demand, as a parsed [`FodId`](fodid::FodId) value.
///
/// # Where it sits
///
/// A cloud identifier pipeline has a [`CloudRequestEngine`] followed by a
/// [`FodIdCloudEngine`]. The request engine makes the single HTTP call and
/// stores the raw JSON under its `cloud` data key; this engine reads that JSON.
/// It must therefore be added to the pipeline *after* the request engine.
///
/// # The 51Did engine surface
///
/// The engine implements [`FodIdEngine`] from `fiftyone-fodid-core`, so code
/// that accepts any engine producing 51Dids accepts it. It is the only such
/// engine in these crates, because the cloud holds the key 51Degrees signs
/// 51Dids with.
///
/// # Evidence
///
/// This engine reads no evidence of its own; the request engine before it
/// gathers the device-detection evidence (User-Agent / UA-CH), the client IP and
/// the `id.usage` usage-policy value that drive the lookup. Its
/// [`FlowElement::evidence_key_filter`] is therefore an empty whitelist.
///
/// # Response cache
///
/// The request engine never stores a response made for one visitor in its
/// response cache, and never serves one from it. A response is made for one
/// visitor when it carries a 51Did, a non-empty JavaScript Property of
/// `browserderived` or a sealed HumanConfidence result. The same applies
/// when it answers a request that carries a session id, a sequence, a JA4,
/// HTTP/2 settings or a sealed HumanConfidence result to redeem. The cloud
/// creates new 51Did values for every request that asks for them, and each
/// visitor receives the 51Did created for their own request. The cache
/// rarely answers in a web pipeline, because a web pipeline adds a session
/// id and sequence to every request unless its sequence element is turned
/// off.
///
/// # Metadata
///
/// The property metadata is derived lazily from the request engine's
/// accessible properties on first use, taking the product whose key is `fodid`
/// compared ignoring case, as the cloud service reports it as `FODid`.
/// Until that fetch succeeds the engine reports the shared default metadata (the
/// six identifier properties), so a consumer always sees the documented set.
///
/// # Example
///
/// ```no_run
/// use std::sync::Arc;
/// use fiftyone_pipeline_core::{Evidence, Pipeline};
/// use fiftyone_cloud_request_engine::CloudRequestEngine;
/// use fiftyone_fodid_cloud::{FodIdCloudEngine, FodIdData, FODID_DATA_KEY};
///
/// let request_engine = Arc::new(
///     CloudRequestEngine::builder()
///         .resource_key("my-resource-key")
///         .build()
///         .unwrap(),
/// );
/// let fodid_engine = FodIdCloudEngine::builder()
///     .cloud_request_engine(request_engine.clone())
///     .build()
///     .unwrap();
///
/// let pipeline = Pipeline::builder()
///     .add_element(request_engine)
///     .add_element(Arc::new(fodid_engine))
///     .build()
///     .unwrap();
///
/// let mut data = pipeline.create_flow_data_with(
///     Evidence::builder()
///         .add("header.user-agent", "Mozilla/5.0")
///         .add("query.client-ip", "185.28.167.78")
///         .add("query.id.usage", "non-marketing")
///         .build(),
/// );
/// data.process().unwrap();
/// if let Some(fodid) = data.get(FODID_DATA_KEY) {
///     if let Ok(id) = fodid.id_prob_global().value() {
///         println!("global 51Did: {id}");
///     }
/// }
/// ```
pub struct FodIdCloudEngine {
    /// The request engine whose response and accessible-properties this engine
    /// reads. Held so the metadata can be discovered lazily on first use.
    request_engine: Arc<CloudRequestEngine>,

    /// The empty evidence filter. This engine reads no evidence directly.
    evidence_filter: EvidenceKeyFilterWhitelist,

    /// Lazily derived core metadata for the identifier product, cached after the
    /// first successful discovery from the request engine.
    properties: OnceCell<Vec<PropertyMetaData>>,
    /// The aspect view of the same metadata.
    aspect_properties: OnceCell<Vec<AspectPropertyMetaData>>,
    /// Why a 51Did is missing from a response, given with a Resource Key.
    missing: OnceCell<Arc<MissingPropertySource>>,

    /// The shared default core metadata, returned before discovery completes.
    default_properties: Vec<PropertyMetaData>,
    /// The shared default aspect metadata, returned before discovery completes.
    default_aspect_properties: Vec<AspectPropertyMetaData>,
}

impl FodIdCloudEngine {
    /// Start building a cloud 51Degrees-identifier engine.
    pub fn builder() -> FodIdCloudEngineBuilder {
        FodIdCloudEngineBuilder::new()
    }

    /// The request engine this engine reads its input and metadata from.
    pub fn cloud_request_engine(&self) -> &Arc<CloudRequestEngine> {
        &self.request_engine
    }

    /// Derive the identifier metadata from the request engine's accessible
    /// properties, taking the product keyed by `fodid` compared ignoring case,
    /// because the cloud service reports the product as `FODid`. Each property
    /// keeps the category the list gives it. Returns `None` if the resource key
    /// grants no identifier product or lists it with no properties.
    fn derive_metadata(
        products: &LicensedProducts,
    ) -> Option<(Vec<PropertyMetaData>, Vec<AspectPropertyMetaData>)> {
        let product = products
            .products
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(FODID_ELEMENT_DATA_KEY))
            .map(|(_, product)| product)?;
        if product.properties.is_empty() {
            return None;
        }

        let mut core = Vec::with_capacity(product.properties.len());
        let mut aspect = Vec::with_capacity(product.properties.len());

        for property in &product.properties {
            // The identifier values are base64 strings, so the published value
            // type is always a string regardless of how the cloud labels it.
            let mut core_meta = PropertyMetaData::new(
                &property.name,
                FODID_ELEMENT_DATA_KEY,
                PropertyValueType::String,
            );
            if let Some(category) = &property.category {
                core_meta = core_meta.with_category(category.clone());
            }
            let mut aspect_meta = AspectPropertyMetaData::from_core(core_meta.clone());
            if let Some(tier) = &product.data_tier {
                aspect_meta = aspect_meta.with_data_tiers([tier.clone()]);
            }
            core.push(core_meta);
            aspect.push(aspect_meta);
        }
        Some((core, aspect))
    }

    /// Set the metadata once the request engine's discovery has completed.
    ///
    /// Until then the caches stay empty and the engine reports the shared
    /// defaults. When the accessible properties hold no identifier product, or
    /// list it with no properties, the engine gets empty metadata, as the
    /// cloud aspect engine specification says. An engine with only a license
    /// key takes its metadata from the properties the license key entitles,
    /// as the cloud request engine specification says. With a
    /// resource key the call that sets the empty metadata logs a warning
    /// naming the data key, so the missing product is logged once. The
    /// properties are set last because a request that finds them set reads
    /// the rest.
    fn ensure_metadata(&self) {
        if self.properties.get().is_some() {
            return;
        }
        let Ok(products) = self.request_engine.public_properties() else {
            return;
        };
        match Self::derive_metadata(products) {
            Some((core, aspect)) => {
                self.set_missing(&aspect);
                let _ = self.aspect_properties.set(aspect);
                let _ = self.properties.set(core);
            }
            None => {
                self.set_missing(&[]);
                let _ = self.aspect_properties.set(Vec::new());
                if self.properties.set(Vec::new()).is_ok()
                    && self.request_engine.resource_key().is_some()
                {
                    log::warn!(
                        "Aspect properties could not be loaded for {ENGINE_NAME} - \
                         '{FODID_ELEMENT_DATA_KEY}'. The resource key does not include \
                         access to any properties under '{FODID_ELEMENT_DATA_KEY}'."
                    );
                }
            }
        }
    }

    /// Set the reason for each 51Did missing from a response. The reasons
    /// name a Resource Key, so a License Key alone sets none, as for the
    /// other cloud engines.
    fn set_missing(&self, properties: &[AspectPropertyMetaData]) {
        if self.request_engine.resource_key().is_some() {
            let _ = self.missing.set(Arc::new(MissingPropertySource::new(
                FODID_ELEMENT_DATA_KEY,
                ENGINE_NAME,
                EngineDeployment::Cloud,
                self.data_source_tier(),
                properties.to_vec(),
            )));
        }
    }

    /// Take the `fodid` portion of the cloud response through the shared
    /// Cloud Aspect Engine processing in
    /// [`fiftyone_cloud_request_engine::aspect`] and build the element data
    /// from it, or `None` when the request engine left no response.
    ///
    /// Returns an [`Error::PipelineConfiguration`] when there is no cloud
    /// request data, which almost always means no [`CloudRequestEngine`] ran
    /// before this engine. A response with no `fodid` portion gives empty
    /// data and no error. The data gives the reason for each 51Did the
    /// portion leaves out.
    fn build_data(&self, data: &FlowData) -> Result<Option<FodIdDataBase>> {
        match aspect_response(data, FODID_ELEMENT_DATA_KEY, ENGINE_NAME)? {
            AspectResponse::Portion(portion) => {
                let mut element = map_fodid_portion(&portion);
                if let Some(missing) = self.missing.get() {
                    element
                        .base_mut()
                        .add_missing_property_source(Arc::clone(missing));
                }
                Ok(Some(element))
            }
            AspectResponse::NoResponse => Ok(None),
        }
    }

    /// Build the element data from a whole cloud response body, as
    /// [`FodIdCloudEngine::build_data`] does from a pipeline's response.
    #[cfg(test)]
    fn parse_json(&self, json: &str) -> Result<FodIdDataBase> {
        aspect_portion(json, FODID_ELEMENT_DATA_KEY).map(|portion| map_fodid_portion(&portion))
    }
}

impl FlowElement for FodIdCloudEngine {
    fn process(&self, data: &mut FlowData) -> Result<()> {
        self.ensure_metadata();
        let element = match self.build_data(data)? {
            Some(element) => element,
            None => {
                CloudRequestEngine::record_not_processed(
                    data,
                    ENGINE_NAME,
                    FODID_ELEMENT_DATA_KEY,
                    module_path!(),
                );
                let mut element = FodIdDataBase::new();
                element.base_mut().mark_cloud_request_failed();
                element
            }
        };
        data.get_or_add(FODID_DATA_KEY, || element)?;
        Ok(())
    }

    fn data_key(&self) -> &str {
        FODID_ELEMENT_DATA_KEY
    }

    fn evidence_key_filter(&self) -> &dyn EvidenceKeyFilter {
        &self.evidence_filter
    }

    fn properties(&self) -> &[PropertyMetaData] {
        match self.properties.get() {
            Some(properties) => properties,
            None => &self.default_properties,
        }
    }

    /// Reads the cloud's property list first if discovery has completed
    /// since the engine last looked, so the answer is current.
    fn properties_loaded(&self) -> bool {
        self.ensure_metadata();
        self.has_loaded_properties()
    }
}

impl AspectEngine for FodIdCloudEngine {
    fn engine_type_name(&self) -> &str {
        ENGINE_NAME
    }

    fn data_source_tier(&self) -> &str {
        // Cloud engines have no on-premise data tier.
        ""
    }

    fn deployment(&self) -> EngineDeployment {
        EngineDeployment::Cloud
    }

    fn aspect_properties(&self) -> &[AspectPropertyMetaData] {
        match self.aspect_properties.get() {
            Some(properties) => properties,
            None => &self.default_aspect_properties,
        }
    }

    fn has_loaded_properties(&self) -> bool {
        self.properties.get().is_some()
    }

    /// The request engine asks for the property list when it is built, or is
    /// given it, so a list it still lacks is one whose request failed.
    fn property_list_request_failed(&self) -> bool {
        !self.has_loaded_properties() && self.request_engine.public_properties().is_err()
    }

    fn missing_property_reason(&self, property_name: &str) -> MissingPropertyResult {
        // Read the metadata if discovery has completed, so the reason reflects
        // the live cloud metadata rather than the pre-discovery defaults.
        self.ensure_metadata();
        default_missing_property_reason(self, property_name)
    }
}

impl FodIdEngine for FodIdCloudEngine {}

/// A fluent builder for [`FodIdCloudEngine`] instances.
///
/// The cloud request engine is required, as the engine reads both its JSON
/// response and its accessible properties.
pub struct FodIdCloudEngineBuilder {
    request_engine: Option<Arc<CloudRequestEngine>>,
}

impl FodIdCloudEngineBuilder {
    /// Create a builder with no request engine set.
    pub fn new() -> Self {
        FodIdCloudEngineBuilder {
            request_engine: None,
        }
    }

    /// Set the [`CloudRequestEngine`] this engine reads from (required). The same
    /// request engine instance must be added to the pipeline before the
    /// identifier cloud engine.
    pub fn cloud_request_engine(mut self, engine: Arc<CloudRequestEngine>) -> Self {
        self.request_engine = Some(engine);
        self
    }

    /// Build the engine, returning an [`Error::PipelineConfiguration`] if no
    /// cloud request engine was supplied.
    pub fn build(self) -> Result<FodIdCloudEngine> {
        let request_engine = self.request_engine.ok_or_else(|| {
            Error::configuration(
                "a FodIdCloudEngine requires a CloudRequestEngine; \
                 set one with .cloud_request_engine(..)",
            )
        })?;

        Ok(FodIdCloudEngine {
            request_engine,
            evidence_filter: EvidenceKeyFilterWhitelist::new(Vec::<String>::new()),
            properties: OnceCell::new(),
            aspect_properties: OnceCell::new(),
            missing: OnceCell::new(),
            default_properties: default_property_metadata(),
            default_aspect_properties: default_aspect_property_metadata(),
        })
    }
}

impl Default for FodIdCloudEngineBuilder {
    fn default() -> Self {
        FodIdCloudEngineBuilder::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fiftyone_cloud_request_engine::{
        CloudEngineState, CloudHttpClient, CloudHttpRequest, CloudHttpResponse,
    };
    use fiftyone_fodid_core::FodIdData;

    /// A request engine wired to a stub HTTP client, so no network is touched.
    ///
    /// An empty state is supplied so the builder resolves without a discovery
    /// fetch (the stub would otherwise error). The 51Did engine reports its six
    /// fixed identifier properties regardless of the cloud metadata, so an empty
    /// accessible-properties set is fine here.
    fn request_engine() -> Arc<CloudRequestEngine> {
        struct Stub;
        impl CloudHttpClient for Stub {
            fn send(
                &self,
                _request: &CloudHttpRequest,
            ) -> std::result::Result<CloudHttpResponse, String> {
                Err("no network in tests".to_owned())
            }
        }
        Arc::new(
            CloudRequestEngine::builder()
                .resource_key("test-key")
                .http_client(Arc::new(Stub))
                .set_state(CloudEngineState::default())
                .build()
                .unwrap(),
        )
    }

    fn engine() -> FodIdCloudEngine {
        FodIdCloudEngine::builder()
            .cloud_request_engine(request_engine())
            .build()
            .unwrap()
    }

    #[test]
    fn build_requires_request_engine() {
        match FodIdCloudEngine::builder().build() {
            Err(Error::PipelineConfiguration { .. }) => {}
            Err(other) => panic!("expected a configuration error, got {other:?}"),
            Ok(_) => panic!("expected a configuration error without a request engine"),
        }
    }

    #[test]
    fn data_key_and_deployment_match_contract() {
        let engine = engine();
        assert_eq!(engine.data_key(), "fodid");
        assert_eq!(engine.deployment(), EngineDeployment::Cloud);
        assert_eq!(engine.data_source_tier(), "");
        // No evidence is read directly.
        assert!(!engine.evidence_key_filter().include("header.user-agent"));
    }

    #[test]
    fn is_a_fodid_engine() {
        // Held as the trait any engine producing 51Dids implements, the
        // engine still answers as the cloud engine.
        let engine: Arc<dyn FodIdEngine> = Arc::new(engine());
        assert_eq!(engine.data_key(), FODID_ELEMENT_DATA_KEY);
        assert_eq!(engine.deployment(), EngineDeployment::Cloud);
        assert_eq!(engine.engine_type_name(), ENGINE_NAME);
    }

    #[test]
    fn default_metadata_is_reported_before_discovery() {
        // Discovery cannot reach the stub cloud, so the engine reports the six
        // default identifier properties.
        let engine = engine();
        assert_eq!(engine.properties().len(), 6);
        assert_eq!(engine.aspect_properties().len(), 6);
        assert!(!engine.has_loaded_properties());
    }

    #[test]
    fn metadata_is_derived_from_the_product_as_the_cloud_names_it() {
        // The cloud service reports the product as "FODid", which differs in
        // case from the "fodid" element data key.
        let products = LicensedProducts::parse(
            r#"{"Products":{"FODid":{"DataTier":"CloudV5Bespoke","Properties":[
                {"Name":"IdProbGlobal","Type":"String"},
                {"Name":"IdRandGlobal","Type":"String"}
            ]}}}"#,
        )
        .unwrap();
        let (core, aspect) = FodIdCloudEngine::derive_metadata(&products)
            .expect("the FODid product is found whatever its case");
        let names: Vec<&str> = core.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["IdProbGlobal", "IdRandGlobal"]);
        assert_eq!(aspect.len(), 2);

        // A product with no properties, or no identifier product at all,
        // still leaves the engine on its defaults.
        for json in [
            r#"{"Products":{"FODid":{"Properties":[]}}}"#,
            r#"{"Products":{"device":{"Properties":[{"Name":"IsMobile","Type":"Bool"}]}}}"#,
        ] {
            let products = LicensedProducts::parse(json).unwrap();
            assert!(FodIdCloudEngine::derive_metadata(&products).is_none());
        }
    }

    #[test]
    fn parses_a_representative_response() {
        let json = r#"{
            "fodid": {
                "idprobglobal": "AzUxZC5lcwBzGTMA",
                "idproblic": null,
                "idproblicnullreason": "The usage policy does not permit a licence identifier."
            }
        }"#;

        let data = engine().parse_json(json).unwrap();

        assert_eq!(data.id_prob_global().value().unwrap(), "AzUxZC5lcwBzGTMA");
        let lic = data.id_prob_lic();
        assert!(!lic.has_value());

        use fiftyone_pipeline_core::ElementData;
        assert_eq!(
            data.get("idproblicnullreason").unwrap().as_str(),
            Some("The usage policy does not permit a licence identifier.")
        );
    }

    #[test]
    fn absent_fodid_member_yields_empty_data() {
        let json = r#"{ "device": { "ismobile": true } }"#;
        let data = engine().parse_json(json).unwrap();
        assert!(!data.id_prob_global().has_value());
        assert!(!data.id_prob_lic().has_value());
    }

    #[test]
    fn empty_fodid_member_yields_empty_data() {
        let data = engine().parse_json(r#"{ "fodid": {} }"#).unwrap();
        assert!(!data.id_prob_global().has_value());
    }

    #[test]
    fn missing_cloud_data_is_a_configuration_error() {
        use fiftyone_pipeline_core::{Evidence, Pipeline};
        let pipeline = Pipeline::builder()
            .add_element(Arc::new(engine()))
            .suppress_process_exceptions(false)
            .build()
            .unwrap();
        let mut data = pipeline.create_flow_data_with(Evidence::builder().build());
        assert!(
            data.process().is_err(),
            "missing upstream cloud data must error"
        );
    }
}
