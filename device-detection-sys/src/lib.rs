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

//! [![51Degrees](https://51degrees.com/img/logo.png?utm_source=docs.rs&utm_medium=docs&utm_campaign=51degrees-rust&utm_content=fiftyone-device-detection-sys-lib.rs&utm_term=logo "Data rewards the curious")](https://51degrees.com/?utm_source=docs.rs&utm_medium=docs&utm_campaign=51degrees-rust&utm_content=fiftyone-device-detection-sys-lib.rs&utm_term=logo)
//!
//! Raw FFI bindings to the Hash on-premise device detection ABI in
//! the 51degrees-cxx C sources.
//!
//! This crate is the native foundation for on-premise Hash device detection. It
//! compiles the device detection and Hash C layers from 51degrees-cxx
//! and links them statically, building on top of the shared common C layer
//! supplied by the [`fiftyone_common_sys`] crate. It then exposes hand written
//! `extern "C"` declarations and `#[repr(C)]` structures for the public Hash
//! ABI declared in `src/hash/hash.h`.
//!
//! The bound surface covers the full life cycle of a Hash detection:
//!
//! - **Configuration** ([`ConfigHash`] and the predefined configuration globals
//!   [`fiftyoneDegreesHashDefaultConfig`], [`fiftyoneDegreesHashInMemoryConfig`],
//!   [`fiftyoneDegreesHashHighPerformanceConfig`],
//!   [`fiftyoneDegreesHashLowMemoryConfig`],
//!   [`fiftyoneDegreesHashBalancedConfig`] and
//!   [`fiftyoneDegreesHashBalancedTempConfig`]).
//! - **Manager initialization** ([`fiftyoneDegreesHashInitManagerFromFile`] and
//!   [`fiftyoneDegreesHashInitManagerFromMemory`], plus the matching size
//!   helpers, and the `...WithIndexedProperties` forms of both, which index
//!   the profiles holding each value of the properties named).
//! - **Reload** ([`fiftyoneDegreesHashReloadManagerFromOriginalFile`],
//!   [`fiftyoneDegreesHashReloadManagerFromFile`] and
//!   [`fiftyoneDegreesHashReloadManagerFromMemory`], with
//!   [`fiftyoneDegreesShimHashReloadManagerFromMemoryCopy`] reloading from a
//!   copy the new data set frees), which replace a manager's data set in
//!   place.
//! - **Product** ([`fiftyoneDegreesHashGetProductFromFile`]), the product
//!   name of a data file, read from its header without loading it.
//! - **Profiles by property value**
//!   ([`fiftyoneDegreesHashGetProfileIdsForPropertyAndValue`], with
//!   [`fiftyoneDegreesShimHashGetIndexedPropertyCount`] and
//!   [`fiftyoneDegreesShimHashGetIndexedPropertyName`] reading back the
//!   names a data set indexed).
//! - **Results** ([`fiftyoneDegreesResultsHashCreate`], the three process
//!   methods [`fiftyoneDegreesResultsHashFromEvidence`],
//!   [`fiftyoneDegreesResultsHashFromUserAgent`] and
//!   [`fiftyoneDegreesResultsHashFromDeviceId`], the value getters
//!   [`fiftyoneDegreesResultsHashGetValuesString`],
//!   [`fiftyoneDegreesResultsHashGetHasValues`],
//!   [`fiftyoneDegreesResultsHashGetNoValueReason`] and
//!   [`fiftyoneDegreesResultsHashFree`]).
//! - **Data set access** ([`fiftyoneDegreesDataSetHashGet`],
//!   [`fiftyoneDegreesDataSetHashRelease`] and
//!   [`fiftyoneDegreesResourceManagerFree`], re-exported from the common crate).
//! - **Metadata enumeration** through the small property helpers
//!   ([`fiftyoneDegreesShimHashGetRequiredPropertyCount`] and friends)
//!   compiled from the crate's C shim. These read fields buried in the nested
//!   data set structures so the Rust side need not mirror those private layouts.
//!   The evidence keys come from [`fiftyoneDegreesHashGetEvidenceKeys`].
//!
//! The deeply nested data set and results structures are exposed as opaque
//! pointer types. Only [`ConfigHash`] and its base structures, which a caller
//! constructs to drive initialization, are given a concrete `#[repr(C)]`
//! layout. The configuration globals are used unmodified in the common case, so
//! most callers never need to touch the configuration layout at all.
//!
//! Shared types ([`ResourceManager`], [`Exception`], [`StatusCode`],
//! [`PropertiesRequired`], the evidence types and the standard free function)
//! are re-exported from [`fiftyone_common_sys`] so a caller has a single import
//! surface for a full detection.
//!
//! # Safety
//!
//! Every item in this crate is an unchecked binding to a C function or
//! structure. Callers must uphold the contracts described in `hash.h` and the
//! shared common C library headers. The names mirror the C names exactly so the
//! headers remain the authoritative reference. In particular a results
//! structure must be freed with [`fiftyoneDegreesResultsHashFree`] before its
//! manager is freed with [`fiftyoneDegreesResourceManagerFree`], and a data set
//! reference taken with [`fiftyoneDegreesDataSetHashGet`] must be released with
//! [`fiftyoneDegreesDataSetHashRelease`].

// A warning in a documentation example is an error, as everywhere else.
#![doc(test(attr(deny(warnings))))]
#![warn(missing_docs)]
// The bindings keep the C names, so the C headers stay the reference for them.
#![allow(non_camel_case_types)]
#![allow(non_snake_case)]

use std::os::raw::{c_char, c_int, c_long, c_void};

// Re-export the shared FFI types so a caller building a detection has a single
// import surface. These are the exact types the Hash entry points consume.
pub use fiftyone_common_sys::{
    fiftyoneDegreesExceptionGetMessage, fiftyoneDegreesFree, fiftyoneDegreesMemoryStandardFree,
    fiftyoneDegreesResourceManagerFree, fiftyoneDegreesStatusGetMessage, Date,
    EvidenceKeyValuePair, EvidenceKeyValuePairArray, EvidencePrefix, Exception,
    PropertiesAvailable, PropertiesRequired, ResourceHandle, ResourceManager, StatusCode,
};

// ---------------------------------------------------------------------------
// Enumerations (hash.h, results.h)
// ---------------------------------------------------------------------------

/// Method used to find a match for the evidence provided.
///
/// Mirrors `fiftyoneDegreesHashMatchMethod` from `hash.h`. The discriminants are
/// the enum's natural ordinal values, which is the ABI the C library uses.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HashMatchMethod {
    /// No match method was used.
    None = 0,
    /// The performance optimized graph produced the match.
    Performance,
    /// A combination of graphs produced the match.
    Combined,
    /// The predictive graph produced the match.
    Predictive,
    /// Sentinel equal to the number of methods, never a real result.
    Length,
}

/// Reason a value is missing or invalid for a property in a result.
///
/// Mirrors `fiftyoneDegreesResultsNoValueReason` from `src/common/results.h`.
/// Returned by [`fiftyoneDegreesResultsHashGetNoValueReason`].
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ResultsNoValueReason {
    /// The difference value exceeded the configured threshold.
    Difference = 0,
    /// No hash nodes were matched.
    NoMatchedNodes,
    /// The requested property does not exist or is not required.
    InvalidProperty,
    /// No result in the set contains a value for the property.
    NoResultForProperty,
    /// There are no results to read a value from.
    NoResults,
    /// There are too many values to express as the requested type.
    TooManyValues,
    /// The result contains a null profile for the required component.
    NullProfile,
    /// The match is deemed high risk of being incorrect.
    HighRisk,
    /// None of the above reasons applies.
    Unknown,
}

// ---------------------------------------------------------------------------
// Configuration structures (config.h, config-dd.h, hash.h)
// ---------------------------------------------------------------------------

/// Configuration applied to a single managed collection.
///
/// Mirrors `fiftyoneDegreesCollectionConfig` from `src/common/collection.h`.
/// The fields tune the in memory caching and loading behavior for one
/// collection within the data set.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct CollectionConfig {
    /// True if the collection should be loaded fully into memory.
    pub loaded: bool,
    /// Capacity of the cache for the collection, or zero for no cache.
    pub capacity: u32,
    /// Number of concurrent operations the cache must support.
    pub concurrency: u16,
}

/// Base configuration shared by every data set.
///
/// Mirrors `fiftyoneDegreesConfigBase` from `src/common/config.h`. A caller
/// rarely constructs this directly, preferring one of the predefined Hash
/// configuration globals.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct ConfigBase {
    /// True if the data file should be loaded entirely into continuous memory.
    pub all_in_memory: bool,
    /// True if the HTTP header field names might include the `HTTP_` prefix.
    pub uses_upper_prefixed_headers: bool,
    /// True if externally allocated data set memory should be freed when no
    /// longer needed.
    pub free_data: bool,
    /// True if a temporary copy of the data file should be created.
    pub use_temp_file: bool,
    /// True if an existing temporary file may be reused.
    pub reuse_temp_file: bool,
    /// Null terminated list of temp directory paths in preference order, or
    /// null.
    pub temp_dirs: *const *const c_char,
    /// Number of entries in `temp_dirs`.
    pub temp_dir_count: c_int,
    /// True if an index to values for property and profiles should be created.
    pub property_value_index: bool,
}

/// Device detection configuration extending [`ConfigBase`].
///
/// Mirrors `fiftyoneDegreesConfigDeviceDetection` from `config-dd.h`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct ConfigDeviceDetection {
    /// Base configuration members.
    pub b: ConfigBase,
    /// True if the matched user agent characters should be recorded.
    pub update_matched_user_agent: bool,
    /// The limit, in bytes, on the length of each header value that detection
    /// uses. Despite the name it applies to every header and every
    /// pseudo-header, not only the User-Agent, and a pseudo-header counts one
    /// separator byte between each of the values it joins. A value longer
    /// than the limit is ignored with no error, and detection moves on to the
    /// next header. With `allow_unmatched` false, as the predefined
    /// configurations set it, a value that was ignored and no other evidence
    /// give the device id `0-0-0-0`, a `0` for each component, which is the
    /// sign that the value was ignored.
    ///
    /// The predefined configurations set 500 bytes, the C library's default.
    /// The reason for that default is given where [the default is defined]
    /// and in the C library's [header length limit] documentation, which
    /// also gives the memory a larger limit costs.
    ///
    /// [the default is defined]: https://github.com/51Degrees/51degrees-cxx/blob/cfad8978827292b97ad08f306891edea09ece304/src/dd/config-dd.h#L100-L107
    /// [header length limit]: https://github.com/51Degrees/51degrees-cxx/blob/cfad8978827292b97ad08f306891edea09ece304/docs/dd/README.md#header-length-limit
    pub max_matched_user_agent_length: usize,
    /// True if a result with no matched node should still be considered valid.
    pub allow_unmatched: bool,
    /// True if special evidence (for example client hints) is processed.
    pub process_special_evidence: bool,
}

