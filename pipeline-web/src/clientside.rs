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

//! The client-side endpoint logic.
//!
//! This is the framework-neutral client-side property service. It turns a
//! processed [`fiftyone_pipeline_core::FlowData`] into a
//! [`crate::WebResponse`] for the two client-side endpoints:
//!
//! - [`serve_javascript`] renders the JavaScript include produced by the
//!   JavaScript builder element, served by default at
//!   [`fiftyone_pipeline_core::constants::DEFAULT_CORE_JS_ENDPOINT`].
//! - [`serve_json`] renders the JSON produced by the JSON builder element,
//!   served by default at
//!   [`fiftyone_pipeline_core::constants::DEFAULT_JSON_ENDPOINT`].
//!
//! Before either, [`serve_if_none_match`] answers a request whose
//! `If-None-Match` matches, from a flow data that holds the request's
//! evidence and has not been processed, so such a request is never processed,
//! as the web integration specification requires following
//! [RFC 9110 section 13.2.1](https://www.rfc-editor.org/rfc/rfc9110#section-13.2.1).
//!
//! The three functions apply the same caching and CORS rules, described on
//! each function and realised by the shared helpers below.
//!
//! # The exact response contract
//!
//! For a non-conditional request both endpoints return `200 OK` with:
//!
//! - `Content-Type`: `application/x-javascript` (JS) or `application/json`
//!   (JSON).
//! - `Content-Length`: the UTF-8 byte length of the body.
//! - `Cache-Control`: `private, max-age=1800` when the flow data recorded no
//!   processing errors, the builder's data was there, every element knows the
//!   evidence keys it accepts, and the evidence holds every value of the
//!   request whose key one accepts. [`EndpointOptions::with_max_age_seconds`]
//!   gives another `max-age` in place of 1800. Otherwise it is
//!   `private, no-cache`. That response carries no `ETag`, so a browser that
//!   kept it fetches it again in full rather than having it confirmed by a
//!   `304`.
//! - `Vary`: the comma-joined list of HTTP-header evidence keys in the
//!   evidence-key whitelist [`EndpointOptions::current_vary_whitelist`] gives,
//!   with the `header.` prefix stripped and the names de-duplicated
//!   case-insensitively. Omitted when the list is empty or there is none.
//! - `ETag`: a weak entity tag, `W/"<16 hex digits>"`, holding a digest of
//!   the cache key the evidence the request supplied produces under the
//!   pipeline filter, before any element adds a value, the same in every
//!   process running the same build. The digest is opaque and non-portable
//!   (see [`compute_etag`]). The tag is weak because
//!   it stands for the evidence, and the content for the same evidence changes
//!   when a data file is refreshed
//!   ([RFC 9110 section 8.8.3](https://www.rfc-editor.org/rfc/rfc9110#section-8.8.3)).
//! - `Access-Control-Allow-Origin`: the request `Origin` header echoed back,
//!   but only when an origin is present and is not the literal string `null`.
//!
//! When the request's `If-None-Match` field is exactly `*`, or is a list of
//! entity tags one of which matches the computed `ETag` under the weak
//! comparison
//! ([RFC 9110 section 8.8.3.2](https://www.rfc-editor.org/rfc/rfc9110#section-8.8.3.2)),
//! meaning the quoted parts are equal with or without `W/` on either, both
//! endpoints instead return `304 Not Modified` with an empty body and the
//! `Cache-Control`, `Vary`, `ETag` and `Access-Control-Allow-Origin` fields
//! a `200` carries when processing records no errors, as
//! [RFC 9110 section 15.4.5](https://www.rfc-editor.org/rfc/rfc9110#section-15.4.5)
//! requires for the first three. The `ETag` depends on the evidence alone, so
//! a web integration answers such a request with [`serve_if_none_match`]
//! before the pipeline processes it, and the `304` is the same while
//! processing is failing, so a browser keeps a good response and its
//! `max-age` through an outage. Nothing below is logged or built for a `304`.
//! There is no `304` while an element does not know the evidence keys it
//! accepts, or where the evidence lacks an accepted value of the request,
//! because the `ETag` then does not stand for the whole request.
//! A field that is neither, such as one with `*` among tags or a
//! member that is not an entity tag, gets the `200`, as
//! [RFC 9110 section 13.1.2](https://www.rfc-editor.org/rfc/rfc9110#section-13.1.2)
//! says. The field is every `If-None-Match` line of the request, joined with
//! commas (see [`crate::RequestData::if_none_match`]).
//!
//! A `304` answers `GET` or `HEAD` only. On any other method, such as the
//! `POST` the axum adapter serves the JSON endpoint on, a matching
//! `If-None-Match` gets `412 Precondition Failed` with an empty body, as
//! [RFC 9110 section 13.1.2](https://www.rfc-editor.org/rfc/rfc9110#section-13.1.2)
//! requires, because a response to `POST` is never a `304`
//! ([section 9.3.3](https://www.rfc-editor.org/rfc/rfc9110#section-9.3.3)).
//! It carries only the `Access-Control-Allow-Origin` field, so a script on
//! another origin can read the status. The method is
//! [`crate::RequestData::method`], and a request that does not give one is
//! treated as `GET`. Nothing is logged or built for a `412` either.
//!
//! # When a builder left no data
//!
//! A builder in the pipeline can leave no data for a request, for example when
//! it failed and the pipeline suppresses errors. The endpoint then logs that
//! at error level on each such request, serves the response with
//! `private, no-cache`, and builds the body again from the flow data with the
//! builder the pipeline holds as a resource (see
//! [`fiftyone_pipeline_core::Pipeline::resource`]), used only when it is the
//! same `Arc` as the builder element, as [`crate::WebPipeline`] holds the
//! builders it runs. The JavaScript is built around the JSON builder's
//! output, itself built again if that builder left no data too. When only the
//! JSON builder left no data, the JavaScript builder's script holds
//! placeholder JSON, so it is treated as left out and built again too. With
//! no such resource the body is empty, and a JSON builder that left no data
//! is still logged after the JavaScript builder. A pipeline without the
//! builder serves an empty body and logs nothing. The builder is the element
//! whose data key is the builder's, compared ignoring case, as
//! [`crate::WebPipeline`] compares it when it decides which builders to add.
//!
//! # Where the `Vary` whitelist comes from
//!
//! The [`crate::WebPipeline`] builder collects the header keys every element
//! names through its evidence key filter, and the adapter serves the endpoints
//! with [`crate::WebPipeline::endpoint_options`], which takes that list at each
//! response. An element can still be learning its accepted evidence after the
//! pipeline is built, as the cloud request engine is after a transient
//! discovery failure, so the list is collected again once every element's
//! filter is complete, and again after a data file refresh replaces the keys
//! an engine accepts (see [`crate::WebPipeline::vary_whitelist`]). An adapter
//! with its own view of the headers that change the result can pass a
//! different list to [`EndpointOptions::new`].

