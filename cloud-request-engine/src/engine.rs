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

//! The cloud request engine and its builder.

use std::any::Any;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use fiftyone_caching::PutCache;
use fiftyone_pipeline_core::constants::{
    EVIDENCE_COOKIE_PREFIX, EVIDENCE_HTTP_REQUEST_KEY, EVIDENCE_NEVER_PASSED_ON,
    EVIDENCE_QUERY_PREFIX, EVIDENCE_SEPARATOR,
};
use fiftyone_pipeline_core::redact::{hide_apart, license_keys, mask, redact_with, HIDDEN};
use fiftyone_pipeline_core::{
    passed_on_value, Error, Evidence, EvidenceEntry, EvidenceKeyFilter, EvidenceKeyFilterWhitelist,
    EvidencePrefix, FlowData, FlowElement, FlowError, PropertyMetaData, PropertyValueType, Result,
    TypedKey,
};
use fiftyone_pipeline_engines::{AspectEngine, AspectPropertyMetaData, EngineDeployment};
use serde::de::IgnoredAny;
// std::time::Instant panics on wasm32-unknown-unknown, which has no clock.
use web_time::Instant;

use crate::aspect::leave_out_of_reasons;
use crate::constants;
use crate::data::{CloudRequestData, Fetched};
use crate::http::{
    AsyncCloudHttpClient, CloudHttpClient, CloudHttpRequest, CloudHttpResponse, HttpMethod,
};
use crate::human_confidence::{self, SealedHumanConfidence};
use crate::json::{leave_out_of_json, leave_out_of_members};
use crate::properties::LicensedProducts;
use crate::recovery::{RecoveryConfig, RecoveryGate};
use crate::response::{cloud_error, validate_hiding, validate_keeping_warnings, ParsedResponse};
use crate::state::CloudEngineState;
use crate::transaction::{self, HumanConfidencePage, HumanConfidenceTransactions};

/// The longest recovery period the engine holds, 100 years in seconds, so
/// that adding it to the current instant cannot overflow.
const RECOVERY_SECONDS_MAX: f64 = 100.0 * 365.25 * 24.0 * 60.0 * 60.0;

/// What a build with no client and no built-in one says, for a caller of
/// the builder in code.
const NO_CLIENT: &str = "no CloudHttpClient was supplied and the `reqwest-client` feature is \
                         not enabled, so the CloudRequestEngine has no HTTP transport; \
                         supply one with CloudRequestEngineBuilder::http_client(..) or \
                         enable the `reqwest-client` feature to use the built-in reqwest \
                         client";

/// What processing says when the engine has only an asynchronous client and
/// the flow data was not given to [`CloudRequestEngine::fetch`] first.
const NOT_FETCHED: &str = "the CloudRequestEngine has only an asynchronous client, so its \
                           request is made by CloudRequestEngine::fetch, which must be \
                           awaited with the flow data before the flow data is processed";

/// What `build` says when the builder has only an asynchronous client and no
/// saved state, so it cannot make the discovery requests.
const BUILD_ASYNC: &str = "the CloudRequestEngineBuilder has only an asynchronous client, \
                           so build cannot fetch the evidence keys and accessible \
                           properties. Use build_async, or supply a saved state with \
                           set_state";

/// The set of resolved endpoint URLs the engine talks to.
#[derive(Debug, Clone)]
struct Endpoints {
    /// The data (JSON) endpoint, POSTed to with the evidence form body.
    data: String,
    /// The accessible-properties endpoint, asked at build time.
    properties: String,
    /// The evidence-keys endpoint, asked at build time.
    evidence_keys: String,
}

/// An engine that makes requests to the 51Degrees cloud service.
///
/// On
/// [`FlowElement::process`] it filters the flow data's evidence down to the keys
/// the server accepts, strips each key's prefix following the evidence
/// precedence rules, POSTs the result as url-encoded form data to the `json`
/// endpoint, and stores the raw JSON response body in its element data under the
/// `cloud-response` data key. Downstream cloud aspect engines read that JSON.
///
/// # Credentials
///
/// A request needs a resource key, a license key, or both, and which of them
/// is present decides whether the caller names the properties it wants.
/// [`CloudRequestEngineBuilder::build`] settles the combination and refuses
/// the ones the service cannot answer as the caller intends.
///
/// A resource key states which properties it carries, and the service returns
/// all of them, adding any named in a property list sent with it.
///
/// ```no_run
/// # use fiftyone_cloud_request_engine::CloudRequestEngine;
/// let _engine = CloudRequestEngine::builder()
///     .resource_key("my-resource-key")
///     .build()
///     .unwrap();
/// ```
///
/// A property list beside a resource key adds the listed properties to those
/// the resource key carries. A license key alongside the resource key grants
/// the listed properties it covers, a listed property that no license grants
/// comes back with no value and the reason that it is a paid feature, and a
/// name the service does not know is not returned.
///
/// ```no_run
/// # use fiftyone_cloud_request_engine::CloudRequestEngine;
/// let _engine = CloudRequestEngine::builder()
///     .resource_key("my-resource-key")
///     .license_key("my-license-key")
///     .values(["device.hardwarevendor"])
///     .build()
///     .unwrap();
/// ```
///
/// A license key on its own carries no property list, so the caller names the
/// properties it wants and the service answers with those alone. The service
/// refuses a license-key request that names none.
///
/// ```no_run
/// # use fiftyone_cloud_request_engine::CloudRequestEngine;
/// let _engine = CloudRequestEngine::builder()
///     .license_key("my-license-key")
///     .values(["device.ismobile", "device.iscrawler"])
///     .build()
///     .unwrap();
/// ```
///
/// Settling the combination at build time means a request cannot fail for this
/// reason afterwards, so a downstream element always receives an answer rather
/// than meeting a configuration mistake as a failed request on the critical
/// path, where the pipeline has no data to work with.
///
/// # Discovery at build time
///
/// The accepted evidence keys (`evidencekeys`) and accessible properties
/// (`accessibleproperties`) depend on the keys, so they are fetched from the
/// cloud. The accessible properties are asked for with the resource key and,
/// when one is set, the license key, because a license key adds products
/// to those the resource key carries and the data request sends both. The
/// builder fetches both when it builds the engine, so a built engine is
/// normally ready to process with no further discovery.
///
/// A failure is handled as the
/// [start-up section](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/pipeline-elements/cloud-request-engine.md#start-up-activity)
/// of the specification says. A 4xx answer, such as an unknown resource key,
/// is a configuration error no retry can fix, so
/// [`CloudRequestEngineBuilder::build`] returns it. Any other failure, being
/// the service unreachable, a timeout, a 5xx answer or a body that cannot be
/// read, is logged and the build completes. Each process call
/// then retries the discovery that is missing and fails until it succeeds,
/// so a cloud outage at start-up cannot stop the application starting.
/// Until then [`CloudRequestEngine::public_properties`] and
/// [`CloudRequestEngine::accepted_evidence_keys`] return an error and the
/// engine's evidence key filter accepts nothing.
///
/// An engine holding a license key and no resource key asks for the
/// accessible properties with the license key, sent as `license` in the body
/// of a POST so that the key stays out of request logs. The cloud answers it
/// with every property the license key entitles.
///
/// # Persisting discovered state
///
/// Both discovery results depend only on the keys, so they can be lifted
/// out of one engine and injected into another to skip the build-time fetch
/// entirely. This matters on a short-lived host such as a `wasm32-wasip1` edge
/// instance, which would otherwise repeat the two round-trips on every cold
/// start. Build an engine, call [`CloudRequestEngineBuilder::export_state`] on the
/// builder to obtain a serializable [`CloudEngineState`], persist it in the host's
/// store, and pass it to the next builder's
/// [`CloudRequestEngineBuilder::set_state`]. When a state is supplied the builder
/// uses it and makes no discovery call. The engine itself holds only the working
/// values it needs and knows nothing about the snapshot.
///
/// # Recovery mode
///
/// Repeated request failures within a window trip a [`RecoveryGate`], which then
/// short-circuits requests for a recovery period so a slow or failing cloud
/// cannot stall consumer requests. A failure counts when the request did not
/// complete, or the service answered with a status of 500 or more, a 429, or a
/// success status whose body could not be used. A status from 400 to 499 other
/// than 429 answers the request's own content, which any visitor can choose,
/// so it does not count, because the gate is shared by every visitor. See the
/// [recovery-mode section](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/pipeline-elements/cloud-request-engine.md#recovery-mode).
///
/// # Example
///
/// ```no_run
/// use std::sync::Arc;
/// use fiftyone_pipeline_core::{Evidence, Pipeline};
/// use fiftyone_cloud_request_engine::CloudRequestEngine;
///
/// let engine = CloudRequestEngine::builder()
///     .resource_key("my-resource-key")
///     .build()
///     .unwrap();
///
/// let pipeline = Pipeline::builder()
///     .add_element(Arc::new(engine))
///     .suppress_process_exceptions(true)
///     .build()
///     .unwrap();
///
/// let mut data = pipeline.create_flow_data_with(
///     Evidence::builder().add("header.user-agent", "Mozilla/5.0").build(),
/// );
/// data.process().unwrap();
/// let cloud = data.get(CloudRequestEngine::DATA_KEY).unwrap();
/// if let Some(json) = cloud.json_response() {
///     println!("cloud JSON: {json}");
/// }
/// ```
pub struct CloudRequestEngine {
    /// The credential the request authenticates with. At least one of this and
    /// `license_key` is set, which the builder settled.
    resource_key: Option<String>,
    /// The other credential, which either stands alone or, beside a resource
    /// key, grants listed properties the resource key does not carry.
    license_key: Option<String>,
    /// The resource key, and the license key where one is set, kept so that an
    /// error on the way out can have them taken out of it by value. Matching
    /// the value itself catches a credential that the shape-based rules in
    /// [`fiftyone_pipeline_core::redact`] would not recognise.
    secrets: Secrets,
    /// The properties the caller asked for, sent as the `values` parameter.
    /// Never empty with a license key alone, and empty or not with a resource
    /// key.
    values: Vec<String>,
    /// Whether the asked-for properties have been compared against a response
    /// yet. The comparison runs once per engine, see
    /// [`CloudRequestEngine::missing_values_warning`].
    values_checked: AtomicBool,
    cloud_request_origin: Option<String>,
    endpoints: Endpoints,
    /// The client `process` sends through. [`None`] when the engine has only
    /// an asynchronous client.
    http: Option<Arc<dyn CloudHttpClient>>,
    /// The client [`CloudRequestEngine::fetch`] sends through, when one was
    /// supplied.
    async_http: Option<Arc<dyn AsyncCloudHttpClient>>,
    /// The request timeout the builder was given, which the built-in client
    /// applies. A client supplied to the builder keeps its own.
    timeout: Duration,
    recovery: RecoveryGate,

    /// An optional response cache, keyed by the request's evidence. When present,
    /// an identical request is served from the cache instead of calling the cloud.
    /// A response carrying a 51Did is never stored or served, see
    /// [`CloudRequestEngineBuilder::cache`]. A short-lived host (for example a
    /// `wasm32-wasip1` edge instance) can supply a cache backed by its own store,
    /// so responses survive across cold starts.
    response_cache: Option<Arc<dyn PutCache<String, String>>>,

    /// The core property metadata: `cloud-response`, `json-response`,
    /// `process-started` and `warnings`. Returned by [`FlowElement::properties`].
    properties: Vec<PropertyMetaData>,
    /// The aspect view of the same metadata.
    aspect_properties: Vec<AspectPropertyMetaData>,

    /// The evidence keys of the service's list for this resource key that the
    /// engine accepts. The list is fetched from the `evidencekeys` endpoint or supplied via
    /// [`CloudRequestEngineBuilder::set_state`]. Set at build time, or after a
    /// transient failure then, by the first process call that fetches them.
    /// The filter also takes the browser's answers, which the service cannot
    /// list (see [`AcceptedEvidence`]).
    evidence_filter: AcceptedEvidence,
    /// The accessible properties for this resource key, from the
    /// `accessibleproperties` endpoint, set as the evidence keys are.
    public_properties: OnceLock<LicensedProducts>,
    /// True where the accepted evidence keys were not known when the engine
    /// was built, so a web request's evidence can have been built without
    /// values the service accepts (see
    /// [`CloudRequestEngine::request_evidence`]).
    evidence_keys_deferred: bool,
    /// Held while a process call retries discovery. Requests that arrive
    /// during an attempt wait for it and use its result if it succeeded. After
    /// a failed attempt each makes its own in turn, unless the failures opened
    /// a recovery period, which then stops them before anything is sent.
    discovery: Mutex<()>,
    /// The transaction kept for each page, for sealed Human Confidence
    /// results.
    transactions: Arc<HumanConfidenceTransactions>,
}

impl CloudRequestEngine {
    /// The typed key under which this engine's [`CloudRequestData`] is stored in
    /// a flow data.
    pub const DATA_KEY: TypedKey<CloudRequestData> = TypedKey::new(constants::ELEMENT_DATA_KEY);

    /// Start building a cloud request engine.
    pub fn builder() -> CloudRequestEngineBuilder {
        CloudRequestEngineBuilder::new()
    }

    /// The resource key this engine sends with every request, or [`None`] when
    /// it authenticates with a license key instead.
    pub fn resource_key(&self) -> Option<&str> {
        self.resource_key.as_deref()
    }

    /// The properties this engine asks the cloud service for, as the caller
    /// named them. Empty when none were named, which a resource key allows.
    pub fn values(&self) -> &[String] {
        &self.values
    }

    /// The configured cloud-request origin, if any.
    pub fn cloud_request_origin(&self) -> Option<&str> {
        self.cloud_request_origin.as_deref()
    }

    /// The data endpoint URL POSTed to for each flow data.
    pub fn data_endpoint(&self) -> &str {
        &self.endpoints.data
    }

    /// The request timeout the engine was built with, where zero means no
    /// limit. The built-in client applies it, and a client supplied with
    /// [`CloudRequestEngineBuilder::http_client`] keeps its own.
    pub fn timeout(&self) -> Duration {
        self.timeout
    }

    /// The failures that open a recovery period, the window they must fall
    /// in, and the period's length.
    pub fn recovery_config(&self) -> RecoveryConfig {
        self.recovery.config()
    }

    /// The accessible properties for the configured credential.
    ///
    /// The builder normally resolves these at build time (fetched from the
    /// cloud, or supplied via [`CloudRequestEngineBuilder::set_state`]), and
    /// this accessor never performs I/O. Downstream cloud aspect engines call it
    /// to discover which properties the credential grants. After a transient
    /// failure at build time it returns an [`Error::CloudRequest`] until a
    /// process call has fetched them.
    ///
    /// For an engine authenticating with a license key alone they are the
    /// properties the license key entitles.
    pub fn public_properties(&self) -> Result<&LicensedProducts> {
        self.public_properties.get().ok_or_else(discovery_pending)
    }

    /// The evidence keys the service lists, without those that a request can't
    /// carry. A listed page id is kept, because the engine reads it itself.
    /// The engine's evidence filter also accepts the page id, the sealed Human
    /// Confidence result, and the `51D_` answers when the service doesn't list
    /// them.
    ///
    /// Resolved as [`CloudRequestEngine::public_properties`] are, so this never
    /// performs I/O and returns an [`Error::CloudRequest`] until they are known.
    pub fn accepted_evidence_keys(&self) -> Result<&EvidenceKeyFilterWhitelist> {
        self.evidence_filter.get().ok_or_else(discovery_pending)
    }

    /// True once both discovery results are available, which is at build time
    /// unless discovery failed transiently then.
    pub fn has_loaded_metadata(&self) -> bool {
        self.evidence_filter.get().is_some() && self.public_properties.get().is_some()
    }

    /// The evidence key filter the engine sends evidence through, which
    /// accepts only the browser's answers until the evidence keys are known.
    fn accepted(&self) -> &AcceptedEvidence {
        &self.evidence_filter
    }

    /// Fetch whichever discovery result is missing after a transient failure
    /// at build time. Does nothing once both are known.
    ///
    /// The recovery gate is checked once, before either request is sent, and
    /// a call it stops returns the gate's error with no record, because no
    /// request was made. .NET also checks the gate before the code that logs.
    /// The evidence keys are fetched first and a failure stops there, so an
    /// outage costs one failed request per call. A failed request logs the
    /// discovery error, as .NET does, and is returned, so suppressed process
    /// exceptions cover it. The warm-up warning is for the build alone.
    fn discover(&self, http: &dyn CloudHttpClient, made: &mut bool) -> Result<()> {
        if self.has_loaded_metadata() {
            return Ok(());
        }
        let _discovery = self
            .discovery
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        run_blocking(self.discover_through(Transport::Blocking(http), made))
    }

    /// The discovery of [`CloudRequestEngine::discover`] through either
    /// client, without its lock. An asynchronous caller does not take the
    /// lock, because on a single-threaded host a second request waiting on
    /// it would stop the thread, so requests that arrive during an attempt
    /// each make their own. `made` is set once the recovery gate lets a
    /// request be sent.
    async fn discover_through(&self, transport: Transport<'_>, made: &mut bool) -> Result<()> {
        if self.has_loaded_metadata() {
            return Ok(());
        }
        self.recovery
            .check()
            .map_err(|message| cloud_error(0, None, message))?;
        *made = true;
        let origin = self.cloud_request_origin.as_deref();
        if self.evidence_filter.get().is_none() {
            let filter = fetch_evidence_keys(
                transport,
                &self.recovery,
                &self.endpoints,
                origin,
                &self.secrets,
            )
            .await?;
            self.evidence_filter.set(filter);
        }
        if self.public_properties.get().is_none() {
            let products = fetch_public_properties(
                transport,
                &self.recovery,
                &self.endpoints,
                self.resource_key.as_deref(),
                self.license_key.as_deref(),
                origin,
                &self.secrets,
            )
            .await?;
            let _ = self.public_properties.set(products);
        }
        Ok(())
    }