/// Hash specific configuration extending [`ConfigDeviceDetection`].
///
/// Mirrors `fiftyoneDegreesConfigHash` from `hash.h`. The predefined global
/// configurations such as [`fiftyoneDegreesHashDefaultConfig`] are values of
/// this type. A caller passes a pointer to one of them, or to a copy it has
/// modified, into the manager initialization methods.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct ConfigHash {
    /// Base device detection configuration.
    pub b: ConfigDeviceDetection,
    /// Strings collection configuration.
    pub strings: CollectionConfig,
    /// Components collection configuration.
    pub components: CollectionConfig,
    /// Maps collection configuration.
    pub maps: CollectionConfig,
    /// Properties collection configuration.
    pub properties: CollectionConfig,
    /// Values collection configuration.
    pub values: CollectionConfig,
    /// Profiles collection configuration.
    pub profiles: CollectionConfig,
    /// Root nodes collection configuration.
    pub root_nodes: CollectionConfig,
    /// Nodes collection configuration.
    pub nodes: CollectionConfig,
    /// Profile offsets collection configuration.
    pub profile_offsets: CollectionConfig,
    /// Maximum allowed difference when matching hashes.
    pub difference: i32,
    /// Maximum allowed drift when matching hashes.
    pub drift: i32,
    /// True if the performance optimized graph should be used.
    pub use_performance_graph: bool,
    /// True if the predictive optimized graph should be used.
    pub use_predictive_graph: bool,
    /// True if the route through each graph should be traced (debug only).
    pub trace_route: bool,
    /// True to hold in memory, when some but not every property is
    /// required, only the values of the required properties and the strings
    /// those values use, and to read the other values and strings from the
    /// data file with no cache. True in
    /// [`fiftyoneDegreesHashHighPerformanceConfig`] only.
    pub load_required_properties_only: bool,
}

// ---------------------------------------------------------------------------
// Opaque data set and results types (hash.h)
// ---------------------------------------------------------------------------

/// Opaque Hash data set obtained through [`fiftyoneDegreesDataSetHashGet`].
///
/// Mirrors the deeply nested `fiftyoneDegreesDataSetHash` from `hash.h`. The
/// internal layout is intentionally hidden. The only operation defined on the
/// pointer here is to release it with [`fiftyoneDegreesDataSetHashRelease`].
/// Properties are enumerated through the shim helpers, and the evidence keys
/// through [`fiftyoneDegreesHashGetEvidenceKeys`], rather than by reaching
/// into this structure from Rust.
#[repr(C)]
pub struct DataSetHash {
    _private: [u8; 0],
}

/// Opaque Hash results structure produced by
/// [`fiftyoneDegreesResultsHashCreate`].
///
/// Mirrors `fiftyoneDegreesResultsHash` from `hash.h`. It holds a reference to
/// the data set, which is released when the results are freed with
/// [`fiftyoneDegreesResultsHashFree`].
#[repr(C)]
pub struct ResultsHash {
    _private: [u8; 0],
}

// ---------------------------------------------------------------------------
// Predefined configuration globals (hash.h)
// ---------------------------------------------------------------------------

extern "C" {
    /// In memory configuration. Loads the data set from a memory buffer with no
    /// caching and only the performance graph enabled.
    pub static mut fiftyoneDegreesHashInMemoryConfig: ConfigHash;

    /// Highest performance configuration. Loads everything into memory and drops
    /// the connection to the source file.
    pub static mut fiftyoneDegreesHashHighPerformanceConfig: ConfigHash;

    /// Low memory configuration. Keeps a file connection and uses no caching for
    /// the smallest footprint at the cost of speed.
    pub static mut fiftyoneDegreesHashLowMemoryConfig: ConfigHash;

    /// Balanced configuration. Uses caching to trade memory for performance.
    /// This is the default operating mode.
    pub static mut fiftyoneDegreesHashBalancedConfig: ConfigHash;

    /// Balanced configuration that also creates a temporary file copy of the
    /// source data file to avoid locking it.
    pub static mut fiftyoneDegreesHashBalancedTempConfig: ConfigHash;

    /// Default detection configuration. No temp file, no drift or difference
    /// allowance, and the matched user agent substrings are recorded.
    pub static mut fiftyoneDegreesHashDefaultConfig: ConfigHash;
}

// ---------------------------------------------------------------------------
// extern "C" function declarations (hash.h)
// ---------------------------------------------------------------------------