use std::any::Any;
use std::hash::{BuildHasher, Hash, Hasher};
use std::ops::Deref;
use std::panic::{RefUnwindSafe, UnwindSafe};
use std::sync::Arc;

use ahash::RandomState;
use fiftyone_javascript_builder::{
    JavaScriptBuilderElement, JAVASCRIPT_BUILDER_DATA_KEY, JAVASCRIPT_BUILDER_ELEMENT_DATA_KEY,
};
use fiftyone_json_builder::{
    JsonBuilderElement, JSON_BUILDER_DATA_KEY, JSON_BUILDER_ELEMENT_DATA_KEY,
};
use fiftyone_pipeline_core::constants::EVIDENCE_HTTP_HEADER_PREFIX;
use fiftyone_pipeline_core::{EvidenceKeyFilter, EvidenceKeyFilterWhitelist, FlowData};

use crate::pipeline::{position, VaryList};
use crate::request::RequestData;
use crate::response::WebResponse;

/// The `Content-Type` used for the JavaScript endpoint, `application/x-javascript`.
pub const CONTENT_TYPE_JAVASCRIPT: &str = "application/x-javascript";

/// The `Content-Type` used for the JSON endpoint.
pub const CONTENT_TYPE_JSON: &str = "application/json";

/// The `max-age`, in seconds, of a response the client may reuse, unless
/// [`EndpointOptions::with_max_age_seconds`] or
/// [`crate::WebPipeline::with_client_side_max_age_seconds`] gives another.
/// It is 30 minutes.
pub const DEFAULT_MAX_AGE_SECONDS: u32 = 1800;

/// The `Cache-Control` value used when processing recorded no errors, the
/// builder whose output the endpoint serves left its data, and the evidence
/// holds every value of the request that an element accepts, with the default
/// `max-age`.
///
/// `private` so shared caches (proxies) do not store the per-device result, and
/// `max-age=1800` ([`DEFAULT_MAX_AGE_SECONDS`]) so the client may reuse it for
/// half an hour. A configured `max-age` takes the place of 1800.
pub const CACHE_CONTROL_CACHEABLE: &str = "private, max-age=1800";

/// The `Cache-Control` value used when processing recorded one or more errors,
/// the builder whose output the endpoint serves left no data, the evidence
/// lacks a value of the request that an element accepts, or an element does not
/// know yet which it accepts.
///
/// `private` keeps shared caches (proxies) from storing a response made for
/// one device, as in [`CACHE_CONTROL_CACHEABLE`]. A browser may keep the
/// response but must ask the server before using it again, and the response
/// carries no `ETag`, so asking again always gets a full response and never a
/// `304` confirming the faulty one. The web integration specification gives
/// this value for a failed response
/// ([specifications#53](https://github.com/51Degrees/specifications/pull/53)).
pub const CACHE_CONTROL_NO_CACHE: &str = "private, no-cache";