    /// Make this flow data's cloud request ahead of processing, through the
    /// asynchronous client, or through the blocking one when the engine has
    /// no asynchronous client.
    ///
    /// A host that can only await its HTTP requests, such as a
    /// single-threaded `wasm32-unknown-unknown` host, awaits this with each
    /// flow data and then processes the flow data. Processing uses the outcome left here instead
    /// of making the request, so a failure is recorded on the flow data and
    /// returned as the pipeline's `suppress_process_exceptions` setting says.
    /// Discovery is retried first when it failed at build time, and the
    /// response cache and recovery mode apply as they do to processing.
    ///
    /// The request carries the evidence the flow data holds when this is
    /// called, with the web request's values where
    /// [discovery](crate#discovery) says they are sent, so evidence that an
    /// element placed before this engine adds while processing is not sent. A
    /// second call for the same flow data, or a call for one already
    /// processed, does nothing.
    ///
    /// ```no_run
    /// # use std::sync::Arc;
    /// # use fiftyone_cloud_request_engine::{AsyncCloudHttpClient, CloudRequestEngine};
    /// # use fiftyone_pipeline_core::{Evidence, Pipeline};
    /// # async fn run(client: Arc<dyn AsyncCloudHttpClient>) -> fiftyone_pipeline_core::Result<()> {
    /// let engine = Arc::new(
    ///     CloudRequestEngine::builder()
    ///         .resource_key("my-resource-key")
    ///         .async_http_client(client)
    ///         .build_async()
    ///         .await?,
    /// );
    /// let pipeline = Pipeline::builder()
    ///     .add_element(engine.clone())
    ///     .build()?;
    /// let mut data = pipeline.create_flow_data_with(
    ///     Evidence::builder().add("header.user-agent", "Mozilla/5.0").build(),
    /// );
    /// engine.fetch(&mut data).await;
    /// data.process()?;
    /// # Ok(())
    /// # }
    /// # let _ = run;
    /// ```
    pub async fn fetch(&self, data: &mut FlowData) {
        if data.is_processed() {
            return;
        }
        match data.get_or_add(Self::DATA_KEY, started_data) {
            Ok(cloud) if !cloud.has_fetched() => {}
            _ => return,
        }
        self.keep_unanswered_human_confidence(data);
        let outcome = match (&self.async_http, &self.http) {
            (Some(http), _) => self.fetch_through(data, Transport::Async(http.as_ref())),
            (None, Some(http)) => self.fetch_through(data, Transport::Blocking(http.as_ref())),
            (None, None) => return,
        }
        .await;
        let fetched = match outcome {
            Ok(()) => Fetched::Answered,
            Err(error) => Fetched::Failed(error),
        };
        if let Some(cloud) = data.get_mut_cloud() {
            cloud.set_fetched(fetched);
        }
    }

    /// The request of [`CloudRequestEngine::fetch`], after discovery.
    async fn fetch_through(&self, data: &mut FlowData, transport: Transport<'_>) -> Result<()> {
        let mut made = false;
        let discovered = match transport {
            Transport::Blocking(http) => self.discover(http, &mut made),
            Transport::Async(_) => self.discover_through(transport, &mut made).await,
        };
        if let Err(error) = discovered {
            self.keep_failed_discovery(data, made);
            return Err(error);
        }
        self.request(data, transport).await
    }

    /// The evidence a request is built from, being the flow data's own with
    /// each value of the web request that the service accepts and the evidence
    /// does not hold, where the accepted keys were not known when the engine
    /// was built. Called once discovery is complete.
    ///
    /// A web integration adds only the values the pipeline accepts at the
    /// time, so evidence built before the keys were known lacks, for example,
    /// the User-Agent. The whole web request is given with the evidence, so
    /// the values are taken from there once the keys are known. The flow
    /// data's evidence is left as it is, because an element of a parallel
    /// group must not add to it. A value already in the evidence is kept.
    ///
    /// Such an engine looks at every request until it is dropped, because
    /// nothing says when a request's evidence was built, and one can be built
    /// before the keys are known and processed after another request has
    /// fetched them. A value the evidence holds costs one lookup, and nothing
    /// is copied unless one is missing.
    fn request_evidence<'a>(&self, data: &'a FlowData) -> Cow<'a, Evidence> {
        let evidence = data.evidence();
        let request = evidence
            .http_request()
            .filter(|_| self.evidence_keys_deferred);
        let mut missing = request
            .into_iter()
            .flat_map(Evidence::entries)
            .filter(|entry| {
                !evidence.contains_key(entry.key()) && self.accepted().include(entry.key())
            })
            .peekable();
        if missing.peek().is_none() {
            return Cow::Borrowed(evidence);
        }
        Cow::Owned(
            Evidence::builder()
                .add_all(
                    evidence
                        .entries()
                        .chain(missing)
                        .map(|entry| (entry.key_as_given(), entry.value())),
                )
                .build(),
        )
    }

    /// Issue a page its id and transaction for a sealed Human Confidence
    /// result, keeping the transaction here. The page loads the client script
    /// from [`HumanConfidencePage::script_url`] and sends
    /// [`HumanConfidencePage::id`] back beside its sealed result, as
    /// [`HumanConfidenceTransactions`] sets out. `None` only where the platform gives
    /// no random bytes.
    pub fn human_confidence_page(&self) -> Option<HumanConfidencePage> {
        self.transactions.issue()
    }

    /// Set the Human Confidence fields of a flow data's json call, as
    /// [Redeeming through the JSON call](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/features/human-confidence.md#redeeming-through-the-json-call)
    /// sets out, and return the transaction the call redeems with, if any.
    ///
    /// The page id in [`PAGE_EVIDENCE`](crate::PAGE_EVIDENCE) is only for
    /// the engine, so it is never sent. Where the request carries a sealed
    /// result, evidence that strips to `transaction` or `challenge` is left
    /// out, and the transaction kept for the page is taken, whether or not it
    /// is used, so it is used once. The call then redeems only where the
    /// engine has a License Key and the page has a transaction kept: it sends
    /// that transaction as `transaction`, and names `derived.HumanConfidence`
    /// and `derived.HumanConfidenceSource` in the Requested Properties,
    /// added only to the call and never to the list the missing-property
    /// check compares. Otherwise the sealed result is left out of the call,
    /// nothing is redeemed, and the result says why.
    fn human_confidence_fields(
        &self,
        evidence: &Evidence,
        form: &mut Vec<(String, String)>,
        sealed: bool,
    ) -> SealedCall {
        if !sealed {
            leave_out_stray_sealed_result(evidence, form);
            return SealedCall::None;
        }
        leave_out_transactions(form);
        let transaction = evidence
            .get(transaction::PAGE_EVIDENCE)
            .and_then(|page| self.transactions.take(page));
        match (transaction, &self.license_key) {
            (Some(transaction), Some(_)) => {
                for property in human_confidence::PROPERTIES {
                    add_requested_property(form, property);
                }
                form.push((
                    human_confidence::TRANSACTION_FIELD.to_owned(),
                    transaction.clone(),
                ));
                SealedCall::Sent(transaction)
            }
            (_, license_key) => {
                form.retain(|(name, _)| {
                    !name.eq_ignore_ascii_case(human_confidence::SEALED_RESULT_FIELD)
                });
                SealedCall::NotSent(if license_key.is_none() {
                    human_confidence::NO_LICENSE_KEY
                } else {
                    human_confidence::NO_TRANSACTION
                })
            }
        }
    }

    /// Keep the Human Confidence Properties a request that carries a sealed
    /// result has before its call is made, so a call that is never made
    /// leaves them saying why. Nothing is kept where the flow data already
    /// holds them, as from [`CloudRequestEngine::fetch`]. A recovery period
    /// replaces them with its own message later, so a call left unmade here,
    /// as by an engine with only an asynchronous client whose fetch was not
    /// awaited, is a failed request.
    fn keep_unanswered_human_confidence(&self, data: &mut FlowData) {
        if human_confidence::sealed_result(data.evidence()).is_none() {
            return;
        }
        let message = self.unanswered_message(data, true);
        if let Some(cloud) = data.get_mut_cloud() {
            if cloud.human_confidence().is_none() {
                cloud.set_human_confidence(SealedHumanConfidence::not_redeemed(message));
            }
        }
    }

    /// Keep the Human Confidence Properties of a request that carries a
    /// sealed result whose discovery failed before its json call: the
    /// request failed where a discovery request was made, and no request
    /// made where the recovery gate held it back.
    fn keep_failed_discovery(&self, data: &mut FlowData, made: bool) {
        if human_confidence::sealed_result(data.evidence()).is_none() {
            return;
        }
        let message = self.unanswered_message(data, made);
        if let Some(cloud) = data.get_mut_cloud() {
            cloud.set_human_confidence(SealedHumanConfidence::not_redeemed(message));
        }
    }

    /// The message for a sealed result whose json call was not answered,
    /// the first case that applies: no License Key, no transaction kept for
    /// the page, then the request failed, or no request made where `failed`
    /// is false because a recovery period held it back.
    fn unanswered_message(&self, data: &FlowData, failed: bool) -> &'static str {
        let kept = data
            .evidence()
            .get(transaction::PAGE_EVIDENCE)
            .is_some_and(|page| self.transactions.holds(page));
        if self.license_key.is_none() {
            human_confidence::NO_LICENSE_KEY
        } else if !kept {
            human_confidence::NO_TRANSACTION
        } else if failed {
            human_confidence::REQUEST_FAILED
        } else {
            human_confidence::NO_REQUEST
        }
    }

    /// Build the url-encoded form body for a request from the part of its
    /// evidence that `from` names.
    ///
    /// The credentials lead the body, followed by the asked-for property list
    /// when there is one. Every evidence value [`is_sent`] lets through, apart
    /// from the keys in [`CONNECTION_EVIDENCE`] the service does not list, is
    /// written as [`passed_on_value`] gives it, with its prefix stripped, so
    /// `query.user-agent` becomes `user-agent`, apart from the reserved names.
    /// When two evidence values map to the same stripped key in any letter
    /// case, the one whose prefix ranks first is written, as
    /// [`request_precedence`] ranks them. A request names each field as the
    /// winning key spells it, and the body a stored response is found by names
    /// it in lowercase, because evidence keys ignore letter case. This realises
    /// the
    /// [processing rules](https://github.com/51Degrees/specifications/blob/4f84037bbbeaa2253681e3f3c0b913b42c244755/pipeline-specification/pipeline-elements/cloud-request-engine.md#processing).
    ///
    /// The property list travels in the form body rather than the query string,
    /// which the service also accepts, because a body has no practical length
    /// limit and a long list of property names would otherwise be at risk of one.
    fn build_content(
        &self,
        data: &FlowData,
        evidence: &Evidence,
        from: FormEvidence,
    ) -> Vec<(String, String)> {
        let mut form: Vec<(String, String)> = Vec::new();
        // The builder settled which credentials are present, so at least one
        // of these two writes a field.
        if let Some(resource_key) = &self.resource_key {
            form.push((
                constants::RESOURCE_PARAMETER.to_owned(),
                resource_key.clone(),
            ));
        }
        if let Some(license) = &self.license_key {
            form.push((constants::LICENSE_PARAMETER.to_owned(), license.clone()));
        }
        if !self.values.is_empty() {
            form.push((
                constants::VALUES_PARAMETER.to_owned(),
                self.values.join(","),
            ));
        }

        // The entries give each key in lowercase, which every match below
        // uses, and as first spelled, which names the field sent.
        let accepted = self.accepted();
        let used = data.evidence_key_filter();
        let mut entries: Vec<EvidenceEntry<'_>> = evidence
            .entries()
            .filter(|entry| is_sent(entry.key(), used))
            .filter(|entry| {
                !CONNECTION_EVIDENCE.contains(&entry.key()) || accepted.include(entry.key())
            })
            .filter(|entry| from == FormEvidence::All || accepted.has_name_of(entry.key()))
            .collect();

        // Sort so that lower-precedence evidence is written first and
        // higher-precedence evidence overwrites it.
        entries.sort_by(|left, right| {
            request_precedence(left.key())
                .cmp(&request_precedence(right.key()))
                .reverse()
        });

        // Strip prefixes and de-duplicate on the lowercase stripped key, keeping
        // the last (highest-precedence) writer's name and value.
        let mut stripped: Vec<(String, String, String)> = Vec::new();
        for entry in &entries {
            let key = entry.key();
            let Some(value) = passed_on_value(key, entry.value()) else {
                continue;
            };
            let field = strip_prefix(key);
            // The engine writes the credential and the property list itself, and
            // the service advertises `query.values` as accepted evidence, so
            // evidence of that name would put a second `values` field in the body
            // and leave which list applied to the request undecided. The engine's
            // own fields win, which also keeps the request in step with the list
            // the missing-property check compares against.
            if is_reserved_field(&field) {
                continue;
            }
            let name = match from {
                FormEvidence::All => strip_prefix(entry.key_as_given()),
                FormEvidence::Accepted => field.clone(),
            };
            if let Some(existing) = stripped.iter_mut().find(|(k, _, _)| k == &field) {
                // Query evidence is expected to replace what the request
                // carried, so only other clashes are logged, and only for the
                // body that is sent.
                if from == FormEvidence::All
                    && !key_prefix(key).eq_ignore_ascii_case(EvidencePrefix::Query.as_str())
                {
                    log_conflict(data, entry, &field, &entries);
                }
                existing.1 = name;
                existing.2 = value.to_owned();
            } else {
                stripped.push((field, name, value.to_owned()));
            }
        }
        form.extend(stripped.into_iter().map(|(_, name, value)| (name, value)));
        form
    }

    /// Compare the properties the caller asked for against the ones the response
    /// carried, returning a warning naming any that did not arrive.
    ///
    /// The cloud service leaves out a property the credential does not cover
    /// without saying so. Asked for on its own it answers `200` with a top-level
    /// `errors` list, which [`validate_response`](crate::validate_response)
    /// already raises, but asked for alongside a property the credential does
    /// cover it answers `200` carrying the covered one and nothing at all
    /// about the one it dropped. Silence is
    /// then the only symptom, so the engine looks for it rather than leaving a
    /// caller to work out why a property it asked for never appears. With a
    /// resource key and no license key, a listed property the credential does
    /// not cover comes back with no value and the reason that it is a paid
    /// feature, which counts as carried, so the warning then names only
    /// properties the service does not know.
    ///
    /// The comparison runs once per engine. Its outcome is decided by the
    /// credential and the asked-for list, both fixed when the engine was built,
    /// so repeating it learns nothing. Evidence does not change it either,
    /// because a property that the evidence cannot populate still comes back as
    /// a key with a null value and a reason beside it.
    fn missing_values_warning(&self, json: &str) -> Option<String> {
        if self.values.is_empty() || self.values_checked.swap(true, Ordering::Relaxed) {
            return None;
        }
        // The body reached here through validate_response, which parses it, so a
        // body that will not parse cannot arrive. Treat one as nothing to report
        // rather than disturbing a request that otherwise succeeded.
        let body: serde_json::Value = serde_json::from_str(json).ok()?;
        let missing: Vec<&str> = self
            .values
            .iter()
            .filter(|asked| !response_carries(&body, asked))
            .map(String::as_str)
            .collect();
        if missing.is_empty() {
            return None;
        }
        if self.resource_key.is_some() && self.license_key.is_none() {
            // A listed property no license grants comes back null with its
            // reason beside a resource key alone, so only an unknown name is
            // left out, as the cloud request engine specification says.
            return Some(format!(
                "the cloud service did not return {} of the {} properties this \
                 engine asked for: {}. With a resource key and no license key, a \
                 listed property no license grants comes back with no value and \
                 its reason, so a name left out is not a property the cloud \
                 service knows. Check the names, or drop them from the property \
                 list the engine was built with. Reported once per engine.",
                missing.len(),
                self.values.len(),
                missing.join(", ")
            ));
        }
        Some(format!(
            "the cloud service did not return {} of the {} properties this \
             engine asked for: {}. This is an entitlement matter rather than a \
             fault. The service answers 200 and says nothing when it leaves out \
             a property the credential does not cover, so the request itself \
             succeeded and the remaining properties are present. Check that the \
             credential covers the named properties, or drop them from the \
             property list the engine was built with. Reported once per engine.",
            missing.len(),
            self.values.len(),
            missing.join(", ")
        ))
    }

    /// Add a warning naming any asked-for property the response did not carry,
    /// so the difference travels with the response's own warnings.
    fn add_missing_values_warning(&self, parsed: &mut ParsedResponse) {
        if let Some(warning) = self.missing_values_warning(&parsed.json) {
            // Also written to stderr, because a consumer that never reads the
            // warnings would otherwise have no sign of it at all, and silence is
            // the very fault being reported. At most one line per engine.
            eprintln!("51Degrees cloud request engine: {warning}");
            parsed.warnings.push(warning);
        }
    }

    /// Log and record that a cloud engine did not process because this engine
    /// left no response, as .NET's cloud aspect engines do.
    ///
    /// Logs at info level naming `engine_name`, under `log_target`, and adds a
    /// flow error for `element_data_key` that neither fails processing nor is
    /// logged again. Pass `module_path!()` as `log_target`, so a log filter on
    /// the calling engine's crate shows the line, as .NET writes it through
    /// the engine's own logger. This engine records the failed request itself,
    /// so the record only says which engines had nothing to read.
    pub fn record_not_processed(
        data: &mut FlowData,
        engine_name: &str,
        element_data_key: &str,
        log_target: &str,
    ) {
        log::info!(
            target: log_target,
            "The '{engine_name}' did not process as the JSON response from the \
             CloudRequestEngine was null or empty. Please refer to errors generated by \
             the CloudRequestEngine in the logs as this indicates an error occurred there."
        );
        data.add_error(
            FlowError::with_should_throw(
                element_data_key,
                Error::Pipeline {
                    message: format!(
                        "The '{engine_name}' did not process because the JSON response from \
                         the CloudRequestEngine was null or empty. This indicates that the \
                         cloud request failed."
                    ),
                },
                false,
            ),
            false,
        );
    }
}

/// Log each warning the cloud service returned, on every response, as .NET
/// does. Called before the engine adds its own missing property warning,
/// which goes to standard error instead.
fn log_cloud_warnings(warnings: &[String]) {
    for warning in warnings {
        log::warn!("{warning}");
    }
}

/// The other spelling of [`constants::LICENSE_PARAMETER`], which the service
/// also reads as the licence key.
const LICENCE_SPELLING: &str = "licence";

/// The credential fields, whose values a log record masks.
const CREDENTIAL_FIELDS: [&str; 3] = [
    constants::RESOURCE_PARAMETER,
    constants::LICENSE_PARAMETER,
    LICENCE_SPELLING,
];

/// Which evidence a form body is built from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum FormEvidence {
    /// Every evidence value [`is_sent`] lets through, which is what a request
    /// sends.
    All,
    /// Only those whose name the service lists or starts `51D_`, with each
    /// name in lowercase, which is what a stored response is found by, as the
    /// [caching specification](https://github.com/51Degrees/specifications/blob/d72eb074feb014a22e67d19802e1158a27658664/pipeline-specification/features/caching.md#generation-of-keys)
    /// asks.
    Accepted,
}