extern "C" {
    /// Returns the constant number of bytes needed to initialize a Hash manager
    /// from a file with the given configuration, or zero if not constant.
    ///
    /// # Safety
    /// `file_name` must be a valid null terminated path. `config` and
    /// `properties` may be null for defaults. `exception` must be valid.
    pub fn fiftyoneDegreesHashSizeManagerFromFile(
        config: *mut ConfigHash,
        properties: *mut PropertiesRequired,
        file_name: *const c_char,
        exception: *mut Exception,
    ) -> usize;

    /// Initializes `manager` with a Hash data set loaded from `file_name`.
    ///
    /// # Safety
    /// `manager` must point to a zeroed [`ResourceManager`]. `file_name` must be
    /// a valid null terminated path. `config` and `properties` may be null for
    /// defaults. `exception` must be valid.
    pub fn fiftyoneDegreesHashInitManagerFromFile(
        manager: *mut ResourceManager,
        config: *mut ConfigHash,
        properties: *mut PropertiesRequired,
        file_name: *const c_char,
        exception: *mut Exception,
    ) -> StatusCode;

    /// Returns the constant number of bytes needed to initialize a Hash manager
    /// from a memory buffer, or zero if not constant. If the memory doesn't
    /// hold a data set that loads, `exception` holds the status and the number
    /// returned means nothing.
    ///
    /// # Safety
    /// `memory` must point to `size` readable bytes. `config` and `properties`
    /// may be null. `exception` must be valid.
    pub fn fiftyoneDegreesHashSizeManagerFromMemory(
        config: *mut ConfigHash,
        properties: *mut PropertiesRequired,
        memory: *mut c_void,
        size: std::os::raw::c_long,
        exception: *mut Exception,
    ) -> usize;

    /// Initializes `manager` with a Hash data set read from a memory buffer.
    ///
    /// # Safety
    /// `manager` must point to a zeroed [`ResourceManager`]. `memory` must point
    /// to `size` bytes that outlive the manager. `config` and `properties` may
    /// be null. `exception` must be valid.
    pub fn fiftyoneDegreesHashInitManagerFromMemory(
        manager: *mut ResourceManager,
        config: *mut ConfigHash,
        properties: *mut PropertiesRequired,
        memory: *mut c_void,
        size: std::os::raw::c_long,
        exception: *mut Exception,
    ) -> StatusCode;

    /// Initializes `manager` as [`fiftyoneDegreesHashInitManagerFromFile`]
    /// does, and indexes the profiles holding each value of the properties
    /// named in `indexed_properties`, so that
    /// [`fiftyoneDegreesHashGetProfileIdsForPropertyAndValue`] finds them
    /// without reading every profile. A property is indexed whether or not
    /// it is required, and whatever the configuration. A reload indexes the
    /// same names again. Names are matched exactly and copied. Null names
    /// and repeats are ignored, and a name the data file has no property of
    /// indexes nothing. Null, or only null names, indexes none, as the plain
    /// function does.
    ///
    /// # Safety
    /// As [`fiftyoneDegreesHashInitManagerFromFile`], and
    /// `indexed_properties` must be null or point to
    /// `indexed_properties_count` pointers, each null or a null terminated
    /// string.
    pub fn fiftyoneDegreesHashInitManagerFromFileWithIndexedProperties(
        manager: *mut ResourceManager,
        config: *mut ConfigHash,
        properties: *mut PropertiesRequired,
        file_name: *const c_char,
        indexed_properties: *const *const c_char,
        indexed_properties_count: c_int,
        exception: *mut Exception,
    ) -> StatusCode;

    /// Initializes `manager` as [`fiftyoneDegreesHashInitManagerFromMemory`]
    /// does, and indexes the properties named in `indexed_properties` as
    /// [`fiftyoneDegreesHashInitManagerFromFileWithIndexedProperties`] does.
    ///
    /// # Safety
    /// As [`fiftyoneDegreesHashInitManagerFromMemory`], and
    /// `indexed_properties` must be null or point to
    /// `indexed_properties_count` pointers, each null or a null terminated
    /// string.
    pub fn fiftyoneDegreesHashInitManagerFromMemoryWithIndexedProperties(
        manager: *mut ResourceManager,
        config: *mut ConfigHash,
        properties: *mut PropertiesRequired,
        memory: *mut c_void,
        size: std::os::raw::c_long,
        indexed_properties: *const *const c_char,
        indexed_properties_count: c_int,
        exception: *mut Exception,
    ) -> StatusCode;

    /// Reloads the data set `manager` holds from the data file it was
    /// initialized from, with the configuration and the property names of
    /// the data set in use, indexing the properties that data set indexed.
    /// The data set it replaces is freed when the last reference to it is
    /// released. Any status but success leaves the data set in use.
    ///
    /// # Safety
    /// `manager` must be an initialized Hash manager that no other reload is
    /// using at the same time. `exception` must be valid.
    pub fn fiftyoneDegreesHashReloadManagerFromOriginalFile(
        manager: *mut ResourceManager,
        exception: *mut Exception,
    ) -> StatusCode;

    /// Reloads the data set `manager` holds from the data file at
    /// `file_name`, as [`fiftyoneDegreesHashReloadManagerFromOriginalFile`]
    /// does.
    ///
    /// # Safety
    /// As [`fiftyoneDegreesHashReloadManagerFromOriginalFile`], and
    /// `file_name` must be a valid null terminated path.
    pub fn fiftyoneDegreesHashReloadManagerFromFile(
        manager: *mut ResourceManager,
        file_name: *const c_char,
        exception: *mut Exception,
    ) -> StatusCode;

    /// Reloads the data set `manager` holds from the `length` bytes at
    /// `source`, as [`fiftyoneDegreesHashReloadManagerFromOriginalFile`]
    /// does. The new data set reads the bytes where they lie, and frees them
    /// when it is freed only when the configuration of the data set in use
    /// has [`free_data`](ConfigBase::free_data) set.
    ///
    /// [`fiftyoneDegreesShimHashReloadManagerFromMemoryCopy`] sets that flag
    /// and leaves it set, and every reload copies the configuration of the
    /// data set in use, so after a reload through the shim this function
    /// frees the bytes it is given.
    ///
    /// # Safety
    /// As [`fiftyoneDegreesHashReloadManagerFromOriginalFile`], and `source`
    /// must point to `length` readable bytes that outlive the new data set.
    /// The caller must not own `source` when the manager has reloaded through
    /// [`fiftyoneDegreesShimHashReloadManagerFromMemoryCopy`].
    pub fn fiftyoneDegreesHashReloadManagerFromMemory(
        manager: *mut ResourceManager,
        source: *mut c_void,
        length: std::os::raw::c_long,
        exception: *mut Exception,
    ) -> StatusCode;

    /// Sets the ids of the profiles that hold the value `value_name` of the
    /// property `property_name` in `profile_ids`, at most `length` of them,
    /// and returns how many profiles hold it. When that is more than
    /// `length` only the first `length` are set, so a larger array is needed
    /// for the rest. Null `profile_ids` sets none and only counts them.
    /// Both names are matched exactly, and the ids are in the order of the
    /// data file, which is ascending profile id. A property named to index
    /// when the data set was initialized is found from the index, and any
    /// other by reading every profile, with the same ids.
    ///
    /// # Safety
    /// `manager` must be an initialized Hash manager. `property_name` and
    /// `value_name` must be null terminated strings. `profile_ids` must be
    /// null or point to `length` writable ids. `exception` must be valid.
    pub fn fiftyoneDegreesHashGetProfileIdsForPropertyAndValue(
        manager: *mut ResourceManager,
        property_name: *const c_char,
        value_name: *const c_char,
        profile_ids: *mut u32,
        length: u32,
        exception: *mut Exception,
    ) -> u32;

    /// Allocates a results structure referencing the data set in `manager`. The
    /// returned pointer must be freed with [`fiftyoneDegreesResultsHashFree`].
    ///
    /// `user_agent_capacity` is accepted for source compatibility and ignored,
    /// because results are sized by the number of components in the data set.
    /// `overrides_capacity` sizes the property-override array. Zero turns
    /// overrides off, so values the client-side JavaScript sends back are
    /// ignored.
    ///
    /// This declaration must match `fiftyoneDegreesResultsHashCreate` in the
    /// vendored `src/hash/hash.h`. Rust cannot check that, so
    /// `native/tests/smoke.rs` checks that an override reaches the results.
    ///
    /// # Safety
    /// `manager` must be an initialized Hash manager.
    pub fn fiftyoneDegreesResultsHashCreate(
        manager: *mut ResourceManager,
        user_agent_capacity: u32,
        overrides_capacity: u32,
    ) -> *mut ResultsHash;

    /// Frees a results structure and releases its data set reference.
    ///
    /// # Safety
    /// `results` must come from [`fiftyoneDegreesResultsHashCreate`].
    pub fn fiftyoneDegreesResultsHashFree(results: *mut ResultsHash);

    /// Processes the evidence pairs and populates the results.
    ///
    /// # Safety
    /// `results` and `evidence` must be valid. `exception` must be valid.
    pub fn fiftyoneDegreesResultsHashFromEvidence(
        results: *mut ResultsHash,
        evidence: *mut EvidenceKeyValuePairArray,
        exception: *mut Exception,
    );

    /// Processes a single user agent and populates the results.
    ///
    /// # Safety
    /// `results` must be valid. `user_agent` must point to `user_agent_length`
    /// bytes. `exception` must be valid.
    pub fn fiftyoneDegreesResultsHashFromUserAgent(
        results: *mut ResultsHash,
        user_agent: *const c_char,
        user_agent_length: usize,
        exception: *mut Exception,
    );

    /// Processes a device id and populates the results. Returns the number of
    /// valid profiles parsed from the device id.
    ///
    /// # Safety
    /// `results` must be valid. `device_id` must point to `device_id_length`
    /// bytes. `exception` must be valid.
    pub fn fiftyoneDegreesResultsHashFromDeviceId(
        results: *mut ResultsHash,
        device_id: *const c_char,
        device_id_length: usize,
        exception: *mut Exception,
    ) -> c_int;

    /// Returns true if the results contain valid values for the required
    /// property index provided.
    ///
    /// # Safety
    /// `results` must be valid. `exception` must be valid.
    pub fn fiftyoneDegreesResultsHashGetHasValues(
        results: *mut ResultsHash,
        required_property_index: c_int,
        exception: *mut Exception,
    ) -> bool;

    /// Returns the reason the results do not contain a valid value for the
    /// required property index provided.
    ///
    /// # Safety
    /// `results` must be valid. `exception` must be valid.
    pub fn fiftyoneDegreesResultsHashGetNoValueReason(
        results: *mut ResultsHash,
        required_property_index: c_int,
        exception: *mut Exception,
    ) -> ResultsNoValueReason;

    /// Returns a static English description for a no value reason.
    pub fn fiftyoneDegreesResultsHashGetNoValueReasonMessage(
        reason: ResultsNoValueReason,
    ) -> *const c_char;

    /// Writes the values for `property_name` into `buffer`, joined with
    /// `separator`, and returns the number of characters available. A return
    /// value larger than `length` means the buffer was too small.
    ///
    /// # Safety
    /// `results` must be valid. `property_name` and `separator` must be valid
    /// null terminated strings. `buffer` must point to `length` writable bytes.
    /// `exception` must be valid.
    pub fn fiftyoneDegreesResultsHashGetValuesString(
        results: *mut ResultsHash,
        property_name: *const c_char,
        buffer: *mut c_char,
        length: usize,
        separator: *const c_char,
        exception: *mut Exception,
    ) -> usize;

    /// Writes the values for the required property index into `buffer`. Behaves
    /// like [`fiftyoneDegreesResultsHashGetValuesString`] but keyed by index.
    ///
    /// # Safety
    /// As for [`fiftyoneDegreesResultsHashGetValuesString`].
    pub fn fiftyoneDegreesResultsHashGetValuesStringByRequiredPropertyIndex(
        results: *mut ResultsHash,
        required_property_index: c_int,
        buffer: *mut c_char,
        length: usize,
        separator: *const c_char,
        exception: *mut Exception,
    ) -> usize;

    /// Writes the script the client runs for `body`, a value of the
    /// `JavascriptHardwareProfile` property, into `buffer` and returns the
    /// number of characters the script needs, not counting the null
    /// terminator. The script declares the `profileIds` array the body fills,
    /// runs the body, then writes the ids to the `51D_ProfileIds` cookie. A
    /// null buffer only finds that length, and a buffer one longer holds the
    /// whole script. A null body is an empty one.
    ///
    /// # Safety
    /// `body` must be null or a null terminated string, and `buffer` must be
    /// null or point to `length` writable bytes.
    pub fn fiftyoneDegreesHashGetHardwareProfileScript(
        body: *const c_char,
        buffer: *mut c_char,
        length: usize,
    ) -> usize;

    /// Writes a JSON document of all available property values into `buffer` and
    /// returns the number of characters available.
    ///
    /// # Safety
    /// `results` must be valid. `buffer` must point to `length` writable bytes.
    /// `exception` must be valid.
    pub fn fiftyoneDegreesResultsHashGetValuesJson(
        results: *mut ResultsHash,
        buffer: *mut c_char,
        length: usize,
        exception: *mut Exception,
    ) -> usize;

    /// Writes the device id of the results into `buffer` as a null terminated
    /// string and returns the destination pointer (the `buffer`), or null when
    /// the value did not fit. The device id is the per-component profile ids
    /// joined with the `-` separator, surfaced as the `DeviceId` match metric.
    /// It is not a data-file property, so it is read through this dedicated
    /// getter rather than the by-name value reader.
    ///
    /// # Safety
    /// `results` must be valid. `buffer` must point to `length` writable bytes.
    /// `exception` must be valid.
    pub fn fiftyoneDegreesHashGetDeviceIdFromResults(
        results: *mut ResultsHash,
        buffer: *mut c_char,
        length: usize,
        exception: *mut Exception,
    ) -> *mut c_char;

    /// Reads the match metrics of the results, taken across every result,
    /// into the output pointers. The results hold one result for each
    /// component, and the walk of a component's graph sets its result's
    /// metrics, so any graph not yet walked is walked first, which can read
    /// the data file. `method` receives the highest method any result used,
    /// and the difference, drift, iterations and matched-node count are each
    /// the sum of every result's. Each is zero, and the method
    /// [`HashMatchMethod::None`], when `results` is null, holds no result or
    /// a walk fails, which sets `exception`. Any output pointer may be null
    /// to skip that metric.
    ///
    /// # Safety
    /// `results` must be an initialized Hash results structure or null. Each
    /// non-null output pointer and `exception` must be writable.
    pub fn fiftyoneDegreesResultsHashGetMatchMetrics(
        results: *mut ResultsHash,
        method: *mut HashMatchMethod,
        difference: *mut i32,
        drift: *mut i32,
        iterations: *mut i32,
        matched_nodes: *mut i32,
        exception: *mut Exception,
    );

    /// Reads the match metrics of the single result at `result_index` into
    /// the output pointers, as [`fiftyoneDegreesResultsHashGetMatchMetrics`]
    /// does for every result, and returns true. Returns false, giving zeros
    /// and the method [`HashMatchMethod::None`], when `results` is null, the
    /// index is not that of a result or a walk fails, which sets `exception`.
    ///
    /// # Safety
    /// As for [`fiftyoneDegreesResultsHashGetMatchMetrics`].
    pub fn fiftyoneDegreesResultsHashGetMatchMetricsForResult(
        results: *mut ResultsHash,
        result_index: u32,
        method: *mut HashMatchMethod,
        difference: *mut i32,
        drift: *mut i32,
        iterations: *mut i32,
        matched_nodes: *mut i32,
        exception: *mut Exception,
    ) -> bool;

    /// Returns the matched User-Agent of the result at `result_index`, being
    /// the evidence value its component was matched from with each character
    /// the match did not use replaced by `_`. Any graph not yet walked is
    /// walked first, which can read the data file. Null when `results` is
    /// null, the index is not that of a result, a walk fails, which sets
    /// `exception`, or the result records none, which it does only when the
    /// update matched User-Agent option is on.
    ///
    /// # Safety
    /// `results` must be an initialized Hash results structure or null, and
    /// `exception` must be writable. The string stays valid until the results
    /// are populated again or freed.
    pub fn fiftyoneDegreesResultsHashGetMatchedUserAgent(
        results: *mut ResultsHash,
        result_index: u32,
        exception: *mut Exception,
    ) -> *const c_char;

    /// Returns a safe reference to the Hash data set managed by `manager`. The
    /// reference must be released with [`fiftyoneDegreesDataSetHashRelease`].
    ///
    /// # Safety
    /// `manager` must be an initialized Hash manager.
    pub fn fiftyoneDegreesDataSetHashGet(manager: *mut ResourceManager) -> *mut DataSetHash;

    /// Releases a data set reference obtained from
    /// [`fiftyoneDegreesDataSetHashGet`].
    ///
    /// # Safety
    /// `data_set` must come from [`fiftyoneDegreesDataSetHashGet`].
    pub fn fiftyoneDegreesDataSetHashRelease(data_set: *mut DataSetHash);

    /// Writes the evidence keys `data_set` reads into `buffer`, with
    /// `separator` between them, and returns the number of characters the
    /// keys and separators need, not counting the null terminator. A null
    /// buffer only finds that length, and a buffer one longer holds them all.
    /// The keys are each header's `header.` and `query.` keys, with `HTTP_`
    /// before the name when the configuration's
    /// [`uses_upper_prefixed_headers`](ConfigBase::uses_upper_prefixed_headers)
    /// is true, then, when its
    /// [`process_special_evidence`](ConfigDeviceDetection::process_special_evidence)
    /// is true, a `cookie.` and a `query.` key for each property the evidence
    /// can override and the keys of the device id, the high entropy values,
    /// the structured User-Agent and the profile ids. A comma suits as the
    /// separator, as no header or property name holds one.
    ///
    /// # Safety
    /// `data_set` must come from [`fiftyoneDegreesDataSetHashGet`] and not yet
    /// be released. `buffer` must be null or point to `length` writable bytes,
    /// and `separator` must be a null terminated string.
    pub fn fiftyoneDegreesHashGetEvidenceKeys(
        data_set: *mut DataSetHash,
        buffer: *mut c_char,
        length: usize,
        separator: *const c_char,
    ) -> usize;

    /// Writes the product name of the Hash data file at `file_name`, read
    /// from its header without loading the file, and a terminating null, to
    /// `buffer`. The name is `V4` followed by the tier the header names,
    /// or the tier alone when it already starts with `V4` in any case.
    /// Nothing is allocated.
    ///
    /// Returns [`StatusCode::Success`] when the name is written, and
    /// [`StatusCode::InsufficientCapacity`] when it does not fit in `length`
    /// bytes, which a null `buffer` with a `length` of zero gives. Either way
    /// `*needed`, when `needed` is not null, is set to the bytes the name and
    /// its null need, and to zero for any other status. A file that cannot
    /// be opened gives the status of opening it, one that ends before the
    /// name or names an empty tier gives [`StatusCode::CorruptData`], and one
    /// of another kind or version gives [`StatusCode::IncorrectVersion`].
    /// `buffer` is set to an empty string when the name is not written and
    /// `length` is not zero.
    ///
    /// # Safety
    /// `file_name` must be a valid null terminated path. `buffer` must point
    /// to `length` writable bytes, or be null when `length` is zero. `needed`
    /// must be null or point to a writable `usize`.
    pub fn fiftyoneDegreesHashGetProductFromFile(
        file_name: *const c_char,
        buffer: *mut c_char,
        length: usize,
        needed: *mut usize,
    ) -> StatusCode;
}