/// The prefix that marks an entity tag as weak, which is case-sensitive
/// ([RFC 9110 section 8.8.3](https://www.rfc-editor.org/rfc/rfc9110#section-8.8.3)).
const WEAK_ETAG_PREFIX: &str = "W/";
/// The first fixed seed for the ETag hasher (see [`compute_etag`]).
const ETAG_SEED_0: u64 = 0x_51de_9e55_0000_0001;
/// The second fixed seed for the ETag hasher.
const ETAG_SEED_1: u64 = 0x_0000_0002_51de_9e55;
/// The third fixed seed for the ETag hasher.
const ETAG_SEED_2: u64 = 0x_51de_9e55_51de_9e55;
/// The fourth fixed seed for the ETag hasher.
const ETAG_SEED_3: u64 = 0x_dead_beef_51de_9e55;

/// Options shared by both client-side endpoints.
///
/// Take them from [`crate::WebPipeline::endpoint_options`] so the response
/// advertises the HTTP headers that influence the result, and the caching and
/// CORS headers are emitted. [`EndpointOptions::new`] takes a fixed list
/// instead.
#[derive(Debug, Clone, Default)]
pub struct EndpointOptions {
    /// An evidence-key whitelist whose `header.*` keys derive the `Vary`
    /// header, used in place of the pipeline's list. `None` with no pipeline
    /// list, or an empty whitelist, means no `Vary` header is emitted.
    pub vary_whitelist: Option<EvidenceKeyFilterWhitelist>,

    /// The pipeline's list, for options from
    /// [`crate::WebPipeline::endpoint_options`].
    pipeline_vary: Option<SharedVaryList>,

    /// When `true`, set by [`EndpointOptions::without_extra_headers`], the
    /// caching, `Vary`, `ETag` and CORS headers are not added (only
    /// `Content-Type` and `Content-Length` are), so an adapter can apply its
    /// own. The `If-None-Match` short circuit still applies, and its `304` or
    /// `412` carries no headers. `false` by default.
    suppress_extra_headers: bool,

    /// The `max-age` of a response the client may reuse, set by
    /// [`EndpointOptions::with_max_age_seconds`]. `None` gives
    /// [`DEFAULT_MAX_AGE_SECONDS`].
    max_age_seconds: Option<u32>,
}

/// A pipeline's shared `Vary` list that keeps [`EndpointOptions`]
/// `UnwindSafe` and `RefUnwindSafe`.
///
/// The options only read the list's whitelists, each of which is added whole
/// and never changed.
#[derive(Debug, Clone)]
struct SharedVaryList(Arc<VaryList>);

impl UnwindSafe for SharedVaryList {}
impl RefUnwindSafe for SharedVaryList {}

impl Deref for SharedVaryList {
    type Target = VaryList;

    fn deref(&self) -> &VaryList {
        &self.0
    }
}

impl EndpointOptions {
    /// Create options with the given `Vary` whitelist and the caching/CORS
    /// headers enabled.
    pub fn new(vary_whitelist: EvidenceKeyFilterWhitelist) -> Self {
        EndpointOptions {
            vary_whitelist: Some(vary_whitelist),
            pipeline_vary: None,
            suppress_extra_headers: false,
            max_age_seconds: None,
        }
    }

    /// Options taking the `Vary` header from a pipeline's list, with the
    /// caching/CORS headers enabled.
    pub(crate) fn from_vary_list(list: Arc<VaryList>) -> Self {
        EndpointOptions {
            vary_whitelist: None,
            pipeline_vary: Some(SharedVaryList(list)),
            suppress_extra_headers: false,
            max_age_seconds: None,
        }
    }

    /// Set the `max-age`, in seconds, of the `Cache-Control` header of a
    /// response the client may reuse, and of the `304` that confirms one.
    /// Returns `self` for chaining. A shorter time limits how long a client
    /// keeps a value that changes, such as a location found by JavaScript.
    pub fn with_max_age_seconds(mut self, seconds: u32) -> Self {
        self.max_age_seconds = Some(seconds);
        self
    }

    /// The `max-age`, in seconds, of a response the client may reuse, being
    /// [`DEFAULT_MAX_AGE_SECONDS`] unless
    /// [`EndpointOptions::with_max_age_seconds`] gave another.
    pub fn max_age_seconds(&self) -> u32 {
        self.max_age_seconds.unwrap_or(DEFAULT_MAX_AGE_SECONDS)
    }

    /// The whitelist the next response's `Vary` header is derived from, being
    /// [`EndpointOptions::vary_whitelist`] when set, otherwise the pipeline's
    /// list for options from [`crate::WebPipeline::endpoint_options`].
    pub fn current_vary_whitelist(&self) -> Option<&EvidenceKeyFilterWhitelist> {
        self.vary_whitelist
            .as_ref()
            .or_else(|| self.pipeline_vary.as_deref().map(VaryList::whitelist))
    }