/// What a flow data's json call does with a sealed result.
enum SealedCall {
    /// The request carries no sealed result.
    None,
    /// The sealed result is not sent, for the reason given.
    NotSent(&'static str),
    /// The sealed result is sent, with this transaction.
    Sent(String),
}

/// The fields a transaction is sent under, `transaction` and its older name
/// `challenge`, which evidence may not add beside the one the engine keeps.
const TRANSACTION_FIELDS: [&str; 2] = [human_confidence::TRANSACTION_FIELD, "challenge"];

/// Leave every field that strips to `transaction` or `challenge` out of a
/// call.
fn leave_out_transactions(form: &mut Vec<(String, String)>) {
    form.retain(|(name, _)| {
        !TRANSACTION_FIELDS
            .iter()
            .any(|field| name.eq_ignore_ascii_case(field))
    });
}

/// Whether an evidence key is the sealed Human Confidence result or its page
/// id, in any letter case, which the engine reads itself.
fn is_redeem_key(key: &str) -> bool {
    key.eq_ignore_ascii_case(human_confidence::SEALED_RESULT_EVIDENCE)
        || key.eq_ignore_ascii_case(transaction::PAGE_EVIDENCE)
}

/// Whether `key` is a Human Confidence field other than the engine's own.
fn is_other_result(key: &str) -> bool {
    key != human_confidence::SEALED_RESULT_EVIDENCE
        && is_named(key, &[human_confidence::SEALED_RESULT_FIELD])
}

/// Only a `query.humanconfidence` that is not blank, as
/// [`human_confidence::is_blank`] decides, is a sealed result. A value that
/// reaches the call as `humanconfidence` from any other evidence, being a
/// header, a cookie, `server.` or no prefix, is left out, and so are the
/// request's own `transaction` and `challenge`, so the remote server is
/// never asked to redeem with a transaction the request chose. That holds
/// whether or not the call carries the evidence the value is under. A blank
/// one is left out too, and changes nothing else.
fn leave_out_stray_sealed_result(evidence: &Evidence, form: &mut Vec<(String, String)>) {
    let stray = evidence
        .entries()
        .any(|entry| is_other_result(entry.key()) && !human_confidence::is_blank(entry.value()));
    form.retain(|(name, _)| !name.eq_ignore_ascii_case(human_confidence::SEALED_RESULT_FIELD));
    if stray {
        leave_out_transactions(form);
    }
}

/// Add `property` to the call's Requested Properties where they don't name
/// it in any letter case, writing a `values` field where there is none.
fn add_requested_property(form: &mut Vec<(String, String)>, property: &str) {
    match form
        .iter_mut()
        .find(|(name, _)| name == constants::VALUES_PARAMETER)
    {
        Some((_, values)) => {
            if !values
                .split(',')
                .any(|name| name.trim().eq_ignore_ascii_case(property))
            {
                values.push(',');
                values.push_str(property);
            }
        }
        None => form.push((constants::VALUES_PARAMETER.to_owned(), property.to_owned())),
    }
}

/// Whether a field is a reserved name, being the credentials in either
/// spelling of the licence key and the property list, in any letter case.
/// The engine writes these itself, so evidence of the same name is left out
/// of the body rather than adding a second field the service could read.
fn is_reserved_field(field: &str) -> bool {
    CREDENTIAL_FIELDS
        .iter()
        .chain([constants::VALUES_PARAMETER].iter())
        .any(|name| field.eq_ignore_ascii_case(name))
}

/// The evidence fields whose value makes a request one of its own, being the
/// session id and sequence of a page's back and forth, and the JA4 and
/// HTTP/2 settings a server supplies for its visitor. The service's answer
/// depends on them, the session id and sequence above all, which the
/// service lists among no evidence keys, so a stored answer would stand in
/// for an iteration that never reached it.
const PER_REQUEST_FIELDS: [&str; 4] = ["session-id", "sequence", "ja4", "h2"];

/// Whether a request's evidence carries any of [`PER_REQUEST_FIELDS`], under
/// any prefix and in any letter case. Every key in the evidence counts, also
/// one the request leaves out, as the
/// [caching specification](https://github.com/51Degrees/specifications/blob/4f84037bbbeaa2253681e3f3c0b913b42c244755/pipeline-specification/features/caching.md)
/// says.
fn carries_per_request_evidence(evidence: &Evidence) -> bool {
    evidence.entries().any(|entry| {
        let field = strip_prefix(entry.key());
        PER_REQUEST_FIELDS
            .iter()
            .any(|name| field.eq_ignore_ascii_case(name))
    })
}

/// The start of the name a page's scripts send their answers under, such as
/// the browser tests' answers, in lowercase. The rest of the name can change
/// with each script, so the service cannot list it among its evidence keys.
const ANSWER_PREFIX: &str = "51d_";

/// Whether an evidence key is a page script's answer, being a query or
/// cookie value whose name starts with `51D_`, in any letter case. The
/// service reads such answers under either prefix.
fn is_answer_key(key: &str) -> bool {
    let Some((prefix, name)) = key.split_once('.') else {
        return false;
    };
    (prefix.eq_ignore_ascii_case("query") || prefix.eq_ignore_ascii_case("cookie"))
        && name.len() >= ANSWER_PREFIX.len()
        && name.is_char_boundary(ANSWER_PREFIX.len())
        && name[..ANSWER_PREFIX.len()].eq_ignore_ascii_case(ANSWER_PREFIX)
}

/// The evidence the engine accepts: the keys of the service's list that
/// [`can_be_sent`] includes, once known, and every page script's answer (see
/// [`is_answer_key`]).
///
/// A web integration adds to the evidence only the keys the pipeline
/// accepts. The browser tests send their answers under a `51D_` name that
/// changes with each script, so on the server route, where a publisher's
/// server passes the answers on from its own JSON endpoint, they would never
/// reach the service if the engine took only the listed keys.
struct AcceptedEvidence {
    /// What comes of the service's list, once known.
    known: OnceLock<ListedEvidence>,
    /// The listed keys until they are known, being none.
    none: EvidenceKeyFilterWhitelist,
}

/// What [`AcceptedEvidence`] keeps of the service's list.
struct ListedEvidence {
    /// The keys the service lists that the engine accepts.
    keys: EvidenceKeyFilterWhitelist,
    /// The names in the service's list.
    names: HashSet<String>,
}

impl AcceptedEvidence {
    fn new(listed: OnceLock<EvidenceKeyFilterWhitelist>) -> Self {
        let accepted = Self {
            known: OnceLock::new(),
            none: EvidenceKeyFilterWhitelist::new(Vec::<String>::new()),
        };
        if let Some(listed) = listed.into_inner() {
            accepted.set(listed);
        }
        accepted
    }

    /// The keys the service lists that the engine accepts, once known.
    fn get(&self) -> Option<&EvidenceKeyFilterWhitelist> {
        self.known.get().map(|known| &known.keys)
    }

    /// Keeps the keys the service lists, unless they are already known.
    fn set(&self, listed: EvidenceKeyFilterWhitelist) {
        self.known.get_or_init(|| ListedEvidence {
            keys: EvidenceKeyFilterWhitelist::with_orders(
                listed
                    .whitelist()
                    .filter(|(key, _)| can_be_sent(key) || is_redeem_key(key)),
            ),
            names: listed
                .whitelist()
                .map(|(key, _)| strip_prefix(key))
                .collect(),
        });
    }

    fn listed(&self) -> &EvidenceKeyFilterWhitelist {
        self.get().unwrap_or(&self.none)
    }

    /// Whether the name of a lowercase evidence key, without its prefix, is
    /// the name of a listed key or starts `51D_`.
    fn has_name_of(&self, key: &str) -> bool {
        let name = strip_prefix(key);
        name.starts_with(ANSWER_PREFIX)
            || self
                .known
                .get()
                .is_some_and(|known| known.names.contains(&name))
    }
}

impl EvidenceKeyFilter for AcceptedEvidence {
    fn include(&self, key: &str) -> bool {
        self.listed().include(key) || is_answer_key(key) || is_redeem_key(key)
    }

    fn order(&self, key: &str) -> Option<i32> {
        self.listed()
            .order(key)
            .or_else(|| (is_answer_key(key) || is_redeem_key(key)).then_some(0))
    }

    /// The listed keys alone, because the answers have no list of names.
    fn named_keys(&self) -> Option<Vec<String>> {
        self.listed().named_keys()
    }

    fn unlisted_vary_keys(&self) -> Vec<String> {
        vec!["header.cookie".to_owned()]
    }
}

/// Whether an evidence key is the web request key, in any letter case. The
/// web request a web integration gives is not one of the evidence's text
/// values, but a text value under its key is left out too, because the key
/// names the whole request rather than a value to send.
fn is_web_request_key(key: &str) -> bool {
    key.eq_ignore_ascii_case(EVIDENCE_HTTP_REQUEST_KEY)
}

/// The evidence a request leaves out, matched as the whole key or after a
/// `.`.
const NEVER_SENT: [&str; 4] = [
    "header.cookie",
    "request-query",
    "request-path",
    "humanconfidencepage",
];

/// A header a request leaves out, matched as the whole key. The
/// `request-method` sent is `server.request-method`.
const REQUEST_METHOD_HEADER: &str = "header.request-method";

/// Evidence of how the request reached this server, which a request to the
/// service leaves out unless the service lists the key. Matched as the whole
/// key.
const CONNECTION_EVIDENCE: [&str; 4] = [
    "server.request-scheme",
    "header.forwarded",
    "header.x-origin-proto",
    "header.x-forwarded-proto",
];

/// The evidence a request leaves out unless an element in the pipeline
/// accepts that exact key, matched as the whole key or after a `.`. The
/// service needs it to create a 51Did from a hashed email.
const SENT_IF_ACCEPTED: [&str; 2] = ["id.email", "id.salt"];

/// Whether a lowercase evidence key is one of `names`, as the whole key or
/// after a `.`.
fn is_named(key: &str, names: &[&str]) -> bool {
    names.iter().any(|name| {
        key.strip_suffix(name)
            .is_some_and(|rest| rest.is_empty() || rest.ends_with(EVIDENCE_SEPARATOR))
    })
}

/// Whether a request carries the evidence under `key`, in a pipeline whose
/// elements accept the keys `used` includes, by the
/// [rules the specification gives for the request](https://github.com/51Degrees/specifications/blob/4f84037bbbeaa2253681e3f3c0b913b42c244755/pipeline-specification/pipeline-elements/cloud-request-engine.md#processing).
///
/// The keys those rules name are in the constants and the functions used
/// here. [`CONNECTION_EVIDENCE`] and the reserved fields are settled where the
/// content of the request is built.
/// [`CloudRequestEngine::human_confidence_fields`] settles the sealed Human
/// Confidence result. Usage sharing has rules of its own, and uses
/// [`passed_on_value`] too. Keys are compared without regard to case.
fn is_sent(key: &str, used: &dyn EvidenceKeyFilter) -> bool {
    let key = key.to_lowercase();
    if is_web_request_key(&key)
        || key == REQUEST_METHOD_HEADER
        || EVIDENCE_NEVER_PASSED_ON.contains(&key.as_str())
        || passed_on_value(&key, "").is_none()
        || is_named(&key, &NEVER_SENT)
        || is_other_result(&key)
    {
        return false;
    }
    if is_named(&key, &SENT_IF_ACCEPTED) && !used.include(&key) {
        return false;
    }
    match key.split_once(EVIDENCE_SEPARATOR) {
        Some((EVIDENCE_COOKIE_PREFIX, _)) => is_answer_key(&key),
        Some((EVIDENCE_QUERY_PREFIX, _)) => {
            is_answer_key(&key) || is_redeem_key(&key) || used.include(&key)
        }
        _ => true,
    }
}

/// An evidence key filter that has no list.
struct EveryKey;

impl EvidenceKeyFilter for EveryKey {
    fn include(&self, _: &str) -> bool {
        true
    }
}

/// Whether a request can carry the evidence under `key`, by the rules of
/// [`is_sent`] and [`is_reserved_field`].
fn can_be_sent(key: &str) -> bool {
    is_sent(key, &EveryKey) && !is_reserved_field(&strip_prefix(key))
}

/// Whether the cloud response carries the property that `asked` names.
///
/// A name is `product.property`, matching the response's shape of one object per
/// product. The service lowercases both parts in its answer whatever case the
/// caller wrote, so the comparison ignores case. A property that is present but
/// null counts as carried, because the service returns a `<property>nullreason`
/// beside it saying why, which is an answer rather than a silent omission.
fn response_carries(body: &serde_json::Value, asked: &str) -> bool {
    let Some(products) = body.as_object() else {
        return false;
    };
    match asked.split_once('.') {
        Some((product, property)) => products
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(product))
            .and_then(|(_, value)| value.as_object())
            .is_some_and(|properties| {
                properties
                    .keys()
                    .any(|name| name.eq_ignore_ascii_case(property))
            }),
        // A name with no product part is not something the service can look up
        // either, so the response will not carry it and reporting it is right.
        None => products.keys().any(|name| name.eq_ignore_ascii_case(asked)),
    }
}

/// Whether a response body carries 51Did values, being a top-level member
/// named [`constants::IDENTIFIER_MEMBER`] in any case.
///
/// Such a body answers the one request it was made for, so it is never stored
/// in the response cache or served from it. A body that is not a JSON object
/// cannot be checked, so it counts as carrying them.
fn carries_identifier(json: &str) -> bool {
    match serde_json::from_str::<HashMap<String, IgnoredAny>>(json) {
        Ok(members) => members
            .keys()
            .any(|name| name.eq_ignore_ascii_case(constants::IDENTIFIER_MEMBER)),
        Err(_) => true,
    }
}

/// Whether a response body was made for one visitor and so is never stored in
/// the response cache or served from it: one that carries 51Did values (see
/// [`carries_identifier`]), one that carries the browser tests (see
/// [`carries_browser_tests`]), or one that carries a sealed Human Confidence
/// result. The scripts of the browser tests hold a run issued for this
/// request alone. A body that is not a JSON object cannot be checked and is
/// treated as made for one visitor. `accessible` is the request engine's
/// accessible Properties, or `None` if they have not been read yet.
fn made_for_one_visitor(json: &str, accessible: Option<&LicensedProducts>) -> bool {
    if carries_identifier(json) {
        return true;
    }
    let Ok(serde_json::Value::Object(root)) = serde_json::from_str::<serde_json::Value>(json)
    else {
        return true;
    };
    let section = |name: &str| match member(&root, name) {
        Some(serde_json::Value::Object(object)) => Some(object),
        _ => None,
    };
    let browser_tests = section(BROWSER_TESTS_SECTION)
        .is_some_and(|tests| carries_browser_tests(&root, tests, accessible));
    let sealed = root
        .values()
        .filter_map(serde_json::Value::as_object)
        .flatten()
        .filter(|(name, _)| name.eq_ignore_ascii_case(HUMAN_CONFIDENCE_PROPERTY))
        .any(|(_, value)| value.as_str().is_some_and(is_sealed_human_confidence));
    browser_tests || sealed
}

/// Finds the member `name` of a JSON object, in any letter case.
fn member<'a>(
    object: &'a serde_json::Map<String, serde_json::Value>,
    name: &str,
) -> Option<&'a serde_json::Value> {
    object
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value)
}

/// True if `tests`, the `browserderived` member of a response, holds a
/// JavaScript Property that is not empty. The
/// [caching rule](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/features/caching.md)
/// says how to tell one. A Property is JavaScript if the response's
/// `javascriptProperties` lists it as `browserderived.` and its name, or if
/// `accessible` gives it the JavaScript type. Both checks ignore letter
/// case. If `accessible` has no type for it and the response has no
/// `javascriptProperties`, any Property that is not empty counts. Null
/// reason entries are not Properties.
fn carries_browser_tests(
    root: &serde_json::Map<String, serde_json::Value>,
    tests: &serde_json::Map<String, serde_json::Value>,
    accessible: Option<&LicensedProducts>,
) -> bool {
    let listed: Option<Vec<&str>> = member(root, JAVASCRIPT_PROPERTIES_MEMBER)
        .and_then(serde_json::Value::as_array)
        .map(|paths| paths.iter().filter_map(serde_json::Value::as_str).collect());
    let typed: &[crate::CloudPropertyMetaData] = accessible
        .and_then(|products| {
            products
                .products
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(BROWSER_TESTS_SECTION))
        })
        .map(|(_, product)| product.properties.as_slice())
        .unwrap_or_default();
    tests
        .iter()
        .filter(|(name, value)| !crate::aspect::is_reason_entry(name) && is_not_empty(value))
        .any(|(name, _)| {
            let path = format!("{BROWSER_TESTS_SECTION}.{name}");
            let type_of = typed
                .iter()
                .find(|property| property.name.eq_ignore_ascii_case(name))
                .map(|property| property.value_type.as_str())
                .filter(|value_type| !value_type.is_empty());
            listed
                .iter()
                .flatten()
                .any(|listed| listed.eq_ignore_ascii_case(&path))
                || type_of.is_some_and(|value_type| {
                    value_type.eq_ignore_ascii_case(crate::browser_derived::JAVASCRIPT_TYPE)
                })
                || (type_of.is_none() && listed.is_none())
        })
}

/// True if a response value is neither null nor empty text.
fn is_not_empty(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Null => false,
        serde_json::Value::String(text) => !text.is_empty(),
        _ => true,
    }
}

/// Whether a response's HumanConfidence is a sealed result, being text that
/// is not blank and is none of the Values `High`, `Medium` and `Low`, in any
/// letter case. The route a call takes decides whether the service seals the
/// Value, so HumanConfidenceSource, `Passive` or `Active` either way, says
/// nothing about it.
fn is_sealed_human_confidence(value: &str) -> bool {
    use human_confidence::HumanConfidence;
    !human_confidence::is_blank(value)
        && ![
            HumanConfidence::High,
            HumanConfidence::Medium,
            HumanConfidence::Low,
        ]
        .iter()
        .any(|known| value.eq_ignore_ascii_case(known.as_str()))
}

/// Name of the response member with the browser tests.
const BROWSER_TESTS_SECTION: &str = "browserderived";

/// Name of the response member listing the JavaScript Properties. Each
/// entry is the element and the Property name joined by a dot.
const JAVASCRIPT_PROPERTIES_MEMBER: &str = "javascriptProperties";

/// The response's Human Confidence property, which holds the Value, or the
/// sealed result where the service sealed it.
const HUMAN_CONFIDENCE_PROPERTY: &str = "humanconfidence";

/// The base endpoint from `_51DEGREES_CLOUD_ENDPOINT`, whatever it is set
/// to, an empty value included.
fn endpoint_from_environment() -> Option<String> {
    std::env::var(constants::CLOUD_ENDPOINT_VARIABLE).ok()
}

/// Validate that a resolved endpoint is a well-formed absolute http(s) URL.
///
/// The base endpoint can come from the builder's `endpoint`/`*_endpoint` setters,
/// the environment (`_51DEGREES_CLOUD_ENDPOINT`), or the default, so a value with
/// no scheme, an empty host, or stray whitespace is caught here rather than
/// producing a malformed request URL later. This checks the format only: it
/// cannot know a deployment-specific path (such as `/api/v4`) is missing, since a
/// self-hosted cloud may serve the endpoints at a different path.
fn validate_endpoint_url(url: &str, what: &str) -> Result<()> {
    let after_scheme = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"));
    // A host is present when there is something after the scheme that does not
    // immediately start the path, so `https://` and `http:///path` are rejected.
    let has_host = matches!(after_scheme, Some(rest) if !rest.is_empty() && !rest.starts_with('/'));
    if has_host {
        Ok(())
    } else {
        Err(Error::configuration(format!(
            "the {what} '{url}' is not a valid absolute URL; it must begin with \
             http:// or https:// and include a host, for example \
             'https://cloud.51degrees.com/api/v4/'"
        )))
    }
}

