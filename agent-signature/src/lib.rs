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

//! [![51Degrees](https://51degrees.com/img/logo.png?utm_source=docs.rs&utm_medium=docs&utm_campaign=51degrees-rust&utm_content=fiftyone-agent-signature-lib.rs&utm_term=logo "Data rewards the curious")](https://51degrees.com/?utm_source=docs.rs&utm_medium=docs&utm_campaign=51degrees-rust&utm_content=fiftyone-agent-signature-lib.rs&utm_term=logo)
//!
//! # Agent signatures
//!
//! [`AgentSignatureElement`] reads the three HTTP request headers an
//! automated agent sends when it signs its request under the IETF Web Bot
//! Auth protocol, checks the signature against the public key the agent
//! publishes, and reports what the signature proves. An agent here is a
//! program that fetches pages on someone's behalf, such as a search crawler
//! or a tool that reads pages for a person.
//!
//! It implements the
//! [Agent Signature Element specification](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/pipeline-elements/agent-signature-element.md),
//! which builds on
//! [RFC 9421, HTTP Message Signatures](https://www.rfc-editor.org/rfc/rfc9421.html),
//! and gives the answers the .NET package `FiftyOne.Pipeline.AgentSignature`
//! gives.
//!
//! ## What it reports
//!
//! The element data, under the key `agent-signature`, holds twelve
//! properties. `AgentSignature` is the status, one of Absent, Invalid,
//! Unverified, Timeout and Verified, and `AgentSignatureReason` says why.
//! Both always have a value, and the [`constants`] module holds every status
//! and reason code to compare against. The other ten carry the details the
//! signature, the key directory and the agent card give, and each says why
//! where it has no value.
//!
//! Almost no traffic is signed today, so a request with no signature reports
//! Absent, which is never evidence against the request. The element never
//! fails a request, whatever the headers hold.
//!
//! ## A signed request is a crawler's
//!
//! A request that carries a Web Bot Auth signature is a crawler's, whether or
//! not the signature verifies. The element shares device detection's element
//! data, under the key `device`, and where device detection ran before it,
//! sets `IsCrawler` True for such a request, whatever device detection found
//! from the user agent, so Human Confidence after it gives Low. A request
//! carries a Web Bot Auth signature when it has both the `Signature` and
//! `Signature-Input` headers and at least one of its signatures is tagged
//! `web-bot-auth`, as section 5.2 of
//! [the protocol draft](https://datatracker.ietf.org/doc/draft-ietf-webbotauth-httpsig-protocol/)
//! says, whatever its status. A `Signature-Agent` header alone, one of the
//! two headers alone, or a signature with another tag leaves `IsCrawler` as
//! device detection found it. Where no device detection ran before the
//! element, it sets nothing.
//!
//! ## The evidence
//!
//! The element accepts eight evidence keys, being `header.signature`,
//! `header.signature-input`, `header.signature-agent`, `header.host`,
//! `header.protocol`, `server.request-method`, `server.request-path` and
//! `server.request-query`. A signature covering `@method`, `@path`, `@query`
//! or `@target-uri` needs the last three, exactly as the request line carried
//! them. Where they are missing, such a signature reports Unverified with the
//! reason ComponentUnavailable. A signature covering `@authority` and
//! `signature-agent`, which is what the protocol draft's own example does,
//! needs only the headers.
//!
//! With forwarded evidence trusted, through
//! [`AgentSignatureElementBuilder::set_trust_forwarded_evidence`], the element
//! also accepts the same eight names under `query.`, being `query.signature`,
//! `query.signature-input`, `query.signature-agent`, `query.host`,
//! `query.protocol`, `query.request-method`, `query.request-path` and
//! `query.request-query`. With the option off, which is the default, it accepts
//! `query.signature` and `query.signature-input` alone, and a Web Bot Auth
//! signature found there reports Unverified with the reason
//! ForwardedNotTrusted. With it on, the element
//! reads the `query.` keys where `query.signature` or `query.signature-input`
//! holds something, and the request's own headers where both are blank or
//! missing. It never reads a mix of the `query.` keys and the `header.` and
//! `server.` keys, because the two describe different requests.
//!
//! A `Signature`, `Signature-Input`, or `Signature-Agent` header that holds
//! only spaces and tabs counts as not sent. `@authority` and `@target-uri`
//! leave out an empty port, as in `example.com:`, the same way as the default
//! port of the scheme.
//!
//! Where no scheme is set with
//! [`AgentSignatureElementBuilder::set_fixed_scheme`], the element also accepts
//! `server.request-scheme`, `header.forwarded`, `header.x-origin-proto`, and
//! `header.x-forwarded-proto`. They settle the scheme of `@scheme`,
//! `@target-uri`, and the default port of `@authority`, and the three headers
//! count only with forwarded evidence trusted. A signature read from the
//! `query.` keys takes its scheme from `query.protocol` alone, whether or not
//! one is set. Where the scheme is not known, a signature that needs it reports
//! Unverified with the reason ComponentUnavailable. The element names none of
//! these keys, nor any `query.` key, in the list a caller reads to learn what
//! to send.
//!
//! A signature may cover any request header, but the element reads a covered
//! header only from the first eight keys above, under the prefix the signature
//! arrived under. A signature covering any other header, such as `content-type`,
//! reports Unverified with the reason ComponentUnavailable, with forwarded
//! evidence trusted or not. The element does not read such a header from
//! other evidence or from the web request a web integration gives as
//! `server.http-request`, because a header outside the accepted evidence is
//! outside the cache keys, the ETag and the Vary header, so a cached Verified
//! answer could otherwise be given to a request that differs only in that
//! header.
//!
//! ## Fetching keys
//!
//! The first request from an agent starts one fetch of the agent's key
//! directory on a thread of its own, and waits for at most the wait budget,
//! 350 milliseconds by default. Where the fetch has not finished by then the
//! request reports Timeout and the fetch carries on, so a later request from
//! that agent finds the keys. The directories are held in a bounded cache.
//!
//! The built-in client is compiled with the `reqwest-client` feature and
//! follows no redirects. Without the feature, supply an [`HttpClient`] with
//! [`AgentSignatureElementBuilder::set_http_client`].
//!
//! ## Configuration
//!
//! [`configuration::add_builders`] adds the element's builder to a
//! [`fiftyone_pipeline_core::configuration::BuilderRegistry`] under the name
//! .NET gives it, so a configuration file written for .NET makes the same
//! element here, with the same settings.
//!
//! ## Example
//!
//! ```
//! use std::sync::Arc;
//!
//! use fiftyone_agent_signature::{
//!     constants, AgentSignatureElement, HttpClient, HttpRequest, HttpResponse,
//! };
//! use fiftyone_pipeline_core::{Evidence, Pipeline};
//!
//! // A client that reaches nothing, which is enough for a request that
//! // carries no signature.
//! struct NoNetwork;
//!
//! impl HttpClient for NoNetwork {
//!     fn get(&self, _request: &HttpRequest<'_>) -> Result<HttpResponse, String> {
//!         Err("no network here".to_owned())
//!     }
//! }
//!
//! let element = AgentSignatureElement::builder()
//!     .set_http_client(Arc::new(NoNetwork))
//!     .build()
//!     .unwrap();
//! let pipeline = Pipeline::builder()
//!     .add_element(Arc::new(element))
//!     .build()
//!     .unwrap();
//!
//! let mut data = pipeline
//!     .create_flow_data_with(Evidence::builder().add("header.host", "example.com").build());
//! data.process().unwrap();
//!
//! let result = data.get(AgentSignatureElement::KEY).unwrap();
//! assert_eq!(
//!     result.agent_signature().value().map(String::as_str),
//!     Ok(constants::STATUS_ABSENT)
//! );
//! ```

// A warning in a documentation example is an error, as everywhere else.
#![doc(test(attr(deny(warnings))))]
#![warn(missing_docs)]

mod address;
mod builder;
mod cache;
mod codec;
pub mod configuration;
pub mod constants;
mod data;
mod element;
mod fetcher;
mod http;
mod keys;
mod messages;
mod pending;
mod registries;
mod request_text;
mod scheme;
mod signature_agent;
mod signature_base;
mod signature_input;
mod structured_field;
mod verify;

use std::sync::Arc;
use std::time::Instant;

use chrono::{DateTime, Utc};

pub use builder::AgentSignatureElementBuilder;
pub use data::AgentSignatureData;
pub use element::AgentSignatureElement;
#[cfg(feature = "reqwest-client")]
pub use http::ReqwestClient;
pub use http::{HttpClient, HttpRequest, HttpResponse};

/// The clock that never goes back, which the age of a stored directory, card,
/// or failed fetch is measured with, and the warnings written once an hour are
/// timed with, so setting the system's clock changes nothing for them.
pub(crate) type Timer = Arc<dyn Fn() -> Instant + Send + Sync>;

/// The system's clock, which `created` and `expires` are compared with.
pub(crate) type Clock = Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>;

#[cfg(test)]
mod tests;