    /// Disable the caching, `Vary`, `ETag` and CORS headers. Returns `self` for
    /// chaining.
    pub fn without_extra_headers(mut self) -> Self {
        self.suppress_extra_headers = true;
        self
    }
}

/// Answer a request to either client-side endpoint whose `If-None-Match`
/// matches its `ETag`, before the pipeline processes it.
///
/// `flow_data` holds the request's evidence and need not have been processed,
/// because the `ETag` is worked out from the evidence as the request supplied
/// it. Returns `None` when the request has no `If-None-Match`, when it does not
/// match, or when the evidence may lack a value of the request that an element
/// accepts, and the caller then processes the flow data and calls
/// [`serve_javascript`] or [`serve_json`]. Otherwise it returns, without
/// processing anything, a `304 Not Modified` to a `GET` or `HEAD` with no body
/// and the `Cache-Control`, `Vary`, `ETag` and CORS headers a `200` carries
/// when processing records no errors, or a `412 Precondition Failed` to any
/// other method with only the CORS header, as
/// [RFC 9110 section 13.1.2](https://www.rfc-editor.org/rfc/rfc9110#section-13.1.2)
/// requires. With [`EndpointOptions::without_extra_headers`] either carries
/// no headers.
///
/// Evidence from [`crate::build_evidence`] carries the web request, which is
/// what it is compared with. Evidence built by hand has no web request in it,
/// so it counts as holding every value.
pub fn serve_if_none_match(
    flow_data: &FlowData,
    request: &dyn RequestData,
    options: &EndpointOptions,
) -> Option<WebResponse> {
    // A request with no If-None-Match needs none of the work below.
    request.if_none_match()?;
    if !holds_every_accepted_value(flow_data) {
        return None;
    }
    let etag = compute_etag(flow_data, flow_data.evidence_key_filter());
    matched_response(request, &etag, options)
}

/// The `304` or `412` for a request whose `If-None-Match` matches `etag`, or
/// `None` when it has none or it does not match.
fn matched_response(
    request: &dyn RequestData,
    etag: &str,
    options: &EndpointOptions,
) -> Option<WebResponse> {
    let matched = request
        .if_none_match()
        .is_some_and(|if_none_match| etag_matches(&if_none_match, etag));
    if !matched {
        return None;
    }

    // A matching validator on a method other than GET or HEAD fails the
    // precondition (RFC 9110 section 13.1.2).
    if !is_get_or_head(request) {
        let headers = if options.suppress_extra_headers {
            Vec::new()
        } else {
            access_control_allow_origin(request)
                .map(|origin| ("Access-Control-Allow-Origin".to_owned(), origin))
                .into_iter()
                .collect()
        };
        return Some(WebResponse {
            headers,
            ..WebResponse::precondition_failed()
        });
    }

    // The request is not processed, so the 304 carries the headers of a 200
    // whose processing records no errors, whatever processing would do now.
    let headers = if options.suppress_extra_headers {
        Vec::new()
    } else {
        extra_headers(request, true, etag, options)
    };
    Some(WebResponse {
        headers,
        ..WebResponse::not_modified()
    })
}

/// Serve the generated client-side JavaScript for a processed flow data.
///
/// The body is the JavaScript produced by the JavaScript builder element (its
/// element data under
/// [`fiftyone_javascript_builder::JAVASCRIPT_BUILDER_DATA_KEY`]). If that element
/// left no data the body is built again as the module documentation describes,
/// and if the pipeline has no such element the body is empty. The response uses
/// the [`CONTENT_TYPE_JAVASCRIPT`] content type and, unless
/// [`EndpointOptions::without_extra_headers`] was used, the shared caching and
/// CORS headers described in the module documentation.
///
/// `request` supplies the conditional-request (`If-None-Match`) and `Origin`
/// headers and the method. A web integration calls [`serve_if_none_match`]
/// before processing, so a request whose `If-None-Match` matches is not
/// processed. One that reaches this function anyway gets the same answer.
///
/// Evidence built by hand, rather than with [`crate::build_evidence`], has no
/// web request in it, so it counts as holding every value of the request.
pub fn serve_javascript(
    flow_data: &FlowData,
    request: &dyn RequestData,
    options: &EndpointOptions,
) -> WebResponse {
    let left_no_data = javascript_left_no_data(flow_data);
    build_response(
        flow_data,
        request,
        left_no_data,
        || javascript_body(flow_data, left_no_data),
        CONTENT_TYPE_JAVASCRIPT,
        options,
    )
}