/// Build a stable cache key from a request's url-encoded form.
///
/// The form holds the credential, the asked-for property list when there is one,
/// and the stripped evidence fields. The pairs are sorted so the key is
/// independent of evidence insertion order. Each name and each value is then
/// written after its length in bytes, so no value can be read as the end of its
/// own pair and the start of another, whatever characters it holds. Two requests
/// therefore share a key only when their credential, property list and evidence
/// are the same. Including the credential and the property list means a cache
/// shared between engines never returns one engine's response for another's
/// request, which matters because two engines asking for different properties
/// get different answers to the same evidence.
fn cache_key(form: &[(String, String)]) -> String {
    let mut pairs: Vec<&(String, String)> = form.iter().collect();
    pairs.sort();
    let mut key = String::new();
    for (name, value) in pairs {
        for part in [name, value] {
            key.push_str(&part.len().to_string());
            key.push(':');
            key.push_str(part);
        }
    }
    key
}

/// Strip a known evidence prefix from a key, leaving the field name. A key with
/// no recognized `prefix.field` separator is returned unchanged.
fn strip_prefix(key: &str) -> String {
    match key.split_once('.') {
        Some((prefix, field)) if EvidencePrefix::parse(prefix).is_some() => field.to_owned(),
        // An unknown prefix is still split off, taking the part after the first
        // separator as the suffix.
        Some((_, field)) => field.to_owned(),
        None => key.to_owned(),
    }
}

/// The prefix of an evidence key, being the part before its first separator,
/// or the whole key when it has none, as .NET takes it.
fn key_prefix(key: &str) -> &str {
    key.split_once('.').map_or(key, |(prefix, _)| prefix)
}

/// The rank of every prefix after the six the Evidence specification names.
const OTHER_PREFIX_RANK: u32 = 6;

/// The precedence of an evidence key in a request, lowest first. Prefixes rank
/// query, header, cookie, server, fiftyone and location, as the
/// [Evidence specification](https://github.com/51Degrees/specifications/blob/d72eb074feb014a22e67d19802e1158a27658664/pipeline-specification/features/evidence.md#overview)
/// lists them, then any other prefix alphabetically, then the whole key. The
/// evidence gives its keys in lowercase, so the order ignores letter case.
fn request_precedence(key: &str) -> (u32, &str, &str) {
    let prefix = key_prefix(key);
    let rank = EvidencePrefix::parse(prefix).map_or(OTHER_PREFIX_RANK, |known| known.precedence());
    (rank, prefix, key)
}

/// Log a warning that `entry` replaces evidence sent under the same `field`,
/// naming every other entry whose key ends with that field, as .NET does.
/// Each key is written as it was first spelled, with no value, and as
/// [`FlowData::error_log_text`] gives it.
fn log_conflict(
    data: &FlowData,
    entry: &EvidenceEntry<'_>,
    field: &str,
    entries: &[EvidenceEntry<'_>],
) {
    let shown = |entry: &EvidenceEntry<'_>| data.error_log_text(&entry.key_as_given());
    let conflicts: Vec<String> = entries
        .iter()
        .filter(|other| other.key() != entry.key() && other.key().ends_with(field))
        .map(shown)
        .collect();
    log::warn!(
        "'{}' evidence conflicts with '{}'",
        shown(entry),
        conflicts.join("', '")
    );
}

/// An evidence value as a log record shows it, decided by the field the
/// entry's own key strips to. A licence key in either spelling, a sealed
/// Human Confidence result, its page id, and a transaction or challenge are
/// left out whole, because no part of any of them may be logged. A resource
/// key is masked to its last 4 characters.
pub(crate) fn shown_value<'a>(key: &str, value: &'a str) -> Cow<'a, str> {
    let field = strip_prefix(key);
    let is = |names: &[&str]| names.iter().any(|name| field.eq_ignore_ascii_case(name));
    if is(&HIDDEN_IN_LOGS) || is(&TRANSACTION_FIELDS) {
        Cow::Borrowed(HIDDEN)
    } else if is(&CREDENTIAL_FIELDS) {
        Cow::Owned(mask(value))
    } else {
        Cow::Borrowed(value)
    }
}

/// The evidence fields whose values a log record leaves out whole, beside
/// [`TRANSACTION_FIELDS`].
const HIDDEN_IN_LOGS: [&str; 4] = [
    constants::LICENSE_PARAMETER,
    LICENCE_SPELLING,
    human_confidence::SEALED_RESULT_FIELD,
    "humanconfidencepage",
];

impl FlowElement for CloudRequestEngine {
    fn process(&self, data: &mut FlowData) -> Result<()> {
        // Record that the engine started before making the request, so a
        // consumer can tell the engine ran even if the request then fails.
        let cloud = data.get_or_add(Self::DATA_KEY, started_data)?;

        // A request made by fetch stands in for this one.
        match cloud.take_fetched() {
            Some(Fetched::Answered) => return Ok(()),
            Some(Fetched::Failed(error)) => return Err(error),
            None => {}
        }
        self.keep_unanswered_human_confidence(data);
        let Some(http) = &self.http else {
            return Err(Error::configuration(NOT_FETCHED));
        };

        // Discovery normally completed at build time. After a transient
        // failure then, it is retried here and the request fails until it
        // succeeds.
        let mut made = false;
        if let Err(error) = self.discover(http.as_ref(), &mut made) {
            self.keep_failed_discovery(data, made);
            return Err(error);
        }
        run_blocking(self.request(data, Transport::Blocking(http.as_ref())))
    }

    fn data_key(&self) -> &str {
        constants::ELEMENT_DATA_KEY
    }

    fn evidence_key_filter(&self) -> &dyn EvidenceKeyFilter {
        self.accepted()
    }

    fn is_evidence_key_filter_complete(&self) -> bool {
        self.evidence_filter.get().is_some()
    }

    fn properties(&self) -> &[PropertyMetaData] {
        &self.properties
    }

    /// The text without the License Key, any sealed result, or transaction in
    /// the evidence, or the transaction kept for its page, whether or not they
    /// are sent. Those of every cloud request engine in the pipeline are left
    /// out together, so the order of the engines changes nothing.
    ///
    /// The places of a License Key are found first, and a match of another
    /// value that overlaps one is left out of the search.
    fn error_log_text(&self, text: String, data: &FlowData) -> String {
        self.request_secrets(data).clean_again(&text)
    }

    /// Gives the engine back, so another cloud request engine in the pipeline
    /// can read what it leaves out of a text.
    fn into_any(self: Arc<Self>) -> Option<Arc<dyn Any + Send + Sync>> {
        Some(self)
    }
}

/// The cloud request engines in the pipeline processing `data`.
fn request_engines(data: &FlowData) -> impl Iterator<Item = Arc<CloudRequestEngine>> + '_ {
    data.pipeline()
        .flow_elements()
        .iter()
        .filter_map(|element| Arc::clone(element).into_any()?.downcast().ok())
}

/// The evidence of `data` as it is and, where an element has added to it, as
/// it was supplied.
fn evidence_of(data: &FlowData) -> impl Iterator<Item = &Evidence> {
    let (now, supplied) = (data.evidence(), data.supplied_evidence());
    let supplied = (!std::ptr::eq(now, supplied)).then_some(supplied);
    std::iter::once(now).chain(supplied)
}

/// Each sealed result and transaction in `evidence`, under any prefix.
fn sealed_values(evidence: &Evidence) -> impl Iterator<Item = String> + '_ {
    evidence
        .entries()
        .filter(|entry| {
            let field = strip_prefix(entry.key());
            std::iter::once(human_confidence::SEALED_RESULT_FIELD)
                .chain(TRANSACTION_FIELDS)
                .any(|name| field.eq_ignore_ascii_case(name))
        })
        .map(|entry| entry.value().to_owned())
}

/// The fields of evidence that hold a License Key.
const LICENSE_KEY_FIELDS: [&str; 4] = ["license-key", "licence-key", "license", "licence"];

/// How many License Keys that came with a request are left out.
const MAX_REQUEST_LICENSE_KEYS: usize = 20;

/// What to leave out for each License Key in the evidence of `data`, being
/// those that came with the request where `sent`, and otherwise those your
/// code gave.
fn license_keys_in(data: &FlowData, sent: bool) -> impl Iterator<Item = String> + '_ {
    evidence_of(data).flat_map(move |evidence| license_keys_of(evidence, sent))
}

/// What to leave out for each License Key in `evidence`, being those that came
/// with the request, in its query, headers or cookies, where `sent`, and
/// otherwise those your code gave.
fn license_keys_of(evidence: &Evidence, sent: bool) -> impl Iterator<Item = String> + '_ {
    evidence
        .entries()
        .filter(move |entry| {
            let field = strip_prefix(entry.key());
            let from_request = matches!(
                EvidencePrefix::parse(key_prefix(entry.key())),
                Some(EvidencePrefix::Query | EvidencePrefix::Header | EvidencePrefix::Cookie)
            );
            from_request == sent
                && !human_confidence::is_blank(entry.value())
                && LICENSE_KEY_FIELDS
                    .iter()
                    .any(|name| field.eq_ignore_ascii_case(name))
        })
        .flat_map(|entry| license_keys(entry.value()))
}

/// What to leave out for each License Key your code gave as evidence.
fn given_license_keys(data: &FlowData) -> impl Iterator<Item = String> + '_ {
    license_keys_in(data, false)
}

/// What to leave out of an error, a warning and the log for the License Keys
/// that came with the request.
fn sent_license_keys(data: &FlowData) -> impl Iterator<Item = String> + '_ {
    license_keys_in(data, true).take(MAX_REQUEST_LICENSE_KEYS)
}

/// The text of a log entry without any sealed result, transaction or License
/// Key in the evidence, for an element in a pipeline with no cloud request
/// engine.
pub(crate) fn sealed_error_log_text(text: &str, data: &FlowData) -> String {
    let mut secrets = Secrets {
        hidden: evidence_of(data).flat_map(sealed_values).collect(),
        ..Secrets::default()
    };
    secrets.license_keys.extend(given_license_keys(data));
    secrets.hidden.extend(sent_license_keys(data));
    secrets.clean(text)
}

impl CloudRequestEngine {
    /// What a log entry about the request leaves out, being what
    /// [`Self::request_values`] gives and the License Keys in the evidence.
    fn request_secrets(&self, data: &FlowData) -> Secrets {
        let mut secrets = self.request_values(data);
        secrets.license_keys.extend(given_license_keys(data));
        secrets.hidden.extend(sent_license_keys(data));
        secrets
    }

    /// What every engine in the pipeline gives, and the sealed results and
    /// transactions in the evidence.
    fn request_values(&self, data: &FlowData) -> Secrets {
        let mut secrets = self.secrets_for(data);
        for engine in request_engines(data) {
            if !std::ptr::eq(Arc::as_ptr(&engine), self) {
                secrets.add(engine.secrets_for(data));
            }
        }
        for evidence in evidence_of(data) {
            secrets.hidden.extend(sealed_values(evidence));
        }
        secrets
    }

    /// The response `json` with what [`Self::request_values`] gives, the
    /// License Keys your code gave as evidence, and each of `sent`, left out of
    /// its null reasons.
    fn reasons_for(&self, json: String, data: &FlowData, sent: &[String]) -> String {
        let secrets = self.request_values(data);
        let given: Vec<String> = given_license_keys(data).collect();
        let values = [&secrets.license_keys, &given, &secrets.hidden, sent].concat();
        leave_out_of_reasons(json, &values)
    }

    /// The credentials the engine holds and the transaction it gave the page
    /// that `data` names.
    fn secrets_for(&self, data: &FlowData) -> Secrets {
        let mut secrets = self.secrets.clone();
        secrets
            .hidden
            .extend(evidence_of(data).filter_map(|evidence| {
                self.transactions
                    .issued(evidence.get(transaction::PAGE_EVIDENCE)?)
            }));
        secrets
    }

    /// The request for a flow data whose discovery is complete, through
    /// either client. Serves a stored response when the response cache holds
    /// one, and otherwise sends the request and stores the answer in the flow
    /// data.
    async fn request(&self, data: &mut FlowData, transport: Transport<'_>) -> Result<()> {
        let evidence = self.request_evidence(data);
        // What the web request's values add to what is left out of texts.
        let taken = match &evidence {
            Cow::Owned(evidence) => Secrets {
                license_keys: license_keys_of(evidence, true)
                    .take(MAX_REQUEST_LICENSE_KEYS)
                    .collect(),
                hidden: sealed_values(evidence).collect(),
                masked: Vec::new(),
            },
            Cow::Borrowed(_) => Secrets::default(),
        };

        // A request that carries a sealed Human Confidence result redeems it,
        // and the answer is for that request alone, so it is neither served
        // from nor stored in the cache.
        let sealed = human_confidence::sealed_result(&evidence).map(str::to_owned);

        // When a response cache is configured, key on this request's evidence,
        // as FormEvidence::Accepted says, with any value taken from the web
        // request, and serve a stored response without calling the cloud. The
        // lookup runs before the recovery gate, so a cache hit also avoids
        // being blocked during a recovery period. A short-lived host supplies
        // its own cache so hits survive across cold starts. A stored body
        // carrying 51Did values, which a store shared with other writers can
        // hold, was made for another request, so it is not served and the cloud
        // is asked instead.
        // A request that is one iteration of a page's back and forth, or that
        // carries a visitor's transport values, is answered for that session
        // and visitor alone, so the cache neither serves nor stores it. The same
        // goes for one with a sealed result or a transaction.
        let cache_key = self
            .response_cache
            .as_ref()
            .filter(|_| {
                !carries_per_request_evidence(&evidence)
                    && self
                        .request_values(data)
                        .hidden
                        .iter()
                        .chain(&taken.hidden)
                        .all(|value| human_confidence::is_blank(value))
            })
            .map(|_| {
                // A stray sealed result and the page id are not sent, so they
                // are not part of the request a stored response is found by
                // either.
                let mut accepted = self.build_content(data, &evidence, FormEvidence::Accepted);
                leave_out_stray_sealed_result(&evidence, &mut accepted);
                cache_key(&accepted)
            });
        if let (Some(cache), Some(key)) = (&self.response_cache, &cache_key) {
            if let Some(body) = cache
                .get(key)
                .filter(|body| !made_for_one_visitor(body, self.public_properties().ok()))
            {
                // The body validated when it was stored, so re-validating it
                // reproduces the same JSON and warnings a live response would,
                // without a network call.
                let cached = crate::http::CloudHttpResponse {
                    status: 200,
                    body,
                    retry_after: None,
                };
                let mut secrets = self.secrets.clone();
                secrets.license_keys.extend(given_license_keys(data));
                if let Ok(mut parsed) =
                    validate_hiding(&cached, &self.endpoints.data, true, &secrets)
                {
                    // A cached body is as good a sample as a live one for the
                    // asked-for property check, and on a short-lived host the
                    // first response after a cold start may well be this one.
                    // A live response logs its warnings as it is validated, so
                    // a cached one is logged here to match.
                    parsed.json = self.reasons_for(parsed.json, data, &[]);
                    parsed.json = hide_in_response(parsed.json, &self.secrets.license_keys);
                    log_cloud_warnings(&parsed.warnings);
                    self.add_missing_values_warning(&mut parsed);
                    if let Some(cloud) = data.get_mut_cloud() {
                        cloud.set_cache_hit();
                        cloud.set_json_response(parsed.json);
                        if !parsed.warnings.is_empty() {
                            cloud.set_warnings(parsed.warnings);
                        }
                    }
                    return Ok(());
                }
            }
        }

        // The request sends evidence the service does not list too, because
        // what the service uses changes over time.
        let mut form = self.build_content(data, &evidence, FormEvidence::All);
        let call = self.human_confidence_fields(&evidence, &mut form, sealed.is_some());
        let unanswered = match &call {
            SealedCall::None => None,
            SealedCall::NotSent(message) => Some(*message),
            // Kept only where the recovery gate holds the call back, as any
            // call it lets through replaces it below.
            SealedCall::Sent(_) => Some(human_confidence::NO_REQUEST),
        };
        if let (Some(message), Some(cloud)) = (unanswered, data.get_mut_cloud()) {
            cloud.set_human_confidence(SealedHumanConfidence::not_redeemed(message));
        }
        let transaction = match call {
            SealedCall::Sent(transaction) => Some(transaction),
            _ => None,
        };
        let transaction_sent = transaction.is_some();
        let request = CloudHttpRequest {
            method: HttpMethod::Post,
            url: self.endpoints.data.clone(),
            form,
            origin: self.cloud_request_origin.clone(),
        };
        // The sealed result and the transaction are masked as the keys are,
        // so no warning logged and no error returned can carry them.
        let mut secrets = self.secrets.clone();
        secrets.hidden.extend(sealed.iter().cloned());
        secrets.hidden.extend(transaction);
        secrets.hidden.extend(taken.hidden);
        let withheld = secrets.hidden.clone();
        let given: Vec<String> = given_license_keys(data).collect();
        secrets.license_keys.extend(given.iter().cloned());
        secrets.hidden.extend(sent_license_keys(data));
        secrets.hidden.extend(taken.license_keys.iter().cloned());
        let mut errors = Vec::new();
        let mut made = false;
        let sent = send_and_validate_reading_errors(
            transport,
            &self.recovery,
            &request,
            &secrets,
            &mut errors,
            &mut made,
        )
        .await;
        let mut parsed = match sent {
            Ok(parsed) => parsed,
            Err(error) => {
                if transaction_sent && made {
                    let message = if human_confidence::errors_name_human_confidence(&errors) {
                        human_confidence::NOT_COVERED
                    } else {
                        human_confidence::REQUEST_FAILED
                    };
                    if let Some(cloud) = data.get_mut_cloud() {
                        cloud.set_human_confidence(SealedHumanConfidence::not_redeemed(message));
                    }
                }
                return Err(error);
            }
        };
        // First, so every value is looked for in the reasons as they came.
        parsed.json = self.reasons_for(parsed.json, data, &withheld);
        parsed.json = hide_in_response(parsed.json, &self.secrets.license_keys);
        parsed.json = hide_in_warnings(parsed.json, &given);
        let sent: Vec<String> = sent_license_keys(data).chain(taken.license_keys).collect();
        let names_sent_key = matches!(leave_out_of_warnings(&parsed.json, &sent), Cow::Owned(_));
        self.add_missing_values_warning(&mut parsed);
        if transaction_sent {
            let properties = human_confidence::from_response(&parsed.json);
            if let Some(cloud) = data.get_mut_cloud() {
                cloud.set_human_confidence(properties);
            }
        }

        // Store the successful response so the next identical request is a hit,
        // unless it was made for this request's visitor alone, or a warning in it
        // names a License Key that came with the request.
        if let (Some(cache), Some(key)) = (&self.response_cache, cache_key) {
            if !names_sent_key && !made_for_one_visitor(&parsed.json, self.public_properties().ok())
            {
                cache.put(key, parsed.json.clone());
            }
        }

        if let Some(cloud) = data.get_mut_cloud() {
            cloud.set_json_response(parsed.json);
            // Warnings from the cloud are non-fatal. They are stored on the
            // element data so a consumer can surface them, rather than the
            // `warnings` array being treated as an error.
            if !parsed.warnings.is_empty() {
                cloud.set_warnings(parsed.warnings);
            }
        }
        Ok(())
    }
}

