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

//! [![51Degrees](https://51degrees.com/img/logo.png?utm_source=docs.rs&utm_medium=docs&utm_campaign=51degrees-rust&utm_content=fiftyone-ip-intelligence-cloud-lib.rs&utm_term=logo "Data rewards the curious")](https://51degrees.com/?utm_source=docs.rs&utm_medium=docs&utm_campaign=51degrees-rust&utm_content=fiftyone-ip-intelligence-cloud-lib.rs&utm_term=logo)
//!
//! Cloud IP-intelligence engine that maps the cloud JSON response to
//! [`IpIntelligenceDataCloud`].
//!
//! This crate realises the
//! [ip-intelligence-cloud specification](https://github.com/51Degrees/specifications/blob/main/ip-intelligence-specification/pipeline-elements/ip-intelligence-cloud.md).
//!
//! # Where it sits
//!
//! A cloud IP-intelligence pipeline has a
//! [`fiftyone_cloud_request_engine::CloudRequestEngine`] followed by an
//! [`IpIntelligenceCloudEngine`]. The request engine makes the single HTTP call
//! and stores the raw JSON response under its `cloud` data key. This engine then
//! reads that JSON, slices out the part it owns (the `ip` member) and
//! deserializes it into an [`IpIntelligenceDataCloud`], stored under the data
//! key [`IP_DATA_KEY_NAME`]. The on-premise engine stores an
//! [`IpIntelligenceDataBase`] under the same key, both implement the
//! [`IpIntelligenceData`] accessors, and [`IP_DATA_KEY`] reads either as
//! `&dyn IpIntelligenceData`, so a consuming application can swap one engine for
//! the other without changing how it reads results.
//!
//! # Weighted values
//!
//! IP Intelligence properties are probabilistic, so the cloud encodes each one
//! as a JSON array of `{ "rawweighting": <u16>, "value": <candidate> }` objects.
//! This engine parses every array into a `Vec<`[`WeightedValue`]`<T>>` and
//! inserts it through the shared `set_weighted_*` methods, which sort the list
//! high weighting first and write the dynamic-bag mirror. The candidate type is
//! chosen from the cloud property metadata `Type` field (for example
//! `WeightedString`, `WeightedInteger`, `WeightedDouble`) when it is available,
//! and otherwise inferred from the JSON value itself.
//!
//! # No values
//!
//! When the cloud determines nothing for a property it sends `null` and
//! supplies a reason. Two reason encodings are handled, matching the two
//! shapes the cloud service has used:
//!
//! - a sibling `<propertyname>nullreason` entry next to the property, and
//! - a single top-level `nullValueReasons` object keyed by property name.
//!
//! Either way the reason is recorded through the shared `set_*_no_value`
//! methods, so the typed accessor returns an [`AspectPropertyValue::NoValue`]
//! carrying the message, and `Unknown` when the response gives no reason. The
//! data holds the property and lists it among its keys, in the order the
//! response is read, so the JSON builder writes it as null followed by its
//! `<propertyname>nullreason`, as .NET does. The reason entries are not
//! properties and are left out of the data.
//!
//! # A property the response did not return
//!
//! With a resource key, data from a successful response is given the
//! properties the key grants, so reading a property the response did not
//! return gives the reason the
//! [missing properties specification](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/features/properties.md#missing-properties)
//! names, and logs a warning, as .NET's cloud data does. A key without the IP
//! Intelligence product gives `ProductNotAccessibleWithResourceKey` for every
//! property, and a read of one logs nothing, because the engine logs the
//! missing product once, as a warning, when it reads the key's products.
//! [`ElementData::has_property`](fiftyone_pipeline_core::ElementData::has_property)
//! answers `false` for such a property, so an element that asks first, such
//! as Set Headers, can tell it from one the response gave as null. With a
//! license key alone the property metadata lists what the license key
//! entitles, but the data has no missing property source, so every property
//! counts as held.
//!
//! # Configuration
//!
//! [`configuration::add_builders`] adds the engine's builder to a
//! [`fiftyone_pipeline_core::configuration::BuilderRegistry`] under the name
//! .NET gives it, with .NET's settings, so a configuration file written for
//! .NET makes the same engine here.

// A warning in a documentation example is an error, as everywhere else.
#![doc(test(attr(deny(warnings))))]
#![warn(missing_docs)]

pub mod configuration;
mod engine;
mod parse;

pub use engine::{IpIntelligenceCloudEngine, IpIntelligenceCloudEngineBuilder};

// Re-export the shared element-data type and key so a consumer of the cloud
// engine can read results without depending on the shared crate directly.
pub use fiftyone_ip_intelligence_shared::{
    IpIntelligenceData, IpIntelligenceDataBase, IpIntelligenceDataCloud, IP_DATA_KEY,
    IP_DATA_KEY_NAME,
};

// Re-export the weighted-value, WKT and aspect-value types used in this
// engine's public surface, for the same reason.
pub use fiftyone_pipeline_core::{WeightedValue, WktString};
pub use fiftyone_pipeline_engines::AspectPropertyValue;