/// Serve the generated JSON for a processed flow data.
///
/// The body is the JSON produced by the JSON builder element (its element data
/// under [`fiftyone_json_builder::JSON_BUILDER_DATA_KEY`], the `json` property).
/// If that element left no data the body is built again as the module
/// documentation describes, and if the pipeline has no such element the body
/// is empty. The response uses the
/// [`CONTENT_TYPE_JSON`] content type and the shared caching and CORS headers
/// described in the module documentation. As with the JavaScript endpoint, a
/// web integration calls [`serve_if_none_match`] before processing, and a
/// request whose `If-None-Match` matches that reaches this function anyway
/// gets the same answer. Evidence built by hand counts as holding every value
/// of the request here too.
pub fn serve_json(
    flow_data: &FlowData,
    request: &dyn RequestData,
    options: &EndpointOptions,
) -> WebResponse {
    let left_no_data = json_left_no_data(flow_data);
    build_response(
        flow_data,
        request,
        left_no_data,
        || json_body(flow_data, left_no_data),
        CONTENT_TYPE_JSON,
        options,
    )
}

/// True when the JavaScript builder left no data, or the JSON builder left
/// none, because the script then holds placeholder JSON in place of the
/// properties. A pipeline without the JavaScript builder leaves nothing out.
fn javascript_left_no_data(flow_data: &FlowData) -> bool {
    match flow_data.get(JAVASCRIPT_BUILDER_DATA_KEY) {
        Some(_) => json_left_no_data(flow_data),
        None => has_element(flow_data, JAVASCRIPT_BUILDER_ELEMENT_DATA_KEY),
    }
}

/// True when the pipeline has the JSON builder and it left no data.
fn json_left_no_data(flow_data: &FlowData) -> bool {
    flow_data.get(JSON_BUILDER_DATA_KEY).is_none()
        && has_element(flow_data, JSON_BUILDER_ELEMENT_DATA_KEY)
}

/// The JavaScript builder's output for the request, built again when
/// [`javascript_left_no_data`] is true. A JSON builder that left no data is
/// logged after the JavaScript builder even when the script cannot be built.
fn javascript_body(flow_data: &FlowData, left_no_data: bool) -> String {
    if !left_no_data {
        return flow_data
            .get(JAVASCRIPT_BUILDER_DATA_KEY)
            .map(|data| data.javascript().to_owned())
            .unwrap_or_default();
    }
    log_missing_data(JAVASCRIPT_BUILDER_ELEMENT_DATA_KEY);
    let json_left_no_data = json_left_no_data(flow_data);
    match held_builder::<JavaScriptBuilderElement>(flow_data, JAVASCRIPT_BUILDER_ELEMENT_DATA_KEY) {
        Some(builder) => {
            let json = json_body(flow_data, json_left_no_data);
            builder.javascript_for(flow_data, &json)
        }
        None => {
            if json_left_no_data {
                log_missing_data(JSON_BUILDER_ELEMENT_DATA_KEY);
            }
            String::new()
        }
    }
}

/// The JSON builder's output for the request, built again when
/// [`json_left_no_data`] is true.
fn json_body(flow_data: &FlowData, left_no_data: bool) -> String {
    if !left_no_data {
        return flow_data
            .get(JSON_BUILDER_DATA_KEY)
            .map(|data| data.json().to_owned())
            .unwrap_or_default();
    }
    log_missing_data(JSON_BUILDER_ELEMENT_DATA_KEY);
    held_builder::<JsonBuilderElement>(flow_data, JSON_BUILDER_ELEMENT_DATA_KEY)
        .map(|builder| builder.json_for(flow_data))
        .unwrap_or_default()
}

/// The builder the pipeline holds as a resource, when it is the same `Arc` as
/// the element with this data key, so the body is built again by the element
/// that ran, with its configuration. The key is compared ignoring case, as
/// the web pipeline compares it when it finds the builders.
fn held_builder<T: Any + Send + Sync>(flow_data: &FlowData, data_key: &str) -> Option<Arc<T>> {
    let pipeline = flow_data.pipeline();
    let elements = pipeline.flow_elements();
    let element = &elements[position(elements, data_key)?];
    let builder = pipeline.resource::<T>()?;
    std::ptr::addr_eq(Arc::as_ptr(element), Arc::as_ptr(&builder)).then_some(builder)
}

/// True if the flow data's pipeline has an element with this data key,
/// ignoring case, as the web pipeline compares it when it finds the
/// builders.
fn has_element(flow_data: &FlowData, data_key: &str) -> bool {
    position(flow_data.pipeline().flow_elements(), data_key).is_some()
}

/// Log that the builder with this data key left no data for the request.
fn log_missing_data(data_key: &str) {
    log::error!("Failed to get data from element '{data_key}', so the response is not cached.");
}