/// The engine's data as it is first added, recording that the engine
/// started.
fn started_data() -> CloudRequestData {
    CloudRequestData::new(constants::ELEMENT_DATA_KEY).with_process_started(true)
}

impl AspectEngine for CloudRequestEngine {
    fn data_source_tier(&self) -> &str {
        // Cloud engines have no on-premise data tier.
        "cloud"
    }

    fn deployment(&self) -> EngineDeployment {
        EngineDeployment::Cloud
    }

    fn aspect_properties(&self) -> &[AspectPropertyMetaData] {
        &self.aspect_properties
    }

    fn has_loaded_properties(&self) -> bool {
        // The engine's own properties are fixed, so they are always loaded.
        true
    }
}

/// Helper extension on [`FlowData`] for fetching this engine's mutable data.
///
/// The data was inserted earlier in `process`, so this only re-borrows it
/// mutably. It is a free function rather than a trait so it stays private to the
/// engine.
trait CloudDataAccess {
    fn get_mut_cloud(&mut self) -> Option<&mut CloudRequestData>;
}

impl CloudDataAccess for FlowData {
    fn get_mut_cloud(&mut self) -> Option<&mut CloudRequestData> {
        // get_or_add returns a &mut T, so re-add with a no-op create closure to
        // obtain the existing instance mutably.
        self.get_or_add(CloudRequestEngine::DATA_KEY, started_data)
            .ok()
    }
}

/// A fluent builder for [`CloudRequestEngine`] instances.
///
/// One credential is required, either a resource key on its own or a license key
/// with the properties the caller wants, and everything else has a sensible
/// default. See [`CloudRequestEngineBuilder::build`] for the combinations it
/// refuses and why. Set an alternative `endpoint` to target a different cloud
/// deployment, or set the individual endpoints for full control. Recovery
/// tunables and the HTTP client can be overridden, the latter chiefly for
/// testing.
pub struct CloudRequestEngineBuilder {
    resource_key: Option<String>,
    license_key: Option<String>,
    values: Vec<String>,
    cloud_request_origin: Option<String>,
    endpoint: Option<String>,
    data_endpoint: Option<String>,
    properties_endpoint: Option<String>,
    evidence_keys_endpoint: Option<String>,
    timeout: Duration,
    failures_to_enter_recovery: u32,
    failures_window: Duration,
    recovery: Duration,
    http: Option<Arc<dyn CloudHttpClient>>,
    async_http: Option<Arc<dyn AsyncCloudHttpClient>>,
    /// What the build says when it has no client and no built-in one.
    no_client_message: &'static str,
    cloud_state: Option<CloudEngineState>,
    response_cache: Option<Arc<dyn PutCache<String, String>>>,
    human_confidence_transactions: Option<Arc<HumanConfidenceTransactions>>,
}

impl CloudRequestEngineBuilder {
    /// Create a builder with the specification defaults.
    pub fn new() -> Self {
        CloudRequestEngineBuilder {
            resource_key: None,
            license_key: None,
            values: Vec::new(),
            cloud_request_origin: None,
            endpoint: None,
            data_endpoint: None,
            properties_endpoint: None,
            evidence_keys_endpoint: None,
            timeout: Duration::from_secs(constants::TIMEOUT_DEFAULT_SECONDS),
            failures_to_enter_recovery: constants::FAILURES_TO_ENTER_RECOVERY_DEFAULT,
            failures_window: Duration::from_secs(constants::FAILURES_WINDOW_SECONDS_DEFAULT),
            recovery: Duration::from_secs_f64(constants::RECOVERY_SECONDS_DEFAULT),
            http: None,
            async_http: None,
            no_client_message: NO_CLIENT,
            cloud_state: None,
            response_cache: None,
            human_confidence_transactions: None,
        }
    }

    /// Set the resource key, one of the two ways to authenticate. A resource key
    /// authenticates the request and specifies which properties are returned,
    /// and a property list given with [`CloudRequestEngineBuilder::values`] adds
    /// to them. Create one for free at
    /// <https://51degrees.com/configure?utm_source=code&utm_medium=comment&utm_campaign=51degrees-rust&utm_content=cloud-request-engine-src-engine.rs&utm_term=resource_key>.
    ///
    /// A resource key is public by design, since it travels to the browser inside
    /// a script URL, so it is scoped to what a page is meant to read. A caller
    /// that runs only on a server and wants to keep its credential off the client
    /// uses [`CloudRequestEngineBuilder::license_key`] instead.
    pub fn resource_key(mut self, resource_key: impl Into<String>) -> Self {
        self.resource_key = Some(resource_key.into());
        self
    }

    /// Set the license key, the other way to authenticate, used either
    /// alongside a resource key or instead of one.
    ///
    /// Alongside a resource key it grants the properties of the property list
    /// that it covers, on top of those the resource key carries, and with no
    /// property list it adds none. On its own it names no
    /// properties, so an engine built with it and no resource key must also be
    /// given the properties it wants with
    /// [`CloudRequestEngineBuilder::values`]. The cloud service refuses a
    /// license-key request that names none.
    pub fn license_key(mut self, license_key: impl Into<String>) -> Self {
        self.license_key = Some(license_key.into());
        self
    }

    /// Name the properties the engine asks the cloud service for, as
    /// `product.property` names such as `device.ismobile`. Calling it again
    /// replaces the list rather than adding to it.
    ///
    /// With a license key alone the service returns those properties and no
    /// others, which keeps a response to what the caller actually reads. With a
    /// resource key it adds them to the properties the resource key carries. A
    /// listed property that no license grants, through the resource key or a
    /// license key given alongside it, comes back with no value and the reason
    /// that it is a paid feature, and a name the service does not know is not
    /// returned.
    ///
    /// A property that does not come back at all is left out of the answer
    /// without comment, so the engine compares what it asked for against what
    /// arrived and reports the difference once, as a warning on its element data
    /// and one line on stderr. With a resource key and no license key the
    /// difference is only a name the service does not know, because a listed
    /// property no license grants comes back with no value and counts as
    /// carried.
    pub fn values<I, S>(mut self, values: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.values = values.into_iter().map(Into::into).collect();
        self
    }

    /// Set the value of the `Origin` header sent with each request. The cloud
    /// service checks this against the origins the resource key permits.
    pub fn cloud_request_origin(mut self, origin: impl Into<String>) -> Self {
        self.cloud_request_origin = Some(origin.into());
        self
    }

    /// Set the base endpoint, from which the data, properties and evidence-keys
    /// endpoints are derived by appending `json`, `accessibleproperties` and
    /// `evidencekeys`. A trailing slash is added if missing. Without it, the
    /// `_51DEGREES_CLOUD_ENDPOINT` environment variable is used, then
    /// [`CLOUD_URI_DEFAULT`](crate::CLOUD_URI_DEFAULT).
    pub fn endpoint(mut self, endpoint: impl Into<String>) -> Self {
        self.endpoint = Some(endpoint.into());
        self
    }

    /// Set the data (JSON) endpoint explicitly, overriding the one derived from
    /// the base endpoint.
    pub fn data_endpoint(mut self, url: impl Into<String>) -> Self {
        self.data_endpoint = Some(url.into());
        self
    }

    /// Set the accessible-properties endpoint explicitly.
    pub fn properties_endpoint(mut self, url: impl Into<String>) -> Self {
        self.properties_endpoint = Some(url.into());
        self
    }

    /// Set the evidence-keys endpoint explicitly.
    pub fn evidence_keys_endpoint(mut self, url: impl Into<String>) -> Self {
        self.evidence_keys_endpoint = Some(url.into());
        self
    }

    /// Set the request timeout. A zero timeout disables the timeout. Defaults to
    /// two seconds.
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Set the request timeout in seconds, a convenience over
    /// [`CloudRequestEngineBuilder::timeout`].
    pub fn timeout_seconds(mut self, seconds: u64) -> Self {
        self.timeout = Duration::from_secs(seconds);
        self
    }

    /// Set the number of failures, within the failures window, that opens a
    /// recovery period. Clamped to the permitted range.
    pub fn failures_to_enter_recovery(mut self, failures: u32) -> Self {
        self.failures_to_enter_recovery = failures.clamp(
            constants::FAILURES_TO_ENTER_RECOVERY_MIN,
            constants::FAILURES_TO_ENTER_RECOVERY_MAX,
        );
        self
    }

    /// Set the window within which the failure threshold must be reached.
    pub fn failures_window_seconds(mut self, seconds: u64) -> Self {
        self.failures_window = Duration::from_secs(seconds.max(1));
        self
    }

    /// Set the recovery-period duration. Zero, a negative value or one that is
    /// not a number disables recovery mode, and a period longer than 100 years
    /// is held at 100 years.
    pub fn recovery_seconds(mut self, seconds: f64) -> Self {
        self.recovery = if seconds > 0.0 {
            Duration::from_secs_f64(seconds.min(RECOVERY_SECONDS_MAX))
        } else {
            Duration::ZERO
        };
        self
    }

    /// Supply the [`CloudHttpClient`] the engine sends requests through.
    ///
    /// Required unless the `reqwest-client` feature is enabled, in which case
    /// leaving it unset uses the built-in blocking reqwest client with the
    /// configured timeout. A consumer on a target without reqwest (for example
    /// `wasm32-wasip1`) supplies its own synchronous client here.
    pub fn http_client(mut self, client: Arc<dyn CloudHttpClient>) -> Self {
        self.http = Some(client);
        self
    }

    /// Supply an [`AsyncCloudHttpClient`], whose requests are awaited, for a
    /// host that cannot block on a request, such as a single-threaded
    /// `wasm32-unknown-unknown` host.
    ///
    /// [`CloudRequestEngineBuilder::build_async`] makes the discovery
    /// requests through it, and [`CloudRequestEngine::fetch`] makes the
    /// request for each flow data. An engine with this client and no
    /// [`CloudRequestEngineBuilder::http_client`] has no blocking client, so
    /// each flow data must go through [`CloudRequestEngine::fetch`] before it
    /// is processed. The engine's timeout is not applied to this client,
    /// which keeps its own.
    pub fn async_http_client(mut self, client: Arc<dyn AsyncCloudHttpClient>) -> Self {
        self.async_http = Some(client);
        self
    }

    /// Say `message` when the build has no client and no built-in one, for
    /// a caller that gives the client some other way than
    /// [`Self::http_client`].
    pub(crate) fn no_client_message(mut self, message: &'static str) -> Self {
        self.no_client_message = message;
        self
    }

    /// Supply a response cache, keyed by the request's evidence.
    ///
    /// When set, the engine serves an identical request from the cache instead of
    /// calling the cloud, and stores each successful response for the next
    /// equivalent request. The key combines the credential and the asked-for
    /// property list with each evidence value sent under a name the service
    /// lists, or one that starts `51D_`, so a different credential, a different
    /// property list or different evidence of those names never collides. The
    /// cached value is the raw JSON response body.
    ///
    /// A response carrying 51Did values is never stored, and one found in the
    /// cache is never served. The cloud creates a 51Did afresh for each request
    /// that asks for one, and two visitors can present the same evidence, so a
    /// stored copy would hand one visitor the 51Did created for another. A
    /// request that carries no `id.usage` evidence asks for no 51Did, so in a
    /// pipeline that asks for one on some requests the cache still serves the
    /// others, while each request that asks for one reaches the cloud. A
    /// response with a non-empty JavaScript Property of `browserderived` (a
    /// browser test issued for that request) or with a sealed Human
    /// Confidence result is treated the same way.
    ///
    /// A request carrying a session id, a sequence, a JA4 or HTTP/2 settings,
    /// under any prefix, is neither served from the cache nor stored in it.
    /// Each iteration of a page's back and forth is a request of its own, and
    /// the service answers it for that session, so a stored answer would
    /// stand in for an iteration that never reached the service, such as the
    /// one carrying the browser test answers. A web pipeline adds a session
    /// id and sequence to every request, so there the cache serves only
    /// requests made outside it.
    ///
    /// Any [`fiftyone_caching::PutCache`] works, so a consumer chooses the policy:
    /// the in-process [`fiftyone_caching::LruCache`] for a long-lived host, or a
    /// custom implementation backed by the host's own store on a short-lived host
    /// (for example a `wasm32-wasip1` edge instance), so cached responses survive
    /// across cold starts rather than being lost when the instance is discarded.
    pub fn cache(mut self, cache: Arc<dyn PutCache<String, String>>) -> Self {
        self.response_cache = Some(cache);
        self
    }

    /// Share the store of Human Confidence page transactions with the code
    /// that serves the pages, which gives each page its id and transaction
    /// with [`HumanConfidenceTransactions::issue`]. Without one the engine
    /// keeps its own, which [`CloudRequestEngine::human_confidence_page`]
    /// issues from.
    pub fn human_confidence_transactions(
        mut self,
        transactions: Arc<HumanConfidenceTransactions>,
    ) -> Self {
        self.human_confidence_transactions = Some(transactions);
        self
    }

    /// Provide a previously exported [`CloudEngineState`], so the builder uses
    /// those accepted evidence keys and accessible properties instead of fetching
    /// them from the cloud.
    ///
    /// This is the inject side of the round-trip with
    /// [`CloudRequestEngineBuilder::export_state`]. When a state is supplied the builder
    /// makes no `evidencekeys` or `accessibleproperties` request, which lets a
    /// short-lived host (for example a `wasm32-wasip1` edge instance) skip
    /// discovery on every cold start. When no state is supplied the builder
    /// fetches both documents from the cloud as it builds the engine.
    pub fn set_state(mut self, state: CloudEngineState) -> Self {
        self.cloud_state = Some(state);
        self
    }

    /// Provide a [`CloudEngineState`] when one is available, otherwise let the
    /// builder fetch it from the cloud.
    ///
    /// A convenience over [`CloudRequestEngineBuilder::set_state`] for the common
    /// pattern of reading a cached state that may be absent: passing [`None`]
    /// leaves the builder to discover the values itself, so the same build code
    /// works whether or not a cached snapshot exists.
    pub fn set_state_opt(mut self, state: Option<CloudEngineState>) -> Self {
        self.cloud_state = state;
        self
    }

    /// Build the engine, resolving its discovery state.
    ///
    /// Unless a [`CloudEngineState`] was supplied with
    /// [`CloudRequestEngineBuilder::set_state`], the builder fetches the
    /// `evidencekeys` and `accessibleproperties` documents from the cloud here, so
    /// the returned engine is normally ready to process with no further
    /// discovery. After a transient failure the engine retries on process, as
    /// [`CloudRequestEngine`] describes under "Discovery at build time".
    ///
    /// The builder takes `&mut self` and retains the resolved state, so after a
    /// build that resolved it [`CloudRequestEngineBuilder::export_state`] returns the
    /// state for persistence. The engine itself holds only the working values it
    /// needs to process flow data and knows nothing about the state snapshot.
    ///
    /// # Credentials
    ///
    /// A resource key, with or without a license key and with or without a
    /// property list, and a license key with the properties the caller wants
    /// are all accepted.
    /// Everything else is refused here, with a message naming the setting to
    /// change.
    ///
    /// Neither credential leaves nothing to authenticate with. A license key
    /// without a property list is refused by the cloud service itself on every
    /// request, so catching it here turns a total failure in service into one
    /// configuration error a deployment meets before it serves anybody.
    ///
    /// Settling all of this at build time is what lets a downstream element rely
    /// on receiving an answer, since a request can no longer fail for a reason
    /// the configuration already decided.
    ///
    /// # Errors
    ///
    /// Returns an [`Error::PipelineConfiguration`] if the credentials are not one
    /// of the accepted combinations, or if no [`CloudHttpClient`] was
    /// supplied and the `reqwest-client` feature is not enabled (there is then no
    /// transport to fall back to). Returns an [`Error::CloudRequest`] if the
    /// built-in client cannot be constructed, or if a discovery request is
    /// answered with a 4xx status. Any other discovery failure is logged as a
    /// warning and left to the first process call to retry. A consumer that
    /// must build with no discovery request at all supplies a cached state
    /// with `set_state`. A discovery request that fails, or is answered with
    /// an error, is also logged at error level.
    ///
    /// A builder given only an asynchronous client with
    /// [`CloudRequestEngineBuilder::async_http_client`] cannot make the
    /// discovery requests here, so without a saved state this returns an
    /// [`Error::PipelineConfiguration`] that names
    /// [`CloudRequestEngineBuilder::build_async`].
    pub fn build(&mut self) -> Result<CloudRequestEngine> {
        let parts = self.prepare()?;
        if self.cloud_state.is_none() {
            let Some(http) = &parts.http else {
                return Err(Error::configuration(BUILD_ASYNC));
            };
            run_blocking(self.discover(&parts, Transport::Blocking(http.as_ref())))?;
        }
        Ok(self.finish(parts))
    }

    /// Build the engine as [`CloudRequestEngineBuilder::build`] does, making
    /// the discovery requests through the asynchronous client, or through the
    /// blocking one when there is no asynchronous client.
    ///
    /// This is the build for a host that can only await its HTTP requests,
    /// such as a single-threaded `wasm32-unknown-unknown` host. The rules and
    /// errors are those of [`CloudRequestEngineBuilder::build`].
    pub async fn build_async(&mut self) -> Result<CloudRequestEngine> {
        let parts = self.prepare()?;
        if self.cloud_state.is_none() {
            let transport = match (&parts.async_http, &parts.http) {
                (Some(http), _) => Transport::Async(http.as_ref()),
                (None, Some(http)) => Transport::Blocking(http.as_ref()),
                (None, None) => return Err(Error::configuration(self.no_client_message)),
            };
            self.discover(&parts, transport).await?;
        }
        Ok(self.finish(parts))
    }