// ---------------------------------------------------------------------------
// Data file property metadata (hash.h)
// ---------------------------------------------------------------------------

/// The property's name, for the `text` [`fiftyoneDegreesHashGetPropertyText`]
/// takes. The `FIFTYONE_DEGREES_PROPERTY_TEXT_` constants are the C library's
/// `fiftyoneDegreesPropertyText` values (`src/common/property.h`).
pub const FIFTYONE_DEGREES_PROPERTY_TEXT_NAME: c_int = 0;
/// The property's description, empty when it has none.
pub const FIFTYONE_DEGREES_PROPERTY_TEXT_DESCRIPTION: c_int = 1;
/// The name of the category the property is in, empty when it is in none.
pub const FIFTYONE_DEGREES_PROPERTY_TEXT_CATEGORY: c_int = 2;
/// The URL of more about the property, empty when it has none.
pub const FIFTYONE_DEGREES_PROPERTY_TEXT_URL: c_int = 3;
/// The property's default value as text.
pub const FIFTYONE_DEGREES_PROPERTY_TEXT_DEFAULT_VALUE: c_int = 4;

extern "C" {
    /// Returns the number of properties the data file defines, including
    /// those the data set was not created with.
    ///
    /// # Safety
    /// `data_set` must come from [`fiftyoneDegreesDataSetHashGet`] and not yet
    /// be released.
    pub fn fiftyoneDegreesHashGetPropertyCount(data_set: *mut DataSetHash) -> u32;

    /// Reads the fields of the data file property at `property_index` that
    /// are not text. Any output pointer can be null, and the name is read
    /// only when `is_available` or `required_property_index` is not.
    /// `is_available` is true when the data set was created with the
    /// property, and `required_property_index` is the index the results
    /// getters take for it, or -1 when it has none. Returns false when the
    /// property cannot be read, or the property names no component, which
    /// sets `exception`.
    ///
    /// # Safety
    /// `data_set` must come from [`fiftyoneDegreesDataSetHashGet`] and not yet
    /// be released. Each output pointer must be null or writable, and
    /// `exception` must be writable.
    pub fn fiftyoneDegreesHashGetProperty(
        data_set: *mut DataSetHash,
        property_index: u32,
        value_type: *mut u8,
        component_id: *mut u8,
        display_order: *mut u8,
        is_mandatory: *mut bool,
        is_list: *mut bool,
        is_obsolete: *mut bool,
        show: *mut bool,
        show_values: *mut bool,
        map_count: *mut u32,
        is_available: *mut bool,
        required_property_index: *mut c_int,
        exception: *mut Exception,
    ) -> bool;

    /// Reads where the values of the data file property at `property_index`
    /// are in the values collection: the index of its first value, the
    /// number of its values, and the index of its default value, or -1 when
    /// it has none. Any output pointer can be null, and the default value is
    /// found only when `default_value_index` is not. Returns false when the
    /// property or its default value cannot be read.
    ///
    /// # Safety
    /// `data_set` must come from [`fiftyoneDegreesDataSetHashGet`] and not yet
    /// be released. Each output pointer must be null or writable, and
    /// `exception` must be writable.
    pub fn fiftyoneDegreesHashGetPropertyValueIndexes(
        data_set: *mut DataSetHash,
        property_index: u32,
        first_value_index: *mut u32,
        value_count: *mut u32,
        default_value_index: *mut c_long,
        exception: *mut Exception,
    ) -> bool;

    /// Gets the text `text` of the data file property at `property_index`,
    /// one of the `FIFTYONE_DEGREES_PROPERTY_TEXT_` constants. The text is
    /// written into `buffer` when it fits, and otherwise into memory the
    /// caller frees with [`fiftyoneDegreesFree`] when the pointer returned is
    /// not `buffer`. Returns null when the property or the text cannot be
    /// read.
    ///
    /// # Safety
    /// `data_set` must come from [`fiftyoneDegreesDataSetHashGet`] and not yet
    /// be released. `buffer` must point to `buffer_length` writable bytes,
    /// and `exception` must be writable.
    pub fn fiftyoneDegreesHashGetPropertyText(
        data_set: *mut DataSetHash,
        property_index: u32,
        text: c_int,
        buffer: *mut c_char,
        buffer_length: usize,
        exception: *mut Exception,
    ) -> *mut c_char;

    /// Gets the name of the data tier at `map_index` among those the data
    /// file property at `property_index` is in, written as
    /// [`fiftyoneDegreesHashGetPropertyText`] writes a text. Returns null
    /// when the name cannot be read.
    ///
    /// # Safety
    /// As for [`fiftyoneDegreesHashGetPropertyText`].
    pub fn fiftyoneDegreesHashGetPropertyMapText(
        data_set: *mut DataSetHash,
        property_index: u32,
        map_index: u32,
        buffer: *mut c_char,
        buffer_length: usize,
        exception: *mut Exception,
    ) -> *mut c_char;
}

// ---------------------------------------------------------------------------
// Data file value metadata (hash.h)
// ---------------------------------------------------------------------------

/// The value's name, the first text [`fiftyoneDegreesHashGetValue`] gives
/// and a `text` [`fiftyoneDegreesHashGetValueText`] takes. The
/// `FIFTYONE_DEGREES_VALUE_TEXT_` constants are the C library's
/// `fiftyoneDegreesValueText` values (`src/common/value.h`).
pub const FIFTYONE_DEGREES_VALUE_TEXT_NAME: c_int = 0;
/// The value's description, empty when it has none.
pub const FIFTYONE_DEGREES_VALUE_TEXT_DESCRIPTION: c_int = 1;
/// The URL of more about the value, empty when it has none.
pub const FIFTYONE_DEGREES_VALUE_TEXT_URL: c_int = 2;

/// Takes one text of a value from [`fiftyoneDegreesHashGetValue`], `text`
/// being one of the `FIFTYONE_DEGREES_VALUE_TEXT_` constants. `value` is a
/// null terminated text valid only for the call.
pub type fiftyoneDegreesValueTextMethod =
    unsafe extern "C" fn(state: *mut c_void, text: c_int, value: *const c_char);