/// Build the response for either endpoint, applying the shared header rules.
/// `left_no_data` says whether a builder left no data for the request, and
/// `body` is called only when the response is a `200`.
fn build_response(
    flow_data: &FlowData,
    request: &dyn RequestData,
    left_no_data: bool,
    body: impl FnOnce() -> String,
    content_type: &str,
    options: &EndpointOptions,
) -> WebResponse {
    let etag = compute_etag(flow_data, flow_data.evidence_key_filter());
    let whole = holds_every_accepted_value(flow_data);
    if whole {
        if let Some(response) = matched_response(request, &etag, options) {
            return response;
        }
    }

    let extra = if options.suppress_extra_headers {
        Vec::new()
    } else {
        let cacheable = whole && !left_no_data && flow_data.errors().is_empty();
        extra_headers(request, cacheable, &etag, options)
    };

    let body = body();
    let mut headers: Vec<(String, String)> = Vec::with_capacity(extra.len() + 2);
    headers.push(("Content-Type".to_owned(), content_type.to_owned()));
    // String::len is the UTF-8 byte length, which is exactly the Content-Length
    // the body needs.
    headers.push(("Content-Length".to_owned(), body.len().to_string()));
    headers.extend(extra);

    WebResponse::text(body, headers)
}

/// True when every element knows the evidence keys it accepts and the evidence
/// holds every value of the web request that one accepts. An element can learn
/// its accepted keys while it processes a request, after the evidence was
/// collected, as the cloud request engine does after a transient discovery
/// failure. Evidence with no web request in it counts as holding every value.
fn holds_every_accepted_value(flow_data: &FlowData) -> bool {
    let elements = flow_data.pipeline().flow_elements();
    if !elements
        .iter()
        .all(|element| element.is_evidence_key_filter_complete())
    {
        return false;
    }
    let evidence = flow_data.supplied_evidence();
    let accepted = flow_data.evidence_key_filter();
    evidence.http_request().is_none_or(|request| {
        request
            .iter()
            .all(|(key, _)| evidence.contains_key(key) || !accepted.include(key))
    })
}

/// True when the request method is `GET` or `HEAD`, or the request does not
/// give one. Method names are case-sensitive
/// ([RFC 9110 section 9.1](https://www.rfc-editor.org/rfc/rfc9110#section-9.1)).
fn is_get_or_head(request: &dyn RequestData) -> bool {
    request
        .method()
        .is_none_or(|method| method == "GET" || method == "HEAD")
}

/// The caching, `Vary`, `ETag` and CORS headers. `cacheable` is false for a
/// `200` whose processing recorded errors, whose builder left no data or whose
/// evidence lacks an accepted value of the request, and always true for a
/// `304`.
fn extra_headers(
    request: &dyn RequestData,
    cacheable: bool,
    etag: &str,
    options: &EndpointOptions,
) -> Vec<(String, String)> {
    let mut headers = vec![(
        "Cache-Control".to_owned(),
        cache_control(cacheable, options.max_age_seconds()),
    )];

    if let Some(whitelist) = options.current_vary_whitelist() {
        let vary = vary_header(whitelist);
        if !vary.is_empty() {
            headers.push(("Vary".to_owned(), vary));
        }
    }

    // The validator stands for the evidence, not for whether processing
    // worked, so a response that is not cacheable goes without one rather
    // than being confirmed by a 304 once processing recovers.
    if cacheable {
        headers.push(("ETag".to_owned(), etag.to_owned()));
    }

    if let Some(origin) = access_control_allow_origin(request) {
        headers.push(("Access-Control-Allow-Origin".to_owned(), origin));
    }

    headers
}

/// The `Cache-Control` value for a response, with the `max-age` a response
/// the client may reuse carries.
fn cache_control(cacheable: bool, max_age_seconds: u32) -> String {
    if cacheable {
        format!("private, max-age={max_age_seconds}")
    } else {
        CACHE_CONTROL_NO_CACHE.to_owned()
    }
}

/// Derive the `Vary` header value from an evidence-key whitelist.
///
/// Every HTTP-header evidence key the whitelist accepts (a key under the
/// `header.` prefix) contributes the header name (the part after the prefix).
/// Names are de-duplicated case-insensitively keeping the first spelling seen,
/// sorted for determinism, then comma-joined. An empty string means no
/// HTTP-header evidence is used and the caller should omit the `Vary` header
/// entirely.
pub fn vary_header(whitelist: &EvidenceKeyFilterWhitelist) -> String {
    let header_prefix = format!("{EVIDENCE_HTTP_HEADER_PREFIX}.");

    let mut names: Vec<String> = Vec::new();

    for (key, _order) in whitelist.whitelist() {
        // Whitelist keys are already stored lowercased.
        if let Some(stripped) = key.strip_prefix(&header_prefix) {
            if stripped.is_empty() {
                continue;
            }
            if !names.iter().any(|s| s == stripped) {
                names.push(stripped.to_owned());
            }
        }
    }

    names.sort();
    names.join(",")
}