    /// Settle everything a build needs before discovery, taking the
    /// discovery results from the saved state when there is one.
    fn prepare(&self) -> Result<Parts> {
        let (resource_key, license_key, values) = self.resolve_credentials()?;

        let endpoints = self.resolve_endpoints();
        // Validate the resolved endpoint URLs before any request is attempted, so
        // a malformed endpoint (from the builder, either endpoint environment
        // variable or a consumer's own config) fails the build with a
        // clear message rather than surfacing later as a confusing request error.
        validate_endpoint_url(&endpoints.data, "data endpoint")?;
        validate_endpoint_url(&endpoints.properties, "accessible-properties endpoint")?;
        validate_endpoint_url(&endpoints.evidence_keys, "evidence-keys endpoint")?;

        // The built-in client is the fallback only when no client of either
        // kind was given.
        let http: Option<Arc<dyn CloudHttpClient>> = match (&self.http, &self.async_http) {
            (Some(client), _) => Some(Arc::clone(client)),
            (None, Some(_)) => None,
            (None, None) => Some(default_http_client(self.timeout, self.no_client_message)?),
        };

        let recovery = RecoveryGate::new(RecoveryConfig {
            failures_to_enter_recovery: self.failures_to_enter_recovery,
            window: self.failures_window,
            recovery: self.recovery,
        });

        // A supplied state is used verbatim and no request is made.
        let secrets = credentials(resource_key.as_deref(), license_key.as_deref());
        let evidence_filter = OnceLock::new();
        let public_properties = OnceLock::new();
        if let Some(state) = &self.cloud_state {
            let _ = evidence_filter.set(state.evidence_filter());
            let _ = public_properties.set(state.accessible_properties.clone());
        }
        Ok(Parts {
            resource_key,
            license_key,
            values,
            endpoints,
            http,
            async_http: self.async_http.clone(),
            recovery,
            secrets,
            evidence_filter,
            public_properties,
        })
    }

    /// Fetch both discovery documents from the cloud into `parts`, and keep
    /// the result on the builder when both arrive so it can export the state
    /// afterwards.
    async fn discover(&mut self, parts: &Parts, transport: Transport<'_>) -> Result<()> {
        let origin = self.cloud_request_origin.as_deref();
        let evidence = fetch_evidence_keys(
            transport,
            &parts.recovery,
            &parts.endpoints,
            origin,
            &parts.secrets,
        )
        .await;
        // Both discovery requests are made whatever the credential. On a
        // license key alone the accessible properties are asked for with
        // the license key, which the service answers with every property
        // the key entitles.
        let products = fetch_public_properties(
            transport,
            &parts.recovery,
            &parts.endpoints,
            parts.resource_key.as_deref(),
            parts.license_key.as_deref(),
            origin,
            &parts.secrets,
        )
        .await;
        // Both requests are made first, so a 4xx answer to either fails
        // the build even when the other failed for a transient reason.
        // Neither checks the recovery gate, so a failure that opens a
        // recovery period cannot stop the second request, which the
        // specification says the build must attempt.
        let evidence = definitive_fails_build(evidence)?;
        let products = definitive_fails_build(products)?;
        match (evidence, products) {
            (Ok(evidence), Ok(products)) => {
                self.cloud_state = Some(CloudEngineState::from_parts(&evidence, products.clone()));
                let _ = parts.evidence_filter.set(evidence);
                let _ = parts.public_properties.set(products);
            }
            (evidence, products) => {
                if let Ok(evidence) = evidence {
                    let _ = parts.evidence_filter.set(evidence);
                }
                if let Ok(products) = products {
                    let _ = parts.public_properties.set(products);
                }
                log::warn!(
                    "Failed to warm up the cloud request engine due to a transient \
                     error. The engine will retry the discovery requests when it is \
                     first used."
                );
            }
        }
        Ok(())
    }

    /// The engine made from `parts`.
    fn finish(&self, parts: Parts) -> CloudRequestEngine {
        let (properties, aspect_properties) = build_property_metadata();
        let evidence_keys_deferred = parts.evidence_filter.get().is_none();
        CloudRequestEngine {
            resource_key: parts.resource_key,
            license_key: parts.license_key,
            secrets: parts.secrets,
            values: parts.values,
            values_checked: AtomicBool::new(false),
            cloud_request_origin: self.cloud_request_origin.clone(),
            endpoints: parts.endpoints,
            http: parts.http,
            async_http: parts.async_http,
            timeout: self.timeout,
            recovery: parts.recovery,
            response_cache: self.response_cache.clone(),
            properties,
            aspect_properties,
            evidence_filter: AcceptedEvidence::new(parts.evidence_filter),
            public_properties: parts.public_properties,
            evidence_keys_deferred,
            discovery: Mutex::new(()),
            transactions: self
                .human_confidence_transactions
                .clone()
                .unwrap_or_default(),
        }
    }

    /// Export the discovery state the builder resolved during
    /// [`build`](CloudRequestEngineBuilder::build).
    ///
    /// After a successful build the builder holds the accepted evidence keys and
    /// accessible properties, whether it fetched them from the cloud or they were
    /// supplied with [`set_state`](CloudRequestEngineBuilder::set_state). Persist
    /// the returned [`CloudEngineState`] in a host store (a config or key-value
    /// store, a baked-in const, and so on) and inject it into a later builder to
    /// skip the build-time fetch.
    ///
    /// Returns [`None`] when no state has been resolved, that is when neither
    /// [`set_state`](CloudRequestEngineBuilder::set_state) has been called nor a
    /// build has fetched both discovery documents, as after a transient failure.
    pub fn export_state(&self) -> Option<CloudEngineState> {
        self.cloud_state.clone()
    }

    /// Check the credentials and property list against what the cloud service
    /// answers, returning them ready for the engine.
    ///
    /// Each value is trimmed, and one that is empty or only whitespace counts as
    /// not supplied, because a key read from an environment variable or a config
    /// file often arrives with a stray newline and sending it would fail the
    /// request for a reason the message would not explain.
    ///
    /// See [`CloudRequestEngineBuilder::build`] for why each refused combination
    /// is refused.
    fn resolve_credentials(&self) -> Result<(Option<String>, Option<String>, Vec<String>)> {
        fn supplied(value: &Option<String>) -> Option<String> {
            value
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_owned)
        }

        let resource_key = supplied(&self.resource_key);
        let license_key = supplied(&self.license_key);
        let values: Vec<String> = self
            .values
            .iter()
            .map(|value| value.trim())
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
            .collect();

        match (&resource_key, &license_key) {
            (None, None) => Err(Error::configuration(
                "a CloudRequestEngine needs a credential and this one was given \
                 none, so there is nothing to authenticate its requests with \
                 and the cloud service would answer every one with 401 \
                 Unauthorized. Either set a resource key with resource_key(..), which \
                 you can create for free at \
                 https://51degrees.com/configure?utm_source=code&utm_medium=comment&utm_campaign=51degrees-rust&utm_content=cloud-request-engine-src-engine.rs&utm_term=credential-required, \
                 or set a license key with license_key(..) and name the \
                 properties you want with values(..).",
            )),
            (None, Some(_)) if values.is_empty() => Err(Error::configuration(
                "a CloudRequestEngine was given a license key and no property \
                 list. A license key names no properties of its own, so the \
                 cloud service refuses a request that authenticates with one \
                 without saying which properties to return, and every request \
                 this engine made would fail. Name them with values(..), for \
                 example values([\"device.ismobile\"]), or add a resource key \
                 with resource_key(..), which states what it carries itself.",
            )),
            _ => Ok((resource_key, license_key, values)),
        }
    }

    /// Resolve the three endpoint URLs from the explicit overrides, the base
    /// endpoint, the environment (see `endpoint_from_environment`), or the
    /// default.
    fn resolve_endpoints(&self) -> Endpoints {
        let base = self
            .endpoint
            .clone()
            .or_else(endpoint_from_environment)
            .unwrap_or_else(|| constants::CLOUD_URI_DEFAULT.to_owned());
        let base = if base.ends_with('/') {
            base
        } else {
            format!("{base}/")
        };

        Endpoints {
            data: self
                .data_endpoint
                .clone()
                .unwrap_or_else(|| format!("{base}{}", constants::DATA_FILENAME)),
            properties: self
                .properties_endpoint
                .clone()
                .unwrap_or_else(|| format!("{base}{}", constants::PROPERTIES_FILENAME)),
            evidence_keys: self
                .evidence_keys_endpoint
                .clone()
                .unwrap_or_else(|| format!("{base}{}", constants::EVIDENCE_KEYS_FILENAME)),
        }
    }
}

impl Default for CloudRequestEngineBuilder {
    fn default() -> Self {
        CloudRequestEngineBuilder::new()
    }
}

/// Construct the built-in reqwest-backed transport, used when the builder was
/// not given a [`CloudHttpClient`]. Compiled only with the `reqwest-client`
/// feature.
#[cfg(feature = "reqwest-client")]
fn default_http_client(timeout: Duration, _: &'static str) -> Result<Arc<dyn CloudHttpClient>> {
    Ok(Arc::new(
        crate::http::ReqwestClient::new(timeout).map_err(|m| cloud_error(0, None, m))?,
    ))
}

/// Without the `reqwest-client` feature there is no built-in transport, so a
/// builder that was not given a [`CloudHttpClient`] cannot produce an engine.
/// Return a clear configuration error, being `message`, rather than silently
/// falling back to reqwest.
#[cfg(not(feature = "reqwest-client"))]
fn default_http_client(
    _timeout: Duration,
    message: &'static str,
) -> Result<Arc<dyn CloudHttpClient>> {
    Err(Error::configuration(message))
}

/// The client a request goes through.
#[derive(Clone, Copy)]
enum Transport<'a> {
    /// A client whose send returns the answer.
    Blocking(&'a dyn CloudHttpClient),
    /// A client whose send is awaited.
    Async(&'a dyn AsyncCloudHttpClient),
}

impl Transport<'_> {
    /// Send `request` through the client.
    async fn send(
        self,
        request: &CloudHttpRequest,
    ) -> std::result::Result<CloudHttpResponse, String> {
        match self {
            Transport::Blocking(http) => http.send(request),
            Transport::Async(http) => http.send(request).await,
        }
    }
}

/// Run a future whose requests all go through [`Transport::Blocking`] to its
/// end. Such a future never waits, because nothing it awaits can be pending,
/// so one poll finishes it.
fn run_blocking<F: Future>(future: F) -> F::Output {
    let mut future = pin!(future);
    match future
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
    {
        Poll::Ready(output) => output,
        Poll::Pending => unreachable!("a request through a blocking client waited"),
    }
}

/// What a build settles before discovery.
struct Parts {
    resource_key: Option<String>,
    license_key: Option<String>,
    values: Vec<String>,
    endpoints: Endpoints,
    http: Option<Arc<dyn CloudHttpClient>>,
    async_http: Option<Arc<dyn AsyncCloudHttpClient>>,
    recovery: RecoveryGate,
    secrets: Secrets,
    evidence_filter: OnceLock<EvidenceKeyFilterWhitelist>,
    public_properties: OnceLock<LicensedProducts>,
}

/// Send a request through the transport, record success or failure with the
/// recovery gate, and validate the response, whatever the gate says. Used
/// for the two discovery requests, which `discover` checks the gate once for
/// and the build always sends.
async fn send_and_validate(
    transport: Transport<'_>,
    recovery: &RecoveryGate,
    request: &CloudHttpRequest,
    check_for_error_messages: bool,
    secrets: &Secrets,
) -> Result<crate::response::ParsedResponse> {
    send_and_validate_inner(
        transport,
        recovery,
        request,
        check_for_error_messages,
        secrets,
        &mut Vec::new(),
    )
    .await
}

/// [`send_and_validate`] for the data request, with the entries of the
/// response's top-level `errors` list added to `errors`, so the caller can
/// tell what they named, and `made` set once the recovery gate lets the
/// request be sent. The entries are only compared, and never written to a
/// message or a log from here.
async fn send_and_validate_reading_errors(
    transport: Transport<'_>,
    recovery: &RecoveryGate,
    request: &CloudHttpRequest,
    secrets: &Secrets,
    errors: &mut Vec<String>,
    made: &mut bool,
) -> Result<crate::response::ParsedResponse> {
    check_gate(recovery)?;
    *made = true;
    send_and_validate_inner(transport, recovery, request, true, secrets, errors).await
}

/// Refuse a send during a recovery period.
fn check_gate(recovery: &RecoveryGate) -> Result<()> {
    recovery
        .check_at(Instant::now())
        .map_err(|message| cloud_error(0, None, message))
}