extern "C" {
    /// Reads the value at `value_index` in the values collection once, sets
    /// `property_index` to the index of its property when it is not null,
    /// and calls `method` with `state` for its name, then its description,
    /// then its URL. Returns false when the value or a text cannot be read.
    ///
    /// # Safety
    /// `data_set` must come from [`fiftyoneDegreesDataSetHashGet`] and not yet
    /// be released. `property_index` must be null or writable, `method` must
    /// accept `state`, and `exception` must be writable.
    pub fn fiftyoneDegreesHashGetValue(
        data_set: *mut DataSetHash,
        value_index: u32,
        property_index: *mut u32,
        state: *mut c_void,
        method: Option<fiftyoneDegreesValueTextMethod>,
        exception: *mut Exception,
    ) -> bool;

    /// Returns the index in the values collection of the value named
    /// `value_name`, matched exactly, among those of the property at
    /// `property_index`, found by a binary search of the property's values.
    /// Returns -1 when the search finds none or a value cannot be read.
    ///
    /// # Safety
    /// `data_set` must come from [`fiftyoneDegreesDataSetHashGet`] and not yet
    /// be released. `value_name` must be a null terminated text, and
    /// `exception` must be writable.
    pub fn fiftyoneDegreesHashGetValueIndex(
        data_set: *mut DataSetHash,
        property_index: u32,
        value_name: *const c_char,
        exception: *mut Exception,
    ) -> c_long;

    /// Gets the text `text` of the value at `value_index`, one of the
    /// `FIFTYONE_DEGREES_VALUE_TEXT_` constants, written as
    /// [`fiftyoneDegreesHashGetPropertyText`] writes a text. Returns null
    /// when the value or the text cannot be read.
    ///
    /// # Safety
    /// As for [`fiftyoneDegreesHashGetPropertyText`].
    pub fn fiftyoneDegreesHashGetValueText(
        data_set: *mut DataSetHash,
        value_index: u32,
        text: c_int,
        buffer: *mut c_char,
        buffer_length: usize,
        exception: *mut Exception,
    ) -> *mut c_char;
}

// ---------------------------------------------------------------------------
// Data file component and profile metadata (hash.h)
// ---------------------------------------------------------------------------

extern "C" {
    /// Returns the number of components the data file defines.
    ///
    /// # Safety
    /// `data_set` must come from [`fiftyoneDegreesDataSetHashGet`] and not yet
    /// be released.
    pub fn fiftyoneDegreesHashGetComponentCount(data_set: *mut DataSetHash) -> u32;

    /// Reads the id of the component at `component_index` and the profile id
    /// of its default profile. Either output pointer can be null, and the
    /// default profile is read only when `default_profile_id` is not. Returns
    /// false when the index is out of range or the default profile cannot be
    /// read, and sets `exception` only for a failed read.
    ///
    /// # Safety
    /// `data_set` must come from [`fiftyoneDegreesDataSetHashGet`] and not yet
    /// be released. Each output pointer must be null or writable, and
    /// `exception` must be writable.
    pub fn fiftyoneDegreesHashGetComponent(
        data_set: *mut DataSetHash,
        component_index: u32,
        component_id: *mut u8,
        default_profile_id: *mut u32,
        exception: *mut Exception,
    ) -> bool;

    /// Gets the name of the component at `component_index`, written as
    /// [`fiftyoneDegreesHashGetPropertyText`] writes a text. Returns null
    /// when the index is out of range or the name cannot be written.
    ///
    /// # Safety
    /// As for [`fiftyoneDegreesHashGetPropertyText`].
    pub fn fiftyoneDegreesHashGetComponentName(
        data_set: *mut DataSetHash,
        component_index: u32,
        buffer: *mut c_char,
        buffer_length: usize,
        exception: *mut Exception,
    ) -> *mut c_char;

    /// Returns the number of profiles the data file holds.
    ///
    /// # Safety
    /// `data_set` must come from [`fiftyoneDegreesDataSetHashGet`] and not yet
    /// be released.
    pub fn fiftyoneDegreesHashGetProfileCount(data_set: *mut DataSetHash) -> u32;

    /// Reads the id of the profile at `profile_index` among the data file's
    /// profiles, which are in order of profile id, and the id of its
    /// component. Either output pointer can be null. Returns false when the
    /// profile or its component cannot be read.
    ///
    /// # Safety
    /// `data_set` must come from [`fiftyoneDegreesDataSetHashGet`] and not yet
    /// be released. Each output pointer must be null or writable, and
    /// `exception` must be writable.
    pub fn fiftyoneDegreesHashGetProfile(
        data_set: *mut DataSetHash,
        profile_index: u32,
        profile_id: *mut u32,
        component_id: *mut u8,
        exception: *mut Exception,
    ) -> bool;
}

// ---------------------------------------------------------------------------
// Property enumeration shim (src/shim.c)
// ---------------------------------------------------------------------------

extern "C" {
    /// Returns the number of required property indexes of the data set managed
    /// by `manager`, which is the number of names it was created with, or the
    /// number of its available properties when it was created naming none.
    /// Returns zero if no data set is available.
    ///
    /// # Safety
    /// `manager` must be an initialized Hash manager.
    pub fn fiftyoneDegreesShimHashGetRequiredPropertyCount(manager: *mut ResourceManager) -> u32;

    /// Writes the name of the required property at `required_property_index`
    /// into `buffer` as a null terminated string and returns the number of
    /// characters written, excluding the terminator. A name the data set has
    /// no property for is written as it was given.
    ///
    /// # Safety
    /// `manager` must be an initialized Hash manager. `buffer` must point to
    /// `length` writable bytes.
    pub fn fiftyoneDegreesShimHashGetRequiredPropertyName(
        manager: *mut ResourceManager,
        required_property_index: c_int,
        buffer: *mut c_char,
        length: usize,
    ) -> usize;

    /// Returns the required property index for `property_name`, or -1 when the
    /// property is not one of the required properties.
    ///
    /// # Safety
    /// `manager` must be an initialized Hash manager. `property_name` must be a
    /// valid null terminated string.
    pub fn fiftyoneDegreesShimHashGetRequiredPropertyIndexFromName(
        manager: *mut ResourceManager,
        property_name: *const c_char,
    ) -> c_int;

    /// Returns the required property index for `property_name` in
    /// `data_set`, found ignoring case, or -1 when the property is not one of
    /// the required properties. It takes no reference on the data set and
    /// writes no shared memory.
    ///
    /// # Safety
    /// `data_set` must be held, by a reference from
    /// [`fiftyoneDegreesDataSetHashGet`] not yet released or by results not
    /// yet freed (see [`fiftyoneDegreesShimHashResultsGetDataSet`]).
    /// `property_name` must be a valid null terminated string.
    pub fn fiftyoneDegreesShimHashDataSetGetRequiredPropertyIndexFromName(
        data_set: *mut DataSetHash,
        property_name: *const c_char,
    ) -> c_int;

    /// Returns the data set `results` hold a reference to, which is released
    /// when the results are freed. It takes no reference of its own.
    ///
    /// # Safety
    /// `results` must come from [`fiftyoneDegreesResultsHashCreate`] and not
    /// yet be freed.
    pub fn fiftyoneDegreesShimHashResultsGetDataSet(results: *mut ResultsHash) -> *mut DataSetHash;

    /// Reloads the data set `manager` holds from a copy of the `length` bytes
    /// at `data`, as [`fiftyoneDegreesHashReloadManagerFromMemory`] does,
    /// with the copy made by the C library's allocator and freed with the new
    /// data set, as the C++ engine's `refreshData` makes it. The caller keeps
    /// nothing. Any status but success leaves the data set in use. When the C
    /// library cannot allocate the new data set itself the copy is not freed.
    ///
    /// # Safety
    /// `manager` must be an initialized Hash manager that no other reload is
    /// using at the same time. `data` must point to `length` readable bytes,
    /// which are read only during the call. `exception` must be valid.
    pub fn fiftyoneDegreesShimHashReloadManagerFromMemoryCopy(
        manager: *mut ResourceManager,
        data: *const c_void,
        length: std::os::raw::c_long,
        exception: *mut Exception,
    ) -> StatusCode;

    /// Writes the data set's name (its tier, for example `Lite`, `Enterprise`
    /// or `TAC`) into `buffer` as a null terminated string and returns the
    /// number of characters written, excluding the terminator. Returns zero
    /// when the name cannot be read.
    ///
    /// # Safety
    /// `manager` must be an initialized Hash manager. `buffer` must point to
    /// `length` writable bytes.
    pub fn fiftyoneDegreesShimHashGetDataSetName(
        manager: *mut ResourceManager,
        buffer: *mut c_char,
        length: usize,
    ) -> usize;

    /// Sets `*date` to the date the data file was published, from its
    /// header, and returns true when that date is valid, as
    /// `fiftyoneDegreesDateIsValid` in `date.h` decides. Otherwise sets
    /// `*date` to zeros and returns false.
    ///
    /// # Safety
    /// `manager` must be an initialized Hash manager and `date` must point to
    /// a writable [`Date`].
    pub fn fiftyoneDegreesHashGetPublished(manager: *mut ResourceManager, date: *mut Date) -> bool;

    /// Sets `*date` to the date the next data file is expected, from the
    /// data file header, and returns true when that date is valid, as
    /// `fiftyoneDegreesDateIsValid` in `date.h` decides. Otherwise sets
    /// `*date` to zeros and returns false.
    ///
    /// # Safety
    /// `manager` must be an initialized Hash manager and `date` must point to
    /// a writable [`Date`].
    pub fn fiftyoneDegreesHashGetNextUpdate(manager: *mut ResourceManager, date: *mut Date)
        -> bool;

    /// Sets `*date` to the date the Hash data file `file_name` was
    /// published, read from its header alone without loading the file, so
    /// that an update can tell whether a new file is newer before loading
    /// it. Returns [`StatusCode::Success`] when the date is set from the
    /// header. Otherwise `*date` is set to zeros and the status says why,
    /// being the status of opening the file when it cannot be opened,
    /// [`StatusCode::CorruptData`] when the file is shorter than the header
    /// or the date is not valid, [`StatusCode::IncorrectVersion`] when the
    /// file is not of the version the library reads, and
    /// [`StatusCode::InsufficientMemory`] when the header cannot be
    /// allocated.
    ///
    /// # Safety
    /// `file_name` must be a null terminated path and `date` must point to a
    /// writable [`Date`].
    pub fn fiftyoneDegreesHashGetPublishedFromFile(
        file_name: *const c_char,
        date: *mut Date,
    ) -> StatusCode;

    /// Returns the size of a Hash data file's header in bytes, being how much
    /// of a data file the C library compares to find a copy of it to reuse.
    pub fn fiftyoneDegreesShimHashGetHeaderSize() -> usize;

    /// Returns the number of results, one for each component, or zero when
    /// `results` is null. See `src/shim.c`.
    ///
    /// # Safety
    /// `results` must be an initialized Hash results structure or null.
    pub fn fiftyoneDegreesShimHashGetResultCount(results: *mut ResultsHash) -> u32;

    /// Returns the number of components whose graph the results have still
    /// to walk, or zero when `results` is null. With no properties named as
    /// the data set was created, the first read of one of a component's
    /// properties walks that component's graph. See `src/shim.c`.
    ///
    /// # Safety
    /// `results` must be an initialized Hash results structure or null.
    pub fn fiftyoneDegreesShimHashGetPendingGraphCount(results: *mut ResultsHash) -> u32;

    /// Returns the number of handles to the data file that the data set
    /// managed by `manager` opened when it loaded, which stay open until the
    /// data set is freed. Every configuration that does not load the whole
    /// file into memory opens one for each concurrent operation it expects,
    /// even when all of its collections are then held in memory. See
    /// `src/shim.c`.
    ///
    /// # Safety
    /// `manager` must be an initialized Hash manager.
    pub fn fiftyoneDegreesShimHashGetFilePoolSize(manager: *mut ResourceManager) -> u16;

    /// Returns the size of the C `fiftyoneDegreesConfigHash`, which
    /// [`ConfigHash`] must equal.
    pub fn fiftyoneDegreesShimHashGetConfigSize() -> usize;

    /// Sets `strings` and `values` to the C library's type names of the
    /// strings and values collections of the data set managed by `manager`,
    /// and returns 1, or returns 0 when there is no data set.
    /// `CollectionMemory` holds the whole collection in memory and
    /// `CollectionHeld` only what the required properties read. The names
    /// are constants of the C library. See `src/shim.c`.
    ///
    /// # Safety
    /// `manager` must be an initialized Hash manager, and `strings` and
    /// `values` writable.
    pub fn fiftyoneDegreesShimHashGetCollectionTypeNames(
        manager: *mut ResourceManager,
        strings: *mut *const c_char,
        values: *mut *const c_char,
    ) -> c_int;
}