/// Compute the `ETag` for a flow data.
///
/// The tag is a hex digest of the deterministic [`fiftyone_pipeline_core::DataKey`]
/// the evidence the request supplied produces under the pipeline filter,
/// written as a weak entity tag, `W/"<16 hex digits>"`. The evidence is
/// [`FlowData::supplied_evidence`], without the values elements added while
/// processing, because the Sequence element adds a new session id and
/// sequence on every request, and a tag holding them would never match a
/// revalidation. It is weak because the content for the same evidence changes
/// when a data file is refreshed, so it is not a strong validator
/// ([RFC 9110 sections 8.8.1 and 8.8.3](https://www.rfc-editor.org/rfc/rfc9110#section-8.8.3)).
///
/// The digest is produced by an [`ahash::RandomState`] hasher built from the
/// four fixed seeds in this module, so the same evidence gives the same tag in
/// every process running the same build. A browser revalidates against
/// whichever process answers, which after a restart or behind a load balancer
/// is not the one that made the tag. The tag is deliberately **opaque and
/// non-portable**: callers must treat it as a meaningless validator and never
/// parse it, compare it across language ports, or persist it expecting another
/// implementation to reproduce it. Only equality against a value this same code
/// produced is meaningful, which is exactly what conditional requests need.
pub fn compute_etag(flow_data: &FlowData, filter: &dyn EvidenceKeyFilter) -> String {
    let key = flow_data.supplied_evidence().generate_key(filter);

    // The seeds are given explicitly because ahash draws the seeds of its
    // default hasher at run time on native targets, once per process.
    let mut hasher =
        RandomState::with_seeds(ETAG_SEED_0, ETAG_SEED_1, ETAG_SEED_2, ETAG_SEED_3).build_hasher();

    // Hash the ordered entries. The key's entry order is already deterministic.
    for (name, value) in key.entries() {
        name.hash(&mut hasher);
        // Separate the name from the value so ("ab","c") and ("a","bc") differ.
        0u8.hash(&mut hasher);
        value.hash(&mut hasher);
        0u8.hash(&mut hasher);
    }

    let digest = hasher.finish();
    format!("{WEAK_ETAG_PREFIX}\"{digest:016x}\"")
}

/// Compare an incoming `If-None-Match` field value against a computed `ETag`.
///
/// The field is `"*" / #entity-tag`
/// ([RFC 9110 section 13.1.2](https://www.rfc-editor.org/rfc/rfc9110#section-13.1.2)).
/// Exactly `*` matches. Otherwise the field must be a comma-separated list of
/// entity tags (section 8.8.3), with the optional white space and empty
/// members section 5.6.1.2 allows, and matches when one tag matches under the
/// weak comparison (section 8.8.3.2), meaning `W/` is taken off both tags and
/// the rest compared exactly. A field that is neither, such as `"a", *` or
/// `"a", b`, matches nothing, because the condition is then true.
pub fn etag_matches(if_none_match: &str, etag: &str) -> bool {
    let field = if_none_match.trim_matches(is_optional_white_space);
    if field == "*" {
        return true;
    }
    let etag = without_weak_prefix(etag);
    let mut rest = field;
    let mut matched = false;
    // True straight after a tag, when only a comma or the end may follow.
    let mut after_tag = false;
    loop {
        rest = rest.trim_start_matches(is_optional_white_space);
        if let Some(after_comma) = rest.strip_prefix(',') {
            rest = after_comma;
            after_tag = false;
        } else if rest.is_empty() {
            return matched;
        } else if after_tag {
            return false;
        } else {
            let Some((opaque_tag, after)) = leading_entity_tag(rest) else {
                return false;
            };
            matched |= opaque_tag == etag;
            rest = after;
            after_tag = true;
        }
    }
}

/// The entity tag with the weak prefix `W/` taken off, if it has one.
fn without_weak_prefix(tag: &str) -> &str {
    tag.strip_prefix(WEAK_ETAG_PREFIX).unwrap_or(tag)
}

/// The entity tag `text` starts with, as its quoted part without `W/`, and
/// the text after it, or `None` when `text` does not start with one. A comma
/// is a valid character inside the quotes.
fn leading_entity_tag(text: &str) -> Option<(&str, &str)> {
    let tag = without_weak_prefix(text);
    let inside = tag.strip_prefix('"')?;
    let end = inside.bytes().position(|byte| !is_etagc(byte))?;
    if inside.as_bytes()[end] != b'"' {
        return None;
    }
    // The opening quote, the characters inside and the closing quote.
    Some(tag.split_at(end + 2))
}

/// `etagc` of RFC 9110 section 8.8.3: `%x21 / %x23-7E / obs-text`.
fn is_etagc(byte: u8) -> bool {
    byte == 0x21 || (0x23..=0x7e).contains(&byte) || byte >= 0x80
}

/// `OWS` of RFC 9110 section 5.6.3: a space or a horizontal tab.
fn is_optional_white_space(c: char) -> bool {
    c == ' ' || c == '\t'
}