/// The entries of a body's top-level `errors` list, or none where the body
/// is not a JSON object holding one.
fn response_errors(body: &str) -> Vec<String> {
    serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .as_ref()
        .and_then(|body| body.get("errors"))
        .and_then(serde_json::Value::as_array)
        .map(|errors| {
            errors
                .iter()
                .map(|error| match error.as_str() {
                    Some(text) => text.to_owned(),
                    None => error.to_string(),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The values an engine leaves out of its messages. Each in `license_keys`
/// and `hidden` is written as `(hidden)`, `hidden` being the
/// sealed result and the transaction, as
/// [What a package never exposes](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/features/human-confidence.md#what-a-package-never-exposes)
/// asks. Each in `masked`, being the Resource Key, shows its last 4
/// characters, as for any key the shape rules find.
#[derive(Clone, Default)]
pub(crate) struct Secrets {
    license_keys: Vec<String>,
    hidden: Vec<String>,
    masked: Vec<String>,
}

impl Secrets {
    /// `text` with every value here left out or masked. A Resource Key already
    /// masked in it is read as a masked License Key, where
    /// [`Secrets::clean_again`] keeps it.
    ///
    /// The exact values are looked for, whatever their shape.
    pub(crate) fn clean(&self, text: &str) -> String {
        self.clean_of(text, &self.hidden)
    }

    /// `text` of the engine's own, such as an address, with the credentials it
    /// holds left out or masked. The values of a request are not in it.
    pub(crate) fn clean_own(&self, text: &str) -> String {
        self.clean_of(text, &[])
    }

    /// Add the values of `other` to these.
    fn add(&mut self, other: Secrets) {
        self.license_keys.extend(other.license_keys);
        self.hidden.extend(other.hidden);
        self.masked.extend(other.masked);
    }

    /// `text` as [`Secrets::clean`] gives it, where it may have been cleaned
    /// before. A Resource Key already masked in it keeps its last 4
    /// characters.
    fn clean_again(&self, text: &str) -> String {
        let mut masked: Vec<String> = self
            .masked
            .iter()
            .map(|key| mask(key))
            .filter(|masked| !masked.ends_with('*'))
            .collect();
        // The longest first, as it can end with a shorter one.
        masked.sort_by_key(|masked| std::cmp::Reverse(masked.len()));
        self.clean_between(text, &masked)
    }

    /// `text` as [`Secrets::clean`] gives it, with each of `masked` in it as
    /// it is.
    fn clean_between(&self, text: &str, masked: &[String]) -> String {
        match masked.split_first() {
            // An empty one is in no text.
            Some((first, rest)) if first.is_empty() => self.clean_between(text, rest),
            Some((first, rest)) => text
                .split(first)
                .map(|part| self.clean_between(part, rest))
                .collect::<Vec<_>>()
                .join(first),
            None => self.clean(text),
        }
    }

    fn clean_of(&self, text: &str, hidden: &[String]) -> String {
        let hidden = hide_apart(text, &self.license_keys, hidden);
        redact_with(&hidden, &self.masked).into_owned()
    }

    /// Whether `number` is a License Key written as a number.
    pub(crate) fn hides_number(&self, number: u64) -> bool {
        self.license_keys
            .iter()
            .any(|key| key.trim().parse() == Ok(number))
    }
}

/// The response `json` with each of `secrets`, being the License Key, left
/// out of every string and number in it, member names included, at any depth
/// and in any letter case. A response without a secret is returned as it came.
fn hide_in_response(json: String, secrets: &[String]) -> String {
    match leave_out_of_json(&json, secrets) {
        Cow::Owned(hidden) => hidden,
        Cow::Borrowed(_) => json,
    }
}

/// The response `json` with each of `keys` left out of its warnings.
fn leave_out_of_warnings<'a>(json: &'a str, keys: &[String]) -> Cow<'a, str> {
    leave_out_of_members(json, keys, |name, _| {
        name.eq_ignore_ascii_case(constants::WARNINGS_KEY)
    })
}

/// As [`leave_out_of_warnings`], for a response it takes.
fn hide_in_warnings(json: String, keys: &[String]) -> String {
    match leave_out_of_warnings(&json, keys) {
        Cow::Owned(hidden) => hidden,
        Cow::Borrowed(_) => json,
    }
}

/// The credentials an engine holds, as the redaction takes them. Either key
/// may be absent, and the License Key is included because it is sent on the
/// data request and the service can repeat it back.
fn credentials(resource_key: Option<&str>, license_key: Option<&str>) -> Secrets {
    Secrets {
        license_keys: license_key.map(license_keys).unwrap_or_default(),
        hidden: Vec::new(),
        masked: resource_key.map(str::to_owned).into_iter().collect(),
    }
}

/// The body of [`send_and_validate`] and of
/// [`send_and_validate_reading_errors`]. Each message is cleaned where it is
/// made.
async fn send_and_validate_inner(
    transport: Transport<'_>,
    recovery: &RecoveryGate,
    request: &CloudHttpRequest,
    check_for_error_messages: bool,
    secrets: &Secrets,
    errors: &mut Vec<String>,
) -> Result<crate::response::ParsedResponse> {
    let response = match transport.send(request).await {
        Ok(response) => response,
        Err(message) => {
            // The request did not complete: a transport failure. Record it and
            // surface it as a zero-status cloud error.
            recovery.record_failure();
            return Err(cloud_error(0, None, secrets.clean(&message)));
        }
    };
    if check_for_error_messages {
        errors.extend(response_errors(&response.body));
    }

    // The query string of a discovery request carries the keys, so messages
    // name the endpoint without it.
    let endpoint = url_without_query(&request.url);

    // A redirect is never followed, whatever credential the request
    // carries, so a redirect answer is a failure naming the endpoint and
    // the status, and nothing from the answer, as the
    // [HTTP requests](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/pipeline-elements/cloud-request-engine.md#http-requests)
    // rules ask.
    if is_redirect(response.status) {
        recovery.record_failure();
        return Err(cloud_error(
            response.status,
            None,
            format!(
                "Cloud service at '{}' returned status code '{}', a redirect, which is not \
                 followed",
                secrets.clean_own(endpoint),
                response.status
            ),
        ));
    }
    let (outcome, warnings) =
        validate_keeping_warnings(&response, endpoint, check_for_error_messages, secrets);
    // Every live response's warnings are logged here, discovery included, and
    // before any errors it carries are raised, as .NET does.
    log_cloud_warnings(&warnings);
    match outcome {
        Ok(json) => {
            recovery.record_success();
            Ok(ParsedResponse { json, warnings })
        }
        Err(error) => {
            if signals_service_trouble(response.status) {
                recovery.record_failure();
            }
            Err(error)
        }
    }
}

/// Whether a status is a redirect, which no request follows.
fn is_redirect(status: u16) -> bool {
    (300..400).contains(&status)
}

/// Whether a failed answer with this status counts towards a recovery period.
///
/// The gate is shared by every request the engine makes, so only an answer
/// that says the service is failing or asks callers to slow down counts, being
/// a status of 500 or more, a 429, or a success status whose body could not be
/// used. A status from 400 to 499 answers the request's own content, which one
/// visitor can choose, such as a user agent too long for the service.
fn signals_service_trouble(status: u16) -> bool {
    status == 429 || !(400..500).contains(&status)
}

/// The error an accessor returns while discovery has not completed.
fn discovery_pending() -> Error {
    cloud_error(
        0,
        None,
        "the cloud request engine has not completed discovery, and the next process \
         call retries it"
            .to_owned(),
    )
}

/// Return a discovery request's 4xx answer as the build's error, and pass any
/// other result back. A 4xx answer, such as an unknown resource key, is a
/// definitive configuration error, which a retry with the same configuration
/// can never fix. Anything else, including a request that did not complete,
/// is transient.
fn definitive_fails_build<T>(result: Result<T>) -> Result<Result<T>> {
    match result {
        Err(
            error @ Error::CloudRequest {
                status_code: 400..=499,
                ..
            },
        ) => Err(error),
        other => Ok(other),
    }
}

/// Log an error for a discovery request that failed or was answered with an
/// error, as .NET does. JSON of the wrong shape is only returned.
fn log_discovery_failure(what: &str, endpoint: &str) {
    log::error!(
        "Failed to retrieve {what} from cloud service at {}.",
        url_without_query(endpoint)
    );
}

/// Fetch the accepted evidence keys from the cloud, mapping any failure to an
/// [`Error::CloudRequest`]. The evidence-keys body is a flat JSON array, so
/// error-message checking is disabled for it.
async fn fetch_evidence_keys(
    transport: Transport<'_>,
    recovery: &RecoveryGate,
    endpoints: &Endpoints,
    origin: Option<&str>,
    secrets: &Secrets,
) -> Result<EvidenceKeyFilterWhitelist> {
    let request = CloudHttpRequest {
        method: HttpMethod::Get,
        url: endpoints.evidence_keys.clone(),
        form: Vec::new(),
        origin: origin.map(str::to_owned),
    };
    let parsed = send_and_validate(transport, recovery, &request, false, secrets)
        .await
        .inspect_err(|_| log_discovery_failure("evidence keys", &endpoints.evidence_keys))?;
    let json = hide_in_response(parsed.json, &secrets.license_keys);
    let keys: Vec<String> = serde_json::from_str(&json).map_err(|e| {
        cloud_error(
            0,
            None,
            secrets.clean_own(&format!(
                "failed to parse evidence keys from '{}': {e}",
                endpoints.evidence_keys
            )),
        )
    })?;
    Ok(EvidenceKeyFilterWhitelist::new(keys))
}

/// Fetch the accessible properties from the cloud, mapping any failure to an
/// [`Error::CloudRequest`].
///
/// The license key is sent with the resource key when one is set and not
/// blank, as the data request does, because the cloud adds the products the
/// license key grants to those of the resource key. Asking with the resource
/// key alone left those products out of the engine's metadata.
///
/// A license key, alone or beside a resource key, is sent as `license` in
/// the body of a POST rather than in the URL, so that the key stays out of
/// request logs. On a license key alone the service answers with every
/// property the license key entitles, as it answers a resource key with the
/// properties the key carries.
async fn fetch_public_properties(
    transport: Transport<'_>,
    recovery: &RecoveryGate,
    endpoints: &Endpoints,
    resource_key: Option<&str>,
    license_key: Option<&str>,
    origin: Option<&str>,
    secrets: &Secrets,
) -> Result<LicensedProducts> {
    // With a resource key this is the GET the service has always answered,
    // with a license key beside it in the query string, because the cloud
    // adds the products the license grants to those of the resource key. A
    // license key alone goes in the body of a POST instead, so that it stays
    // out of request logs.
    let license = license_key.filter(|l| !l.trim().is_empty());
    let request = match (resource_key, license) {
        (Some(resource_key), license) => {
            let mut url = format!(
                "{}?{}={}",
                endpoints.properties,
                constants::RESOURCE_PARAMETER,
                encode_query_value(resource_key)
            );
            if let Some(license) = license {
                url.push_str(&format!(
                    "&{}={}",
                    constants::LICENSE_PARAMETER,
                    encode_query_value(license)
                ));
            }
            CloudHttpRequest {
                method: HttpMethod::Get,
                url,
                form: Vec::new(),
                origin: origin.map(str::to_owned),
            }
        }
        (None, Some(license)) => CloudHttpRequest {
            method: HttpMethod::Post,
            url: endpoints.properties.clone(),
            form: vec![(constants::LICENSE_PARAMETER.to_owned(), license.to_owned())],
            origin: origin.map(str::to_owned),
        },
        (None, None) => CloudHttpRequest {
            method: HttpMethod::Get,
            url: endpoints.properties.clone(),
            form: Vec::new(),
            origin: origin.map(str::to_owned),
        },
    };
    let parsed = send_and_validate(transport, recovery, &request, true, secrets)
        .await
        .inspect_err(|_| log_discovery_failure("available properties", &endpoints.properties))?;
    let json = hide_in_response(parsed.json, &secrets.license_keys);
    LicensedProducts::parse(&json).map_err(|e| {
        // The address of this one request carries both keys, so the message
        // names the endpoint without its query string and is then cleaned
        // before it becomes an error.
        cloud_error(
            0,
            None,
            secrets.clean_own(&format!(
                "failed to parse accessible properties from '{}': {e}",
                endpoints.properties
            )),
        )
    })
}

/// Percent-encode a query string value, leaving only the characters that
/// never need it (letters, digits, `-`, `.`, `_` and `~`).
pub(crate) fn encode_query_value(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

/// The URL without its query string, for messages. The accessible
/// properties request carries the resource key in the query string, which
/// belongs in no error message or log.
pub(crate) fn url_without_query(url: &str) -> &str {
    url.split_once('?').map_or(url, |(endpoint, _)| endpoint)
}

/// Build the static property metadata the engine always exposes: the raw JSON
/// under both field names, the process-started flag, and the warnings.
fn build_property_metadata() -> (Vec<PropertyMetaData>, Vec<AspectPropertyMetaData>) {
    let core = vec![
        PropertyMetaData::new(
            constants::ELEMENT_DATA_KEY,
            constants::ELEMENT_DATA_KEY,
            PropertyValueType::String,
        ),
        PropertyMetaData::new(
            constants::JSON_RESPONSE_KEY,
            constants::ELEMENT_DATA_KEY,
            PropertyValueType::String,
        ),
        PropertyMetaData::new(
            constants::PROCESS_STARTED_KEY,
            constants::ELEMENT_DATA_KEY,
            PropertyValueType::Bool,
        ),
        PropertyMetaData::new(
            constants::WARNINGS_KEY,
            constants::ELEMENT_DATA_KEY,
            PropertyValueType::StringList,
        ),
    ];
    let aspect = core
        .iter()
        .cloned()
        .map(AspectPropertyMetaData::from_core)
        .collect();
    (core, aspect)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fiftyone_pipeline_core::Evidence;

    /// The metadata lists every field the element data can carry.
    #[test]
    fn the_metadata_lists_every_field_of_the_element_data() {
        let (core, aspect) = build_property_metadata();
        let listed: Vec<(&str, PropertyValueType)> = core
            .iter()
            .map(|property| (property.name.as_str(), property.value_type))
            .collect();
        assert_eq!(
            listed,
            [
                ("cloud-response", PropertyValueType::String),
                ("json-response", PropertyValueType::String),
                ("process-started", PropertyValueType::Bool),
                ("warnings", PropertyValueType::StringList),
            ]
        );
        let aspect: Vec<&str> = aspect.iter().map(|property| property.name()).collect();
        let core: Vec<&str> = core.iter().map(|property| property.name.as_str()).collect();
        assert_eq!(aspect, core);
    }

    /// An empty Resource Key changes nothing about how a text is cleaned.
    #[test]
    fn an_empty_resource_key_does_not_divide_a_text() {
        let secrets = Secrets {
            hidden: vec!["a-value".to_owned()],
            masked: vec![String::new()],
            ..Secrets::default()
        };
        assert_eq!(secrets.clean_again("holds a-value."), "holds (hidden).");
    }

    #[test]
    fn build_rejects_a_malformed_endpoint() {
        // An endpoint with no scheme, or a non-http(s) scheme, is invalid.
        // Validation runs before any network work, so the build fails directly.
        // A stub client is supplied so the only possible configuration error is
        // the endpoint format, regardless of whether the reqwest-client feature
        // is enabled.
        for bad in ["cloud.51degrees.com", "ftp://cloud.51degrees.com"] {
            match CloudRequestEngine::builder()
                .resource_key("rk")
                .endpoint(bad)
                .http_client(Arc::new(NoopClient))
                .build()
            {
                Err(Error::PipelineConfiguration { .. }) => {}
                Err(other) => panic!("expected a configuration error for {bad:?}, got {other:?}"),
                Ok(_) => {
                    panic!("expected a configuration error for {bad:?}, but the build succeeded")
                }
            }
        }
    }

    /// Text cleaned before keeps the masked Resource Key, and a masked License
    /// Key is left out whatever the Resource Key is.
    #[test]
    fn text_cleaned_before_keeps_only_the_masked_resource_key() {
        let secrets =
            |resource_key: &str| credentials(Some(resource_key), Some("Lk9+xV2mTz7Rw4PdQ8sB"));
        let license = mask("Lk9+xV2mTz7Rw4PdQ8sB");
        let resource_key = "AQ-NOT-A-REAL-KEY-000000";
        let text = format!("{license} and {}", mask(resource_key));
        assert_eq!(
            secrets(resource_key).clean_again(&text),
            format!("(hidden) and {}", mask(resource_key))
        );
        // A mask of `*` alone is no place to divide the text at.
        assert_eq!(secrets("AQ12").clean_again(&license), HIDDEN);
    }

    #[test]
    fn validate_endpoint_url_accepts_well_formed_urls() {
        assert!(validate_endpoint_url("https://cloud.51degrees.com/api/v4/json", "x").is_ok());
        assert!(validate_endpoint_url("http://localhost:8080/json", "x").is_ok());
        assert!(validate_endpoint_url("https://", "x").is_err());
        assert!(validate_endpoint_url("http:///json", "x").is_err());
        assert!(validate_endpoint_url("cloud.51degrees.com", "x").is_err());
        assert!(validate_endpoint_url(" https://x.test/json", "x").is_err());
    }

    #[test]
    fn cache_key_is_order_independent_and_separates_distinct_requests() {
        // The same pairs in a different order produce the same key.
        let a = cache_key(&[
            ("resource".to_owned(), "rk".to_owned()),
            ("user-agent".to_owned(), "UA".to_owned()),
        ]);
        let b = cache_key(&[
            ("user-agent".to_owned(), "UA".to_owned()),
            ("resource".to_owned(), "rk".to_owned()),
        ]);
        assert_eq!(a, b, "key is independent of form order");

        // Different evidence, or a different resource key, yields a different key.
        let other_evidence = cache_key(&[
            ("resource".to_owned(), "rk".to_owned()),
            ("user-agent".to_owned(), "Other".to_owned()),
        ]);
        let other_key = cache_key(&[
            ("resource".to_owned(), "rk2".to_owned()),
            ("user-agent".to_owned(), "UA".to_owned()),
        ]);
        assert_ne!(a, other_evidence, "different evidence keys differently");
        assert_ne!(a, other_key, "different resource key keys differently");
    }

    #[test]
    fn cache_key_cannot_be_matched_by_a_value_shaped_like_another_field() {
        // A query value can hold a line break and an equals sign, so one value
        // must not be able to spell out the rest of another request's key.
        let crafted = cache_key(&[
            ("resource".to_owned(), "rk".to_owned()),
            (
                "user-agent".to_owned(),
                "UA\nx-device-user-agent=Other".to_owned(),
            ),
        ]);
        let both = cache_key(&[
            ("resource".to_owned(), "rk".to_owned()),
            ("user-agent".to_owned(), "UA".to_owned()),
            ("x-device-user-agent".to_owned(), "Other".to_owned()),
        ]);
        assert_ne!(crafted, both);

        // Nor can a value carry the start of the next field's length.
        let split = cache_key(&[("a".to_owned(), "1:b".to_owned())]);
        let joined = cache_key(&[
            ("a".to_owned(), "1".to_owned()),
            ("b".to_owned(), "".to_owned()),
        ]);
        assert_ne!(split, joined);
    }

    #[test]
    fn a_page_scripts_answer_is_accepted_under_query_or_cookie() {
        for key in [
            "query.51d_q7hx2b",
            "cookie.51d_w4tl8n",
            "Query.51D_Q7Hx2b",
            "COOKIE.51D_x",
            "query.51d_",
            "cookie.51D_",
        ] {
            assert!(is_answer_key(key), "{key}");
        }
        for key in [
            "query.51d",
            "header.51d_q7hx2b",
            "server.51d_q7hx2b",
            "query.x51d_q7hx2b",
            "query.51dq7hx2b",
            "51d_q7hx2b",
            "query.é1d_q7hx2b",
        ] {
            assert!(!is_answer_key(key), "{key}");
        }
    }

    #[test]
    fn the_accepted_evidence_takes_the_listed_keys_and_the_answers() {
        let accepted = AcceptedEvidence::new(OnceLock::new());
        assert!(accepted.include("query.51d_q7hx2b"), "before discovery too");
        assert!(!accepted.include("header.user-agent"));
        assert_eq!(accepted.named_keys(), Some(Vec::new()));
        accepted.set(EvidenceKeyFilterWhitelist::new(["header.user-agent"]));
        assert!(accepted.include("header.user-agent"));
        assert!(accepted.include("cookie.51d_w4tl8n"));
        assert_eq!(accepted.order("cookie.51d_w4tl8n"), Some(0));
        assert!(!accepted.include("query.other"));
        assert_eq!(accepted.order("query.other"), None);
        assert_eq!(
            accepted.named_keys(),
            Some(vec!["header.user-agent".to_owned()]),
            "the answers have no names to list"
        );
    }

    #[test]
    fn strip_prefix_removes_known_prefix() {
        assert_eq!(strip_prefix("query.user-agent"), "user-agent");
        assert_eq!(strip_prefix("header.user-agent"), "user-agent");
        assert_eq!(strip_prefix("cookie.session"), "session");
        // Unknown prefix still split on the first separator.
        assert_eq!(strip_prefix("custom.field"), "field");
        // No separator is returned unchanged.
        assert_eq!(strip_prefix("bare"), "bare");
    }

    /// The evidence gives its keys in lowercase, so the reserved names are
    /// given here in letters it would never hold.
    #[test]
    fn reserved_names_match_in_any_letter_case() {
        for field in ["VALUES", "Resource", "LICENSE", "Licence", "values"] {
            assert!(is_reserved_field(field), "{field} is reserved");
        }
        for field in ["Value", "x-values", "licenses", "resources"] {
            assert!(!is_reserved_field(field), "{field} is not reserved");
        }
    }

    /// As for the reserved names, the web request key is given here in
    /// letters the evidence would never hold.
    #[test]
    fn the_web_request_key_matches_in_any_letter_case() {
        for key in [
            "SERVER.Http-Request",
            "Server.HTTP-REQUEST",
            "server.http-request",
        ] {
            assert!(is_web_request_key(key), "{key} is the web request key");
        }
        for key in [
            "server.http-requests",
            "header.http-request",
            "http-request",
        ] {
            assert!(!is_web_request_key(key), "{key} is not the web request key");
        }
    }

    /// As for the reserved names, the keys are given here in letters the
    /// evidence would never hold.
    #[test]
    fn what_a_request_leaves_out_matches_in_any_letter_case() {
        let used =
            EvidenceKeyFilterWhitelist::new(["query.id.email", "query.tac", "query.signature"]);
        for key in [
            "Header.COOKIE",
            "Cookie.Session",
            "SERVER.Request-Path",
            "Request-QUERY",
            "Header.ID.Email",
            "ID.Salt",
            "Query.Password",
            "Server.HTTP-Request",
            "Query.Signature",
            "Header.Request-METHOD",
            "Header.AUTHORIZATION",
            "Header.Proxy-Authorization",
        ] {
            assert!(!is_sent(key, &used), "{key} is left out");
        }
        for key in [
            "Cookie.51d_ProfileIds",
            "Query.51D_BT7",
            "Query.TAC",
            "Query.ID.EMAIL",
            "Header.X-Test",
            "Server.Request-Method",
        ] {
            assert!(is_sent(key, &used), "{key} is sent");
        }
    }

    use crate::state::EvidenceKeyEntry;

    /// A resolved state with a few accepted evidence keys, so a built engine
    /// needs no discovery fetch. The keys cover the ones the content test uses.
    fn sample_state() -> CloudEngineState {
        CloudEngineState {
            evidence_keys: ["header.user-agent", "query.user-agent", "server.host"]
                .into_iter()
                .map(|key| EvidenceKeyEntry {
                    key: key.to_owned(),
                    order: 0,
                })
                .collect(),
            accessible_properties: LicensedProducts::default(),
        }
    }

    fn engine_with_dummy_client() -> CloudRequestEngine {
        struct Dummy;
        impl CloudHttpClient for Dummy {
            fn send(
                &self,
                _request: &CloudHttpRequest,
            ) -> std::result::Result<crate::http::CloudHttpResponse, String> {
                Err("not used".to_owned())
            }
        }
        // A supplied state means the builder makes no discovery call, so the
        // dummy client (which would error) is never used during build.
        CloudRequestEngine::builder()
            .resource_key("rk")
            .http_client(Arc::new(Dummy))
            .set_state(sample_state())
            .build()
            .unwrap()
    }

    #[test]
    fn a_recovery_period_too_long_to_hold_is_held_at_100_years() {
        let longest = Duration::from_secs_f64(RECOVERY_SECONDS_MAX);
        for seconds in [f64::INFINITY, f64::MAX, 1e300, 1e20, RECOVERY_SECONDS_MAX] {
            let builder = CloudRequestEngine::builder()
                .failures_to_enter_recovery(1)
                .recovery_seconds(seconds);
            assert_eq!(builder.recovery, longest, "{seconds}");
            let gate = RecoveryGate::new(RecoveryConfig {
                failures_to_enter_recovery: builder.failures_to_enter_recovery,
                window: builder.failures_window,
                recovery: builder.recovery,
            });
            let now = Instant::now();
            gate.record_failure_at(now);
            assert!(gate.is_recovering_at(now), "{seconds}");
        }
        for seconds in [f64::NAN, f64::NEG_INFINITY, -1.0, 0.0] {
            let builder = CloudRequestEngine::builder().recovery_seconds(seconds);
            assert_eq!(builder.recovery, Duration::ZERO, "{seconds}");
        }
        let builder = CloudRequestEngine::builder().recovery_seconds(2.5);
        assert_eq!(builder.recovery, Duration::from_millis(2500));
    }

    /// The configuration error message from a build that was expected to fail.
    fn refusal(result: Result<CloudRequestEngine>) -> String {
        match result {
            Err(Error::PipelineConfiguration { message, .. }) => message,
            Ok(_) => panic!("expected a configuration error, but the build succeeded"),
            Err(other) => panic!("expected a configuration error, got {other:?}"),
        }
    }

    #[test]
    fn build_requires_a_credential() {
        // Neither credential leaves nothing to authenticate with, so the build
        // fails before it looks at a transport or an endpoint.
        let message = refusal(CloudRequestEngine::builder().build());
        assert!(
            message.contains("needs a credential") && message.contains("resource_key(.."),
            "the message should name the settings to change, got {message}"
        );
    }

    #[test]
    fn no_credential_refusal_explains_why_it_cannot_work() {
        // cloud-request-engine.md line 171: "The error raised MUST explain why
        // the combination cannot work rather than restating the rule." The
        // table's reason for neither key is that there is nothing to
        // authenticate with and the cloud service answers 401.
        let message = refusal(CloudRequestEngine::builder().build());
        assert!(
            message.contains("nothing to authenticate"),
            "the message should say there is nothing to authenticate with, got {message}"
        );
        assert!(
            message.contains("401"),
            "the message should say the cloud service answers 401, got {message}"
        );
    }

    #[test]
    fn both_credentials_build_an_engine() {
        // A license key alongside a resource key is accepted and both keys are
        // sent. With no property list the license key adds no property.
        let engine = CloudRequestEngine::builder()
            .resource_key("rk")
            .license_key("lk")
            .http_client(Arc::new(NoopClient))
            .set_state(sample_state())
            .build()
            .unwrap();
        assert_eq!(engine.resource_key(), Some("rk"));
        assert!(engine.values().is_empty());
    }

    #[test]
    fn build_refuses_a_license_key_without_a_property_list() {
        // The cloud service answers 400 to every such request, so the engine is
        // refused at build time rather than failing in service.
        let message = refusal(
            CloudRequestEngine::builder()
                .license_key("lk")
                .http_client(Arc::new(NoopClient))
                .set_state(sample_state())
                .build(),
        );
        assert!(
            message.contains("license key and no property list") && message.contains("values(.."),
            "the message should point at values(..), got {message}"
        );
    }

    #[test]
    fn a_name_left_out_beside_a_resource_key_alone_is_reported_as_unknown() {
        // Beside a resource key alone a listed property no license grants
        // comes back null with its reason, so a name left out of the answer is
        // one the service does not know, and the warning says so rather than
        // pointing at a license key that was never given.
        let engine = CloudRequestEngine::builder()
            .resource_key("rk")
            .values(["device.ismobile", "device.nosuchproperty"])
            .http_client(Arc::new(NoopClient))
            .set_state(sample_state())
            .build()
            .expect("a resource key and a list build");
        let warning = engine
            .missing_values_warning(r#"{"device":{"ismobile":true}}"#)
            .expect("the unknown name is reported");
        assert!(
            warning.contains("device.nosuchproperty") && !warning.contains("device.ismobile"),
            "{warning}"
        );
        assert!(
            warning.contains("not a property the cloud service knows")
                && !warning.contains("entitlement matter"),
            "{warning}"
        );
    }

    #[test]
    fn a_resource_key_and_a_property_list_build_without_a_license_key() {
        // The service adds the listed properties to those the resource key
        // carries, so the list is sent with the resource key alone too.
        let engine = CloudRequestEngine::builder()
            .resource_key("rk")
            .values(["device.hardwarevendor"])
            .http_client(Arc::new(NoopClient))
            .set_state(sample_state())
            .build()
            .expect("a resource key and a list build");
        let pipeline = fiftyone_pipeline_core::Pipeline::builder()
            .add_element(Arc::new(engine_with_dummy_client()))
            .suppress_process_exceptions(true)
            .build()
            .unwrap();
        let data = pipeline.create_flow_data_with(
            Evidence::builder()
                .add("header.user-agent", "header-ua")
                .build(),
        );
        let form = engine.build_content(&data, data.evidence(), FormEvidence::All);
        assert_eq!(form[0], ("resource".to_owned(), "rk".to_owned()));
        assert_eq!(
            form[1],
            ("values".to_owned(), "device.hardwarevendor".to_owned())
        );
    }

    #[test]
    fn a_resource_key_a_license_key_and_a_property_list_build_and_are_all_sent() {
        // The license key grants the listed properties it covers, on top of
        // those the resource key carries, so all three go in the request.
        let engine = CloudRequestEngine::builder()
            .resource_key("rk")
            .license_key("lk")
            .values(["device.hardwarevendor", "device.ismobile"])
            .http_client(Arc::new(NoopClient))
            .set_state(sample_state())
            .build()
            .expect("a resource key, a license key and a list build");
        assert_eq!(engine.resource_key(), Some("rk"));
        assert_eq!(
            engine.values(),
            ["device.hardwarevendor", "device.ismobile"]
        );
        let pipeline = fiftyone_pipeline_core::Pipeline::builder()
            .add_element(Arc::new(engine_with_dummy_client()))
            .suppress_process_exceptions(true)
            .build()
            .unwrap();
        let data = pipeline.create_flow_data_with(
            Evidence::builder()
                .add("header.user-agent", "header-ua")
                .build(),
        );
        let form = engine.build_content(&data, data.evidence(), FormEvidence::All);
        assert_eq!(form[0], ("resource".to_owned(), "rk".to_owned()));
        assert_eq!(form[1], ("license".to_owned(), "lk".to_owned()));
        assert_eq!(
            form[2],
            (
                "values".to_owned(),
                "device.hardwarevendor,device.ismobile".to_owned()
            )
        );
    }

    #[test]
    fn blank_credentials_and_property_names_count_as_absent() {
        // A key read from an environment variable or a config file can arrive
        // empty or as whitespace, which is not a credential.
        for blank in ["", "   ", "\n"] {
            let message = refusal(CloudRequestEngine::builder().resource_key(blank).build());
            assert!(
                message.contains("needs a credential"),
                "a blank resource key should not count as one, got {message}"
            );
        }
        // The same for a property list of nothing but blanks, which names no
        // property for the license key to be answered on.
        let message = refusal(
            CloudRequestEngine::builder()
                .license_key("lk")
                .values(["", "  "])
                .build(),
        );
        assert!(
            message.contains("no property list"),
            "a blank property list should not count as one, got {message}"
        );
        // A credential with a stray newline is trimmed rather than refused, and
        // reaches the request without it.
        let engine = CloudRequestEngine::builder()
            .resource_key(" rk\n")
            .http_client(Arc::new(NoopClient))
            .set_state(sample_state())
            .build()
            .unwrap();
        assert_eq!(engine.resource_key(), Some("rk"));
    }

    #[test]
    fn a_license_key_and_a_property_list_build_an_engine() {
        let engine = CloudRequestEngine::builder()
            .license_key("lk")
            .values(["device.ismobile", " device.iscrawler "])
            .http_client(Arc::new(NoopClient))
            .set_state(sample_state())
            .build()
            .unwrap();
        assert_eq!(engine.resource_key(), None);
        // Each name is trimmed, so a list written across several lines in a
        // config file reaches the service as the service expects it.
        assert_eq!(engine.values(), ["device.ismobile", "device.iscrawler"]);
    }

    #[test]
    fn response_carries_ignores_case_and_counts_a_null_property() {
        // The service lowercases both parts of the name in its answer whatever
        // the caller wrote, so a caller's casing must not read as missing.
        let body: serde_json::Value = serde_json::from_str(
            r#"{"device":{"ismobile":true},
                "location":{"country":null,
                            "countrynullreason":"needs JavaScript evidence"},
                "javascriptProperties":["device.javascript"]}"#,
        )
        .unwrap();
        assert!(response_carries(&body, "device.ismobile"));
        assert!(response_carries(&body, "Device.IsMobile"));
        // Present but null is an answer, because the reason beside it says why.
        assert!(response_carries(&body, "location.country"));
        assert!(!response_carries(&body, "device.iscrawler"));
        assert!(!response_carries(&body, "ip.registeredcountry"));
        // A name with no product part cannot be looked up in the response, and
        // a product that is not an object carries no properties.
        assert!(!response_carries(&body, "ismobile"));
        assert!(!response_carries(&body, "javascriptProperties.device"));
    }

    #[test]
    fn a_body_with_the_browser_tests_or_a_sealed_value_is_for_one_visitor() {
        let unread = |body: &str| made_for_one_visitor(body, None);
        // No accessible Properties have been read and the responses list no
        // JavaScript Properties. Any browserderived Property counts here.
        assert!(unread(
            r#"{"device":{},"browserderived":{"q7hx2bjavascript":"run()"}}"#
        ));
        assert!(unread(r#"{"BrowserDerived":{"Q7Hx2bJavaScript":"run()"}}"#));
        assert!(unread(
            r#"{"derived":{"humanconfidence":"sealed","humanconfidencesource":"Active"}}"#
        ));
        assert!(unread(
            r#"{"Derived":{"HumanConfidence":"sealed","HumanConfidenceSource":"Passive"}}"#
        ));
        assert!(unread(
            r#"{"derived":{"humanconfidence":"x9Qk2.sealed","humanconfidencesource":"Passive"}}"#
        ));
        assert!(unread(r#"{"fodid":{"idprobglobal":"x"}}"#));
        assert!(unread("not json"));
        assert!(!unread(
            r#"{"derived":{"humanconfidence":"Medium","humanconfidencesource":"Passive"}}"#
        ));
        assert!(!unread(
            r#"{"derived":{"humanconfidence":"High","humanconfidencesource":"Active"}}"#
        ));
        for value in ["HIGH", "high"] {
            let body = format!(r#"{{"derived":{{"humanconfidence":"{value}"}}}}"#);
            assert!(!unread(&body), "{value}");
        }
        for value in ["Unknown", "unknown"] {
            let body = format!(r#"{{"derived":{{"humanconfidence":"{value}"}}}}"#);
            assert!(unread(&body), "{value}");
        }
        assert!(!unread(
            r#"{"derived":{"humanconfidence":null,"humanconfidencenullreason":"none"}}"#
        ));
        assert!(!unread(r#"{"derived":{"humanconfidence":" "}}"#));
        assert!(!unread(
            r#"{"browserderived":{"q7hx2bjavascript":"","q7hx2bjavascriptnullreason":"off"}}"#
        ));
        assert!(!unread(r#"{"browserderived":{"q7hx2bjavascript":null}}"#));
        assert!(!unread(r#"{"device":{"ismobile":true}}"#));
    }

    /// Accessible Properties with a `browserderived` product that lists
    /// each name and its type.
    fn accessible(properties: &[(&str, &str)]) -> LicensedProducts {
        let properties: Vec<String> = properties
            .iter()
            .map(|(name, value_type)| format!(r#"{{"Name":"{name}","Type":"{value_type}"}}"#))
            .collect();
        LicensedProducts::parse(&format!(
            r#"{{"Products":{{"browserderived":{{"Properties":[{}]}}}}}}"#,
            properties.join(",")
        ))
        .unwrap()
    }

    #[test]
    fn a_body_with_a_javascript_property_of_browserderived_is_for_one_visitor() {
        let typed = accessible(&[("Q7Hx2b", "JavaScript"), ("W4tLabel", "String")]);
        let untyped = accessible(&[]);
        // The accessible Properties say text, which leaves
        // javascriptProperties as the only way to make it JavaScript.
        let text_typed = accessible(&[("K2Mz9P", "String"), ("W4tLabel", "String")]);
        // The type comes from the accessible Properties alone, where the
        // name is in a different letter case from the response.
        assert!(made_for_one_visitor(
            r#"{"browserderived":{"Q7HX2B":"run()"}}"#,
            Some(&typed)
        ));
        // Listed in the response's javascriptProperties and nowhere else.
        assert!(made_for_one_visitor(
            r#"{"browserderived":{"k2mz9p":"run()","w4tlabel":"x"},
                "javascriptProperties":["browserderived.k2mz9p"]}"#,
            Some(&text_typed)
        ));
        // Same again, with javascriptProperties in a different letter case.
        assert!(made_for_one_visitor(
            r#"{"browserderived":{"k2mz9p":"run()"},
                "javascriptProperties":["BrowserDerived.K2Mz9P"]}"#,
            Some(&text_typed)
        ));
        // No type in the accessible Properties, and no javascriptProperties
        // in the response.
        assert!(made_for_one_visitor(
            r#"{"browserderived":{"k2mz9p":"run()"}}"#,
            Some(&untyped)
        ));
        // Text in the accessible Properties, and not listed anywhere.
        assert!(!made_for_one_visitor(
            r#"{"browserderived":{"w4tlabel":"x"}}"#,
            Some(&typed)
        ));
        // The one Property javascriptProperties lists is a different one,
        // and it is empty.
        assert!(!made_for_one_visitor(
            r#"{"browserderived":{"k2mz9p":"x","q7hx2bjavascript":""},
                "javascriptProperties":["browserderived.q7hx2bjavascript"]}"#,
            Some(&untyped)
        ));
        // A JavaScript Property on another element is not a browser test.
        assert!(!made_for_one_visitor(
            r#"{"device":{"q7hx2bjavascript":"run()"},
                "javascriptProperties":["device.q7hx2bjavascript"]}"#,
            Some(&typed)
        ));
    }

    #[test]
    fn a_sealed_result_is_text_that_is_none_of_the_three_values() {
        for value in [
            "High", "Medium", "Low", "HIGH", "high", "mEdIuM", "lOW", "", " ",
        ] {
            assert!(!is_sealed_human_confidence(value), "{value:?}");
        }
        for value in ["x9Qk2.sealed", "Unknown", "unknown", "Highly", "None"] {
            assert!(is_sealed_human_confidence(value), "{value:?}");
        }
    }

    #[test]
    fn carries_identifier_finds_the_member_in_any_case() {
        assert!(carries_identifier(
            r#"{"device":{"ismobile":true},"fodid":{"idrandglobal":"x"}}"#
        ));
        assert!(carries_identifier(r#"{"FODid":{"idprobglobal":null}}"#));
        // A member of another product that merely mentions the name is not one.
        assert!(!carries_identifier(
            r#"{"device":{"ismobile":true,"fodid":"text"},"javascriptProperties":[]}"#
        ));
        assert!(!carries_identifier(r#"{"device":{"ismobile":true}}"#));
        // What cannot be read as an object cannot be checked, so it is not shared.
        assert!(carries_identifier("[]"));
        assert!(carries_identifier("not json"));
    }

    #[cfg(not(feature = "reqwest-client"))]
    #[test]
    fn build_without_client_errors_when_reqwest_disabled() {
        // With the reqwest-client feature off and no CloudHttpClient supplied,
        // the builder must fail clearly rather than silently falling back to
        // reqwest.
        match CloudRequestEngine::builder().resource_key("rk").build() {
            Err(Error::PipelineConfiguration { .. }) => {}
            Ok(_) => panic!("expected a configuration error without a client"),
            Err(other) => panic!("unexpected error {other:?}"),
        }
    }

    #[cfg(feature = "reqwest-client")]
    #[test]
    fn build_uses_builtin_client_when_reqwest_enabled() {
        // With the feature on and no client supplied, the built-in reqwest client
        // is constructed and the engine builds. A supplied state keeps the build
        // offline (no discovery fetch), so the test does not touch the network.
        assert!(
            CloudRequestEngine::builder()
                .resource_key("rk")
                .set_state(sample_state())
                .build()
                .is_ok(),
            "the built-in reqwest client should be used when no client is supplied"
        );
    }

    /// With no endpoint given to the builder, the base is the one the
    /// environment names, or else the default. The variable is left as the
    /// environment has it, because tests/endpoint_variable.rs is the one
    /// test binary that sets and clears it.
    #[test]
    fn with_no_endpoint_given_the_environment_or_the_default_is_used() {
        let base =
            endpoint_from_environment().unwrap_or_else(|| constants::CLOUD_URI_DEFAULT.to_owned());
        let separator = if base.ends_with('/') { "" } else { "/" };
        let engine = engine_with_dummy_client();
        assert_eq!(engine.data_endpoint(), format!("{base}{separator}json"));
    }

    #[test]
    fn custom_base_endpoint_adds_trailing_slash() {
        let engine = CloudRequestEngine::builder()
            .resource_key("rk")
            .endpoint("https://example.test/api")
            .http_client(Arc::new(NoopClient))
            .set_state(sample_state())
            .build()
            .unwrap();
        assert_eq!(engine.data_endpoint(), "https://example.test/api/json");
        assert_eq!(
            engine.endpoints.properties,
            "https://example.test/api/accessibleproperties"
        );
        assert_eq!(
            engine.endpoints.evidence_keys,
            "https://example.test/api/evidencekeys"
        );
    }

    struct NoopClient;
    impl CloudHttpClient for NoopClient {
        fn send(
            &self,
            _request: &CloudHttpRequest,
        ) -> std::result::Result<crate::http::CloudHttpResponse, String> {
            Err("noop".to_owned())
        }
    }

    #[test]
    fn content_strips_prefixes_and_applies_precedence() {
        let engine = engine_with_dummy_client();
        // Build a flow data through a pipeline so the evidence is set.
        let pipeline = fiftyone_pipeline_core::Pipeline::builder()
            .add_element(Arc::new(engine_with_dummy_client()))
            .suppress_process_exceptions(true)
            .build()
            .unwrap();
        let data = pipeline.create_flow_data_with(
            Evidence::builder()
                .add("header.user-agent", "header-ua")
                .add("query.user-agent", "query-ua")
                .add("server.host", "example.com")
                .build(),
        );

        let form = engine.build_content(&data, data.evidence(), FormEvidence::All);
        // Resource key leads.
        assert_eq!(form[0], ("resource".to_owned(), "rk".to_owned()));
        // user-agent is present once, with the query value winning over header.
        let ua: Vec<&String> = form
            .iter()
            .filter(|(k, _)| k == "user-agent")
            .map(|(_, v)| v)
            .collect();
        assert_eq!(ua.len(), 1, "deduplicated to one user-agent");
        assert_eq!(ua[0], "query-ua", "query precedence wins");
        // The server.host value is stripped to `host`.
        assert!(form.iter().any(|(k, v)| k == "host" && v == "example.com"));
    }
}