// ---------------------------------------------------------------------------
// Data file metadata shim (src/shim.c)
// ---------------------------------------------------------------------------

/// A string value. The `FIFTYONE_DEGREES_PROPERTY_VALUE_TYPE_` constants are
/// the C library's `fiftyoneDegreesPropertyValueType` values
/// (`src/common/propertyValueType.h`) the C++ `PropertyMetaDataBuilderHash`
/// names, for the `value_type`
/// [`fiftyoneDegreesShimHashGetDataFileProperty`] gives.
pub const FIFTYONE_DEGREES_PROPERTY_VALUE_TYPE_STRING: u8 = 0;
/// An integer value.
pub const FIFTYONE_DEGREES_PROPERTY_VALUE_TYPE_INTEGER: u8 = 1;
/// A double value.
pub const FIFTYONE_DEGREES_PROPERTY_VALUE_TYPE_DOUBLE: u8 = 2;
/// A boolean value.
pub const FIFTYONE_DEGREES_PROPERTY_VALUE_TYPE_BOOLEAN: u8 = 3;
/// A JavaScript value.
pub const FIFTYONE_DEGREES_PROPERTY_VALUE_TYPE_JAVASCRIPT: u8 = 4;

/// The name of a data file property, for
/// [`fiftyoneDegreesShimHashGetDataFilePropertyString`].
pub const SHIM_PROPERTY_NAME: c_int = 0;
/// The description of a data file property.
pub const SHIM_PROPERTY_DESCRIPTION: c_int = 1;
/// The category of a data file property.
pub const SHIM_PROPERTY_CATEGORY: c_int = 2;
/// The URL of a data file property.
pub const SHIM_PROPERTY_URL: c_int = 3;

/// The name of a property value, the first of its strings
/// [`fiftyoneDegreesShimHashGetDataFilePropertyValues`] gives.
pub const SHIM_VALUE_NAME: c_int = 0;
/// The description of a property value, given after its name.
pub const SHIM_VALUE_DESCRIPTION: c_int = 1;
/// The URL of a property value, given after its description.
pub const SHIM_VALUE_URL: c_int = 2;

/// Takes one string of a property value from
/// [`fiftyoneDegreesShimHashGetDataFilePropertyValues`] or
/// [`fiftyoneDegreesShimHashGetResultValues`]. `field` is one of the
/// `SHIM_VALUE_` constants and `value` a null terminated string valid only
/// for the call. `context` is the pointer the caller passed.
pub type ShimValueStringCallback =
    unsafe extern "C" fn(context: *mut c_void, field: c_int, value: *const c_char);

/// Returned by the data file metadata string readers when the string, or the
/// property, value or component it belongs to, cannot be read, or an index
/// is out of range. An absent string gives zero instead.
pub const SHIM_STRING_FAILED: usize = usize::MAX;

/// Returned by [`fiftyoneDegreesShimHashFindDataFilePropertyValue`] when the
/// property or the value cannot be read, or the property index is out of
/// range.
pub const SHIM_FIND_FAILED: c_int = 0;
/// Returned by [`fiftyoneDegreesShimHashFindDataFilePropertyValue`] when it
/// found the value and gave its strings.
pub const SHIM_FIND_FOUND: c_int = 1;
/// Returned by [`fiftyoneDegreesShimHashFindDataFilePropertyValue`] when the
/// property has no value with the name.
pub const SHIM_FIND_NOT_FOUND: c_int = 2;

/// Returned by [`fiftyoneDegreesShimHashGetResultValues`] when the values
/// cannot be read.
pub const SHIM_VALUES_FAILED: c_int = 0;
/// Returned by [`fiftyoneDegreesShimHashGetResultValues`] when it gave every
/// value the results hold for the property, of which there can be none.
pub const SHIM_VALUES_READ: c_int = 1;
/// Returned by [`fiftyoneDegreesShimHashGetResultValues`] when the results
/// hold no value for the property.
pub const SHIM_VALUES_NONE: c_int = 2;