/// Determine the `Access-Control-Allow-Origin` value to echo, if any.
///
/// Returns the request `Origin` header verbatim when it is present and is not
/// the literal string `null`. A `null` origin (which browsers send for, for
/// example, sandboxed iframes and `file://` pages) is never echoed, so the
/// header is omitted in that case.
fn access_control_allow_origin(request: &dyn RequestData) -> Option<String> {
    match request.origin() {
        Some(origin) if !origin.eq_ignore_ascii_case("null") => Some(origin),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn etag_matches_handles_weak_and_lists() {
        assert!(etag_matches("\"abc\"", "\"abc\""));
        assert!(etag_matches("W/\"abc\"", "\"abc\""));
        assert!(etag_matches("\"x\", \"abc\"", "\"abc\""));
        assert!(etag_matches("*", "\"abc\""));
        assert!(!etag_matches("\"def\"", "\"abc\""));
    }

    /// The weak comparison of RFC 9110 section 8.8.3.2, against a weak tag
    /// like the one [`compute_etag`] gives.
    #[test]
    fn a_weak_etag_matches_with_or_without_the_prefix() {
        let etag = "W/\"x\"";
        for matching in [
            "\"x\"",
            "W/\"x\"",
            "\"y\", \"x\"",
            "\"y\", W/\"x\"",
            "W/\"y\",W/\"x\"",
            "*",
        ] {
            assert!(etag_matches(matching, etag), "{matching}");
        }
        // The prefix is case-sensitive, so `w/"x"` is not a weak `"x"`.
        for other in ["\"y\"", "W/\"y\"", "w/\"x\"", "x", "", "\"y\", W/\"z\""] {
            assert!(!etag_matches(other, etag), "{other}");
        }
    }

    /// RFC 9110 section 13.1.2 gives the field as `"*" / #entity-tag`, and
    /// the condition is true, so nothing matches, when the field is neither.
    #[test]
    fn an_if_none_match_that_is_not_star_or_a_list_of_tags_does_not_match() {
        let etag = "W/\"x\"";
        for (field, expected) in [
            // A tag, then a member that is not a tag.
            ("W/\"x\", other", false),
            // Two tags with no comma between them.
            ("\"other\" W/\"x\"", false),
            // A member that is not a tag, then the tag.
            ("other, W/\"x\"", false),
            // A space is not allowed inside the quotes.
            ("\"oth er\", W/\"x\"", false),
            // A list holding "*" and other values is not valid.
            ("\"other\", *", false),
            // A tab is optional white space, as a space is.
            ("\"other\",\tW/\"x\"", true),
        ] {
            assert_eq!(etag_matches(field, etag), expected, "{field:?}");
        }
    }

    /// Fields that are `*` or a list of entity tags still match, with the
    /// optional white space and empty members a recipient accepts in a list
    /// (RFC 9110 section 5.6.1.2). A comma is a valid character inside an
    /// entity tag (section 8.8.3), so the list is not split on commas.
    #[test]
    fn star_alone_or_a_list_holding_the_tag_matches() {
        let etag = "W/\"x\"";
        for field in [
            "*",
            " * ",
            "\"x\"",
            "W/\"x\"",
            "\"other\", W/\"x\"",
            "W/\"other\",\"x\"",
            ", \"other\" ,, W/\"x\" ,",
            "\"\", W/\"x\"",
        ] {
            assert!(etag_matches(field, etag), "{field:?}");
        }
        assert!(etag_matches("\"a,b\"", "W/\"a,b\""));
        assert!(etag_matches("\"c\", W/\"a,b\"", "\"a,b\""));
        for field in ["\"a\"", "\"b\"", "\"a,b"] {
            assert!(!etag_matches(field, "W/\"a,b\""), "{field:?}");
        }
    }

    /// Entity tag characters are `%x21 / %x23-7E / obs-text` (RFC 9110
    /// section 8.8.3), so a control character or DEL inside the quotes makes
    /// the field one that matches nothing.
    #[test]
    fn a_tag_holding_a_character_entity_tags_exclude_does_not_match() {
        let etag = "W/\"x\"";
        for field in [
            "\"o\u{7f}\", W/\"x\"",
            "\"o\u{1}\", W/\"x\"",
            "W/\"x\", \"o\u{7f}\"",
        ] {
            assert!(!etag_matches(field, etag), "{field:?}");
        }
        assert!(etag_matches("\"caf\u{e9}\", W/\"x\"", etag));
    }

    #[test]
    fn vary_strips_prefix_and_dedupes() {
        let filter = EvidenceKeyFilterWhitelist::new([
            "header.User-Agent",
            "header.user-agent",
            "header.Sec-CH-UA",
            "query.sequence",
            "cookie.session",
        ]);
        // header.* keys only, prefix stripped, de-duplicated, sorted.
        assert_eq!(vary_header(&filter), "sec-ch-ua,user-agent");
    }

    #[test]
    fn vary_empty_when_no_header_keys() {
        let filter = EvidenceKeyFilterWhitelist::new(["query.sequence", "cookie.x"]);
        assert_eq!(vary_header(&filter), "");
    }
}