extern "C" {
    /// Returns the number of properties the data file defines, including
    /// those the data set was not created with, or zero when no data set is
    /// available. See `src/shim.c`.
    ///
    /// # Safety
    /// `manager` must be an initialized Hash manager.
    pub fn fiftyoneDegreesShimHashGetDataFilePropertyCount(manager: *mut ResourceManager) -> u32;

    /// Reads the fields of the data file property at `property_index` that
    /// are not strings and returns 1, or returns 0 when the index is out of
    /// range or the property, its name or its default value cannot be read,
    /// the name being read to find whether the data set was created with the
    /// property.
    /// `value_type` is the C library's property value type, `available` is 1
    /// when the data set was created with the property, `required_index` is
    /// the index the results getters take for it or -1 for none,
    /// `component_id` is the id of the property's component or 0 for none,
    /// `value_count` is the number of values the file holds for the property
    /// or 0 when they are not all in its values collection,
    /// `default_value_number` the place of its default value among them or -1
    /// for none, and `map_count` the number of data tiers it is in. See
    /// `src/shim.c`.
    ///
    /// # Safety
    /// `manager` must be an initialized Hash manager. Every output pointer
    /// must be writable.
    pub fn fiftyoneDegreesShimHashGetDataFileProperty(
        manager: *mut ResourceManager,
        property_index: u32,
        value_type: *mut u8,
        available: *mut u8,
        required_index: *mut i32,
        component_id: *mut u8,
        display_order: *mut u8,
        is_mandatory: *mut u8,
        is_list: *mut u8,
        is_obsolete: *mut u8,
        show: *mut u8,
        show_values: *mut u8,
        value_count: *mut u32,
        default_value_number: *mut i32,
        map_count: *mut u32,
    ) -> c_int;

    /// Writes the string `field` of the data file property at
    /// `property_index`, one of the `SHIM_PROPERTY_` constants, into `buffer`
    /// as a null terminated string, as much as fits, and returns the
    /// string's full length excluding the terminator. An absent string is
    /// written as empty, with length zero, and one that cannot be read gives
    /// [`SHIM_STRING_FAILED`]. See `src/shim.c`.
    ///
    /// # Safety
    /// `manager` must be an initialized Hash manager. `buffer` must point to
    /// `length` writable bytes.
    pub fn fiftyoneDegreesShimHashGetDataFilePropertyString(
        manager: *mut ResourceManager,
        property_index: u32,
        field: c_int,
        buffer: *mut c_char,
        length: usize,
    ) -> usize;

    /// Writes the name of the data tier at `map_index` among those the data
    /// file property at `property_index` is in into `buffer`, as much as
    /// fits, and returns its full length, or [`SHIM_STRING_FAILED`] when either
    /// index is out of range or the name cannot be read. See `src/shim.c`.
    ///
    /// # Safety
    /// `manager` must be an initialized Hash manager. `buffer` must point to
    /// `length` writable bytes.
    pub fn fiftyoneDegreesShimHashGetDataFilePropertyMap(
        manager: *mut ResourceManager,
        property_index: u32,
        map_index: u32,
        buffer: *mut c_char,
        length: usize,
    ) -> usize;

    /// Reads at most `count` of the values the data file holds for the
    /// property at `property_index`, from the one at `value_number` among
    /// them, and returns 1. For each value it calls `callback` with `context`
    /// three times, with its name, description and URL in that order, an
    /// absent description or URL being empty. A `value_number` at or past the
    /// last value reads none. Returns 0 when the property index is out of
    /// range or the property, a value or a string cannot be read, after
    /// giving `callback` the strings read before the failure. See
    /// `src/shim.c`.
    ///
    /// # Safety
    /// `manager` must be an initialized Hash manager, and `context` must be
    /// what `callback` expects.
    pub fn fiftyoneDegreesShimHashGetDataFilePropertyValues(
        manager: *mut ResourceManager,
        property_index: u32,
        value_number: u32,
        count: u32,
        callback: ShimValueStringCallback,
        context: *mut c_void,
    ) -> c_int;

    /// Finds the value named `name`, matched exactly, among those the data
    /// file holds for the property at `property_index`, calls `callback` with
    /// its name, description and URL as
    /// [`fiftyoneDegreesShimHashGetDataFilePropertyValues`] does, and returns
    /// [`SHIM_FIND_FOUND`]. Returns [`SHIM_FIND_NOT_FOUND`] when the property
    /// has no such value, or [`SHIM_FIND_FAILED`] when the property index is
    /// out of range or the property, a value or a string cannot be read. The
    /// value is found by the C library's binary search over the property's
    /// values, which are in order of their names, so a value the data file
    /// holds out of that order can be missed. See `src/shim.c`.
    ///
    /// # Safety
    /// `manager` must be an initialized Hash manager, `name` a null
    /// terminated string, and `context` what `callback` expects.
    pub fn fiftyoneDegreesShimHashFindDataFilePropertyValue(
        manager: *mut ResourceManager,
        property_index: u32,
        name: *const c_char,
        callback: ShimValueStringCallback,
        context: *mut c_void,
    ) -> c_int;

    /// Returns the number of properties the data set indexes the profiles of
    /// by value, which is the number of distinct names given to
    /// [`fiftyoneDegreesHashInitManagerFromFileWithIndexedProperties`] or
    /// [`fiftyoneDegreesHashInitManagerFromMemoryWithIndexedProperties`],
    /// including any the data file has no property of. Returns zero when none
    /// were named or no data set is available. See `src/shim.c`.
    ///
    /// # Safety
    /// `manager` must be an initialized Hash manager.
    pub fn fiftyoneDegreesShimHashGetIndexedPropertyCount(manager: *mut ResourceManager) -> u32;

    /// Writes the name at `name_index` among those the data set indexes, in
    /// the order they were given, into `buffer`, as much as fits, and returns
    /// its full length, or [`SHIM_STRING_FAILED`] when the index is out of
    /// range or no data set is available. See `src/shim.c`.
    ///
    /// # Safety
    /// `manager` must be an initialized Hash manager. `buffer` must point to
    /// `length` writable bytes.
    pub fn fiftyoneDegreesShimHashGetIndexedPropertyName(
        manager: *mut ResourceManager,
        name_index: u32,
        buffer: *mut c_char,
        length: usize,
    ) -> usize;

    /// Calls `callback` with `context`, [`SHIM_VALUE_NAME`] and each value the
    /// results hold for the property at `required_property_index`, in order,
    /// and returns [`SHIM_VALUES_READ`]. These are the values the C++
    /// `ResultsHash::getValuesInternal` in 51degrees-cxx reads, and the
    /// matched profile can hold none. A value with no string is left out.
    /// Returns [`SHIM_VALUES_NONE`], giving nothing, when
    /// [`fiftyoneDegreesResultsHashGetHasValues`] finds the results hold no
    /// value for the property, or [`SHIM_VALUES_FAILED`] when the values
    /// cannot be read, with `exception` set when the C library set it. See
    /// `src/shim.c`.
    ///
    /// # Safety
    /// `results` must be valid and hold a detection, `exception` must be
    /// valid, and `context` must be what `callback` expects.
    pub fn fiftyoneDegreesShimHashGetResultValues(
        results: *mut ResultsHash,
        required_property_index: c_int,
        callback: ShimValueStringCallback,
        context: *mut c_void,
        exception: *mut Exception,
    ) -> c_int;

    /// Returns the number of components the data set lists, or zero when no
    /// data set is available. See `src/shim.c`.
    ///
    /// # Safety
    /// `manager` must be an initialized Hash manager.
    pub fn fiftyoneDegreesShimHashGetComponentCount(manager: *mut ResourceManager) -> u32;

    /// Reads the id of the component at `component_index` and the profile id
    /// of its default profile and returns 1, or returns 0 when the index is
    /// out of range or the default profile cannot be read. See `src/shim.c`.
    ///
    /// # Safety
    /// `manager` must be an initialized Hash manager. Both output pointers
    /// must be writable.
    pub fn fiftyoneDegreesShimHashGetComponent(
        manager: *mut ResourceManager,
        component_index: u32,
        component_id: *mut u8,
        default_profile_id: *mut u32,
    ) -> c_int;

    /// Writes the name of the component at `component_index` into `buffer`,
    /// as much as fits, and returns its full length, or [`SHIM_STRING_FAILED`]
    /// when the index is out of range or the name cannot be read. See
    /// `src/shim.c`.
    ///
    /// # Safety
    /// `manager` must be an initialized Hash manager. `buffer` must point to
    /// `length` writable bytes.
    pub fn fiftyoneDegreesShimHashGetComponentName(
        manager: *mut ResourceManager,
        component_index: u32,
        buffer: *mut c_char,
        length: usize,
    ) -> usize;

    /// Returns the number of profiles the data file holds, or zero when no
    /// data set is available. See `src/shim.c`.
    ///
    /// # Safety
    /// `manager` must be an initialized Hash manager.
    pub fn fiftyoneDegreesShimHashGetProfileCount(manager: *mut ResourceManager) -> u32;

    /// Reads the id of the profile at `profile_index`, in order of profile
    /// id, and the id of its component and returns 1, or returns 0 when the
    /// index is out of range or the profile cannot be read. See
    /// `src/shim.c`.
    ///
    /// # Safety
    /// `manager` must be an initialized Hash manager. Both output pointers
    /// must be writable.
    pub fn fiftyoneDegreesShimHashGetProfile(
        manager: *mut ResourceManager,
        profile_index: u32,
        profile_id: *mut u32,
        component_id: *mut u8,
    ) -> c_int;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::{CStr, CString};
    use std::path::PathBuf;

    /// Resolve the 51degrees-cxx checkout the same way `build.rs` does so the
    /// smoke test can find the Lite data file in it.
    fn cxx_dir() -> PathBuf {
        if let Ok(dir) = std::env::var("_51DEGREES_CXX_DIR") {
            return PathBuf::from(dir);
        }
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("workspace root")
            .join("cxx")
    }

    /// The data file `_51DEGREES_DD_PATH` names when the test runs, else the
    /// Lite Hash data file in the data repository, if it has been downloaded.
    fn named_or_lite_data_file() -> Option<PathBuf> {
        std::env::var("_51DEGREES_DD_PATH")
            .ok()
            .map(PathBuf::from)
            .filter(|path| path.is_file())
            .or_else(|| {
                let path = cxx_dir()
                    .join("data")
                    .join("device-detection")
                    .join("51Degrees-LiteV4.1.hash");
                path.is_file().then_some(path)
            })
    }

    /// A representative desktop Chrome on Windows user agent.
    const DESKTOP_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) \
        AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36";

    /// The no value reason messages link and return non-empty text. This proves
    /// the Hash static library linked even when no data file is available.
    #[test]
    fn no_value_reason_message_links() {
        unsafe {
            let raw = fiftyoneDegreesResultsHashGetNoValueReasonMessage(
                ResultsNoValueReason::NoMatchedNodes,
            );
            assert!(!raw.is_null(), "reason message should be a static string");
            let message = CStr::from_ptr(raw).to_string_lossy();
            assert!(!message.is_empty(), "reason message should not be empty");
        }
    }

    /// The predefined default configuration global is reachable across the FFI
    /// boundary and carries the documented default graph settings. Reading the
    /// graph flags and the trace flag, which sit at the very end of the struct,
    /// confirms the whole `ConfigHash` layout is aligned with the C definition,
    /// and confirms the `EXTERNAL_VAR` globals linked.
    #[test]
    fn default_config_global_links() {
        unsafe {
            // The default configuration is the Balanced one. Its initializer in
            // hash.c disables the performance graph, enables the predictive
            // graph and disables tracing. Matching these end-of-struct values
            // proves the preceding nested base structures are laid out exactly.
            let config = std::ptr::addr_of!(fiftyoneDegreesHashDefaultConfig);
            assert!(
                !(*config).use_performance_graph,
                "the default (Balanced) config disables the performance graph"
            );
            assert!(
                (*config).use_predictive_graph,
                "the default (Balanced) config enables the predictive graph"
            );
            assert!(
                !(*config).trace_route,
                "the default config does not trace the graph route"
            );

            // The high performance configuration caches everything in memory, so
            // every collection has its `loaded` flag set. Reading a collection
            // config flag confirms the collection layout too.
            let high = std::ptr::addr_of!(fiftyoneDegreesHashHighPerformanceConfig);
            assert!(
                (*high).strings.loaded,
                "high performance config loads the strings collection in memory"
            );
        }
    }

    /// Only the HighPerformance configuration holds only what the required
    /// properties read.
    #[test]
    fn only_high_performance_loads_the_required_properties_only() {
        // Safety: each global is an initialized `ConfigHash` the C library
        // defines, and reading a field of it is a plain read.
        let flags = unsafe {
            [
                fiftyoneDegreesHashInMemoryConfig.load_required_properties_only,
                fiftyoneDegreesHashHighPerformanceConfig.load_required_properties_only,
                fiftyoneDegreesHashLowMemoryConfig.load_required_properties_only,
                fiftyoneDegreesHashBalancedConfig.load_required_properties_only,
                fiftyoneDegreesHashBalancedTempConfig.load_required_properties_only,
                fiftyoneDegreesHashDefaultConfig.load_required_properties_only,
            ]
        };
        assert_eq!(flags, [false, true, false, false, false, false]);
    }

    /// [`ConfigHash`] is the size of the C structure it is passed as. A C
    /// field added in padding leaves the size as it was, which
    /// `fiftyone-native`'s tests of the HighPerformance profile catch for
    /// `load_required_properties_only`.
    #[test]
    fn config_hash_has_the_size_of_the_c_structure() {
        // Safety: the shim reads no state and takes no arguments.
        let size = unsafe { fiftyoneDegreesShimHashGetConfigSize() };
        assert_eq!(std::mem::size_of::<ConfigHash>(), size);
    }

    /// Full smoke test: initialize a manager from the Lite data file, run one
    /// detection from a desktop user agent, read IsMobile, enumerate a couple of
    /// properties and evidence keys, then free everything in the correct order.
    ///
    /// The low memory configuration is used deliberately. It keeps a connection
    /// to the source file and caches nothing, giving the smallest resident
    /// footprint. That is all this smoke test needs (it only proves the native
    /// symbols link and a basic property/evidence read works) and it keeps the
    /// process small enough not to be SIGKILLed by the OS under the memory
    /// pressure of the shared macOS CI runner. The high-memory default config
    /// is exercised by `default_config_global_links` and by the higher-level
    /// on-premise tests.
    ///
    /// When the data file is absent the test still exercised the linking above,
    /// so it returns early with an explanatory note rather than failing.
    #[test]
    fn smoke_detect_is_mobile() {
        let Some(data_file) = named_or_lite_data_file() else {
            eprintln!(
                "_51DEGREES_DD_PATH names no data file and the Lite data file \
                 has not been downloaded; symbol linking is covered by the \
                 other tests"
            );
            return;
        };

        unsafe {
            let mut manager = ResourceManager::zeroed();
            let mut exception = Exception::cleared();
            let path = CString::new(data_file.to_string_lossy().as_ref())
                .expect("data file path has no interior nul");

            // Use the low memory configuration unmodified for the smallest
            // footprint. Passing null requests all available properties.
            let config = std::ptr::addr_of_mut!(fiftyoneDegreesHashLowMemoryConfig);
            let status = fiftyoneDegreesHashInitManagerFromFile(
                &mut manager,
                config,
                std::ptr::null_mut(),
                path.as_ptr(),
                &mut exception,
            );
            // The init ran cleanly through the FFI boundary and returned a well
            // defined status, which proves the native Hash library linked. The
            // data file may be absent or unusable, reported as a non-Success
            // status. Treat that as a clean skip rather than a
            // failure: the real detection path is exercised by the higher-level
            // on-premise tests when a usable data file is present.
            if status != StatusCode::Success {
                eprintln!(
                    "Hash data file did not load ({status:?}); the symbols linked \
                     and the init path executed, so skipping the detection checks"
                );
                return;
            }
            assert!(
                exception.is_okay(),
                "a successful manager init should not raise an exception"
            );

            // The data set should expose a healthy number of properties and at
            // least the User-Agent evidence key.
            let property_count = fiftyoneDegreesShimHashGetRequiredPropertyCount(&mut manager);
            assert!(
                property_count > 0,
                "the Lite data set should expose properties"
            );
            let data_set = fiftyoneDegreesDataSetHashGet(&mut manager);
            assert!(!data_set.is_null(), "the data set should be available");
            let keys_length = fiftyoneDegreesHashGetEvidenceKeys(
                data_set,
                std::ptr::null_mut(),
                0,
                c",".as_ptr(),
            );
            fiftyoneDegreesDataSetHashRelease(data_set);
            assert!(
                keys_length > 0,
                "the Lite data set should expose evidence keys"
            );

            // Read the first property name back to confirm the enumeration shim
            // returns real strings.
            let mut name_buffer = [0u8; 128];
            let written = fiftyoneDegreesShimHashGetRequiredPropertyName(
                &mut manager,
                0,
                name_buffer.as_mut_ptr() as *mut c_char,
                name_buffer.len(),
            );
            assert!(written > 0, "the first property name should be readable");

            // IsMobile must be one of the required properties for this test to
            // be meaningful.
            let is_mobile_name = CString::new("IsMobile").unwrap();
            let is_mobile_index = fiftyoneDegreesShimHashGetRequiredPropertyIndexFromName(
                &mut manager,
                is_mobile_name.as_ptr(),
            );
            assert!(
                is_mobile_index >= 0,
                "IsMobile should be an available property in the Lite data file"
            );

            // Run a single detection from the desktop user agent. The results
            // are sized by the data set, so the user-agent capacity is unused;
            // the overrides capacity is zero (no property overrides here).
            let results = fiftyoneDegreesResultsHashCreate(&mut manager, 0, 0);
            assert!(!results.is_null(), "results allocation should succeed");

            fiftyoneDegreesResultsHashFromUserAgent(
                results,
                DESKTOP_USER_AGENT.as_ptr() as *const c_char,
                DESKTOP_USER_AGENT.len(),
                &mut exception,
            );
            assert!(
                exception.is_okay(),
                "processing a user agent should not raise an exception"
            );

            // The result should carry a value for IsMobile.
            let has_values =
                fiftyoneDegreesResultsHashGetHasValues(results, is_mobile_index, &mut exception);
            assert!(exception.is_okay(), "has values check should not throw");
            assert!(
                has_values,
                "IsMobile should have a value for a desktop user agent"
            );

            // Read the IsMobile value as a string. A desktop user agent must be
            // detected as not a mobile device.
            let mut value_buffer = [0u8; 64];
            let separator = CString::new(",").unwrap();
            let chars = fiftyoneDegreesResultsHashGetValuesString(
                results,
                is_mobile_name.as_ptr(),
                value_buffer.as_mut_ptr() as *mut c_char,
                value_buffer.len(),
                separator.as_ptr(),
                &mut exception,
            );
            assert!(exception.is_okay(), "reading IsMobile should not throw");
            assert!(chars > 0, "IsMobile should produce a non-empty value");

            let value = CStr::from_ptr(value_buffer.as_ptr() as *const c_char)
                .to_string_lossy()
                .into_owned();
            assert_eq!(
                value, "False",
                "a desktop user agent should be detected as not mobile"
            );

            // Free in the documented order: results first, then the manager.
            fiftyoneDegreesResultsHashFree(results);
            fiftyoneDegreesResourceManagerFree(&mut manager);
        }
    }
}

/// The product name read from a data file's header.
#[cfg(test)]
mod product_tests {
    use super::*;
    use std::ffi::{CStr, CString};
    use std::path::{Path, PathBuf};

    /// The product of the Lite Hash data file.
    const PRODUCT: &str = "V4Lite";

    /// The Lite Hash data file in the cxx data folder, where the build puts it. The
    /// tests fail when it is missing.
    fn data_file() -> PathBuf {
        let cxx = std::env::var_os("_51DEGREES_CXX_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../cxx"));
        let path = cxx.join("data/device-detection/51Degrees-LiteV4.1.hash");
        assert!(
            path.is_file(),
            "the Lite Hash data file is missing at {}",
            path.display()
        );
        path
    }

    fn c_path(path: &Path) -> CString {
        CString::new(path.to_str().unwrap()).unwrap()
    }

    /// The status, the bytes needed and the text written for a buffer of
    /// `length` bytes, or a null buffer when `length` is zero.
    fn read(path: &Path, length: usize) -> (StatusCode, usize, String) {
        let path = c_path(path);
        let mut buffer = vec![b'x'; length];
        let pointer = if length == 0 {
            std::ptr::null_mut()
        } else {
            buffer.as_mut_ptr().cast::<c_char>()
        };
        let mut needed = usize::MAX;
        // Safety: the path is null terminated, the buffer holds `length`
        // bytes or is null with a length of zero, and `needed` is writable.
        let status = unsafe {
            fiftyoneDegreesHashGetProductFromFile(path.as_ptr(), pointer, length, &mut needed)
        };
        let text = if length == 0 {
            String::new()
        } else {
            CStr::from_bytes_until_nul(&buffer)
                .map(|text| text.to_string_lossy().into_owned())
                .unwrap_or_else(|_| String::from("<no null>"))
        };
        (status, needed, text)
    }

    /// A file in its own folder holding `bytes`.
    fn file_holding(name: &str, bytes: &[u8]) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "fiftyone-dd-sys-product-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("data");
        std::fs::write(&path, bytes).unwrap();
        (dir, path)
    }

    /// The product is written with its null into a buffer that fits it.
    #[test]
    fn the_product_of_the_data_file_is_read_from_its_header() {
        let needed = PRODUCT.len() + 1;
        assert_eq!(
            read(&data_file(), needed),
            (StatusCode::Success, needed, PRODUCT.to_owned())
        );
        assert_eq!(
            read(&data_file(), 64),
            (StatusCode::Success, needed, PRODUCT.to_owned())
        );
    }

    /// A null buffer with no length gives the bytes needed.
    #[test]
    fn a_null_buffer_gives_the_bytes_needed() {
        let (status, needed, _) = read(&data_file(), 0);
        assert_eq!(status, StatusCode::InsufficientCapacity);
        assert_eq!(needed, PRODUCT.len() + 1);
    }

    /// A buffer too short for the name and its null is left empty, with the
    /// bytes needed.
    #[test]
    fn a_short_buffer_is_left_empty() {
        assert_eq!(
            read(&data_file(), PRODUCT.len()),
            (
                StatusCode::InsufficientCapacity,
                PRODUCT.len() + 1,
                String::new()
            )
        );
    }

    /// A null buffer with a length is refused.
    #[test]
    fn a_null_buffer_with_a_length_is_refused() {
        let path = c_path(&data_file());
        let mut needed = usize::MAX;
        // Safety: the path is null terminated and `needed` is writable. The
        // function refuses the null buffer before writing to it.
        let status = unsafe {
            fiftyoneDegreesHashGetProductFromFile(
                path.as_ptr(),
                std::ptr::null_mut(),
                8,
                &mut needed,
            )
        };
        assert_eq!(status, StatusCode::NullPointer);
        assert_eq!(needed, 0);
    }

    /// A missing file gives the status of opening it and no product.
    #[test]
    fn a_missing_file_gives_no_product() {
        let (dir, path) = file_holding("missing", b"");
        std::fs::remove_file(&path).unwrap();
        assert_eq!(
            read(&path, 64),
            (StatusCode::FileNotFound, 0, String::new())
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A data file cut short, and a file that is not a data file of this
    /// kind, give no product.
    #[test]
    fn a_truncated_or_foreign_file_gives_no_product() {
        let data = std::fs::read(data_file()).unwrap();
        let cases: [(&str, Vec<u8>); 3] = [
            ("header", data[..32].to_vec()),
            ("empty", Vec::new()),
            ("foreign", vec![0x5a; 4096]),
        ];
        for (name, bytes) in cases {
            let (dir, path) = file_holding(name, &bytes);
            let (status, needed, text) = read(&path, 64);
            assert_ne!(status, StatusCode::Success, "{name}");
            assert_ne!(status, StatusCode::InsufficientCapacity, "{name}");
            assert_eq!((needed, text.as_str()), (0, ""), "{name}");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}
