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

//! The usage-sharing element.
//!
//! The usage-sharing element collects a filtered subset of the evidence from a
//! request, batches it into a GZip-compressed XML document and POSTs it to a
//! configurable 51Degrees endpoint on a background thread. It implements the
//! [usage-sharing-element specification](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/pipeline-elements/usage-sharing-element.md).
//!
//! # Architecture
//!
//! Processing follows the recommended producer/consumer design. The `process`
//! function does the minimum work on the request thread: apply the ignore
//! filter, roll the share dice, consult the repeat-evidence tracker, extract
//! the wanted evidence into a self-contained [`UsageRecord`], then hand it
//! to a bounded channel. A single background thread consumes the channel.
//! Once it holds the configured minimum entries it takes more until none
//! arrives within the take timeout or it holds twice the minimum, as the .NET
//! and Java pipelines do, then builds the XML and sends it.
//!
//! Usage sharing is expendable. A failure (a full queue, a send error, an
//! offline endpoint) is logged through the [`log`] facade and never disrupts
//! the rest of the pipeline, as the
//! [error-handling section](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/pipeline-elements/usage-sharing-element.md#error-handling)
//! requires. Each failed send is logged with what the endpoint answered, as
//! the specification's request detail requires, and the back-off below
//! bounds how many there can be. That entry leaves out each License Key,
//! sealed Human Confidence result, page id, transaction, and challenge in the
//! evidence sent, under any prefix. A full queue is logged at most once a
//! minute, with a count of the records discarded since the last message.
//!
//! # Back-off after failed sends
//!
//! Repeated failed sends pause sending, as the specification's
//! [back-off section](https://github.com/51Degrees/specifications/blob/706de1f0cb3edd560eb7fd7ef3bb19b93a4883dc/pipeline-specification/pipeline-elements/usage-sharing-element.md#back-off-after-failed-sends)
//! requires. When [`ShareUsageConfig::failures_to_enter_recovery`] sends
//! have failed within [`ShareUsageConfig::failures_window`], the background
//! thread sends nothing for [`ShareUsageConfig::initial_recovery_delay`].
//! The first send after a pause is a trial. If it fails the pause is
//! multiplied by [`ShareUsageConfig::recovery_multiplier`], up to
//! [`ShareUsageConfig::max_recovery_delay`], and if it succeeds the back-off
//! ends. Only the background thread waits, so processing carries on and its
//! records queue until the queue is full, and when a pause ends the queue
//! drains without waiting for more requests. A warning gives each pause and
//! an information message says when sending resumes. When the element is
//! dropped during a pause it sends nothing more, and logs how many queued
//! entries it discarded.
//!
//! # Closing
//!
//! Dropping the element sends what is still queued, for up to
//! [`SHARE_USAGE_CLOSE_TIMEOUT_MS`], as the specification's cleanup section
//! asks, so that a slow endpoint cannot hold up the process that drops it.
//! When that time runs out the background thread sends nothing more after
//! the send it is making, the entries still queued are discarded, and a
//! warning says how many.
//!
//! # What it shares
//!
//! The element accepts no evidence, so it never adds a key to the evidence a
//! pipeline accepts, and the cache keys, ETag and `Vary` header worked out
//! from that never depend on it. It shares instead what it finds, being every
//! evidence value in the flow data and, when a web integration gives the web
//! request as `server.http-request` (read with
//! [`Evidence::http_request`]), every value of that request. A key found in
//! both is shared once, with the evidence's value. Which of the keys it finds
//! are shared is decided by [`ShareUsageElement::shared_evidence_filter`], and
//! the `Referer` header is shared as the address of a page alone.
//! The ignore filter reads every key of the evidence. Of the web request it
//! reads the keys that are shared and the ones that are never passed on.
//!
//! # Transport and the `share-usage-transport` feature
//!
//! Actually sending anything over the network is gated behind the crate's
//! `share-usage-transport` Cargo feature, which is **off by default**. The
//! feature exists because the built-in transport uses a blocking `reqwest`
//! client, and `reqwest` does not build for `wasm32-wasip1`.
//!
//! - With the feature **off** (the default), the element is constructed with a
//!   no-op transport. It still samples, filters, batches and deduplicates
//!   evidence like any pipeline element, but each batch is dropped rather than
//!   transmitted, so **no connection to 51Degrees is ever opened**. This is the
//!   state of a plain `cargo build` of any crate that does not turn the feature
//!   on.
//! - With the feature **on**, [`ShareUsageElement::new`] and
//!   [`ShareUsageElement::with_defaults`] wire up the blocking `reqwest`
//!   transport that POSTs to the configured endpoint
//!   ([`SHARE_USAGE_DEFAULT_URL`](crate::constants::SHARE_USAGE_DEFAULT_URL) by
//!   default).
//!
//! Sending usage data therefore requires two opt-ins: the element must be
//! added to the pipeline, *and* `share-usage-transport` must be enabled. The
//! Device Detection and IP Intelligence facade crates make both by default,
//! through their `share-usage` feature. On a target where the built-in client
//! cannot run (such as `wasm32-wasip1`) the feature is left off and the
//! element runs with the no-op transport.
//!
//! # Receiving the records
//!
//! [`ShareUsageElement::with_sink`] hands each batch to a caller's
//! [`UsageSink`] in place of the built-in transport, whether or not the
//! feature is on. The sink gets the records and the document the built-in
//! transport would send, and can add its own elements to each record. An
//! error or a panic in the sink fails that batch alone.

use std::any::Any;
use std::borrow::Cow;
use std::collections::VecDeque;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError};
use std::sync::OnceLock;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use fiftyone_pipeline_core::constants::EVIDENCE_CLIENT_IP_KEY;
use fiftyone_pipeline_core::{
    passed_on_value, Error, Evidence, EvidenceKeyFilter, EvidenceKeyFilterWhitelist, FlowData,
    FlowElement, Pipeline, PropertyMetaData, Result,
};

use crate::constants::{
    EVIDENCE_SEQUENCE, EVIDENCE_SESSIONID, SHARE_USAGE_CLOSE_TIMEOUT_MS,
    SHARE_USAGE_DEFAULT_ADD_TIMEOUT_MS, SHARE_USAGE_DEFAULT_ELEMENT_DATA_KEY,
    SHARE_USAGE_DEFAULT_FAILURES_TO_ENTER_RECOVERY, SHARE_USAGE_DEFAULT_FAILURES_WINDOW_SECONDS,
    SHARE_USAGE_DEFAULT_INITIAL_RECOVERY_DELAY_SECONDS, SHARE_USAGE_DEFAULT_MAX_QUEUE_SIZE,
    SHARE_USAGE_DEFAULT_MAX_RECOVERY_DELAY_SECONDS, SHARE_USAGE_DEFAULT_MIN_ENTRIES_PER_MESSAGE,
    SHARE_USAGE_DEFAULT_RECOVERY_MULTIPLIER, SHARE_USAGE_DEFAULT_REPEAT_EVIDENCE_INTERVAL_MINUTES,
    SHARE_USAGE_DEFAULT_SHARE_PERCENTAGE, SHARE_USAGE_DEFAULT_TAKE_TIMEOUT_MS,
    SHARE_USAGE_DEFAULT_URL, SHARE_USAGE_FAILURES_TO_ENTER_RECOVERY_MAX,
    SHARE_USAGE_FAILURES_TO_ENTER_RECOVERY_MIN, SHARE_USAGE_FAILURES_WINDOW_SECONDS_MIN,
    SHARE_USAGE_RECOVERY_MULTIPLIER_MIN,
};
use crate::evidence_filter::{
    is_never_passed_on, EvidenceKeyFilterShareUsage, EvidenceKeyFilterShareUsageTracker,
};
use crate::sequence_element::parse_sequence;
use crate::share_usage_tracker::ShareUsageTracker;
use crate::usage_record::{write_document, StaticInfo, UsageRecord, Withheld};
use crate::usage_sink::{UsageBatch, UsageSink};

/// The smallest value accepted for the minimum entries per message. A message
/// needs at least one record.
pub const MIN_ENTRIES_PER_MESSAGE_FLOOR: usize = 1;

/// A message holds at most this many times the minimum entries per message.
const MAXIMUM_ENTRIES_MULTIPLE: usize = 2;

/// How long the built-in transport waits for the endpoint to answer.
#[cfg(feature = "share-usage-transport")]
const HTTP_TIMEOUT_SECONDS: u64 = 30;

/// The most characters of an endpoint's error response that are logged.
#[cfg(feature = "share-usage-transport")]
const MAX_LOGGED_RESPONSE_CHARACTERS: usize = 1000;

/// How long a request waits between attempts to add to a full queue, while
/// the add timeout has not run out.
const ADD_RETRY_INTERVAL_MILLISECONDS: u64 = 1;

/// The shortest gap between two log messages about the same kind of failure.
const LOG_INTERVAL_MILLISECONDS: u64 = 60_000;

/// The longest single wait during a pause after failed sends. A longer pause
/// is waited out in waits of this length.
const LONGEST_WAIT_SECONDS: u64 = 24 * 60 * 60;

/// Configuration for the usage-sharing element.
///
/// Build one with [`ShareUsageConfig::builder`]. Every field has a default that
/// matches the specification, so the common case is
/// `ShareUsageConfig::builder().build()`.
#[derive(Debug, Clone)]
pub struct ShareUsageConfig {
    share_percentage: f64,
    minimum_entries_per_message: usize,
    maximum_queue_size: usize,
    add_timeout: Duration,
    take_timeout: Duration,
    repeat_evidence_interval: Duration,
    share_usage_url: String,
    blocked_http_headers: Vec<String>,
    included_query_string_parameters: Option<Vec<String>>,
    share_all_evidence: bool,
    ignore_flow_data_evidence_filter: Vec<(String, String)>,
    failures_to_enter_recovery: u32,
    failures_window: Duration,
    initial_recovery_delay: Duration,
    max_recovery_delay: Duration,
    recovery_multiplier: f64,
    session_cookie_name: Option<String>,
}

impl ShareUsageConfig {
    /// Start building a configuration from the specification defaults.
    pub fn builder() -> ShareUsageConfigBuilder {
        ShareUsageConfigBuilder::new()
    }

    /// The approximate proportion of requests to share, `0.0..=1.0`.
    pub fn share_percentage(&self) -> f64 {
        self.share_percentage
    }

    /// The number of entries accumulated before a message is sent. A message
    /// holds up to twice this number.
    pub fn minimum_entries_per_message(&self) -> usize {
        self.minimum_entries_per_message
    }

    /// The maximum number of queued entries.
    pub fn maximum_queue_size(&self) -> usize {
        self.maximum_queue_size
    }

    /// The endpoint usage data is sent to.
    pub fn share_usage_url(&self) -> &str {
        &self.share_usage_url
    }

    /// The repeat-evidence interval, measured from the last share of
    /// matching evidence.
    pub fn repeat_evidence_interval(&self) -> Duration {
        self.repeat_evidence_interval
    }

    /// The evidence key and value pairs that stop a request being shared. Keys
    /// are lowercase.
    pub fn ignore_flow_data_evidence_filter(&self) -> &[(String, String)] {
        &self.ignore_flow_data_evidence_filter
    }

    /// How long a request waits for room when the queue is full.
    pub fn add_timeout(&self) -> Duration {
        self.add_timeout
    }

    /// How long the background thread waits for another entry once a
    /// message holds the minimum entries per message.
    pub fn take_timeout(&self) -> Duration {
        self.take_timeout
    }

    /// The HTTP headers that are not shared, as they were given. Unless all
    /// evidence is shared, the `cookie` header is not shared whether or not it
    /// is in this list.
    pub fn blocked_http_headers(&self) -> &[String] {
        &self.blocked_http_headers
    }

    /// The included query string parameters, as they were given.
    ///
    /// Deprecated, and has no effect. A query string or form parameter is
    /// shared only when its name starts with `51d_` or an element of the
    /// pipeline accepts it, whatever the configuration.
    pub fn included_query_string_parameters(&self) -> Option<&[String]> {
        self.included_query_string_parameters.as_deref()
    }

    /// True if every evidence value is shared, ignoring the blocked-header
    /// and query filters, apart from the keys that are never shared, which
    /// include every cookie whose name does not start with `51D_` (see
    /// [`EvidenceKeyFilterShareUsage`]).
    pub fn share_all_evidence(&self) -> bool {
        self.share_all_evidence
    }

    /// How many failed sends within [`failures_window`](Self::failures_window)
    /// pause sending.
    pub fn failures_to_enter_recovery(&self) -> u32 {
        self.failures_to_enter_recovery
    }

    /// The time over which failed sends are counted.
    pub fn failures_window(&self) -> Duration {
        self.failures_window
    }

    /// The length of the first pause after failed sends.
    pub fn initial_recovery_delay(&self) -> Duration {
        self.initial_recovery_delay
    }

    /// The longest a pause after failed sends can be.
    pub fn max_recovery_delay(&self) -> Duration {
        self.max_recovery_delay
    }

    /// What a pause is multiplied by each time the send tried when it ends
    /// fails.
    pub fn recovery_multiplier(&self) -> f64 {
        self.recovery_multiplier
    }

    /// The name of the session cookie when track session is on, or `None`
    /// when it is off. See [`ShareUsageConfigBuilder::track_session`].
    pub fn session_cookie_name(&self) -> Option<&str> {
        self.session_cookie_name.as_deref()
    }
}

/// The error for a recovery setting outside its range, in the words of the
/// `ArgumentOutOfRangeException` .NET's usage sharing builder throws.
pub(crate) fn out_of_range(parameter: &str, rule: &str, value: impl std::fmt::Display) -> Error {
    Error::configuration(format!(
        "{rule} (Parameter '{parameter}')\nActual value was {value}."
    ))
}

/// The rule for a setting that must be 1 or more.
pub(crate) const ONE_OR_MORE: &str = "Must be 1 or more.";

/// The rule for a setting that must be more than 0.
pub(crate) const MORE_THAN_ZERO: &str = "Must be more than 0.";

/// A recovery delay given as a number of seconds, as a configuration file
/// gives it, which must be more than 0. A number too large for a
/// [`Duration`] gives the longest one, and one too small gives the shortest
/// that is not zero.
pub(crate) fn recovery_delay_from_seconds(parameter: &str, seconds: f64) -> Result<Duration> {
    if seconds.is_nan() || seconds <= 0.0 {
        return Err(out_of_range(parameter, MORE_THAN_ZERO, seconds));
    }
    Ok(Duration::try_from_secs_f64(seconds)
        .map_or(Duration::MAX, |delay| delay.max(Duration::from_nanos(1))))
}

impl Default for ShareUsageConfig {
    fn default() -> Self {
        ShareUsageConfigBuilder::new().build()
    }
}

/// Builder for [`ShareUsageConfig`].
#[derive(Debug, Clone)]
pub struct ShareUsageConfigBuilder {
    config: ShareUsageConfig,
}

impl ShareUsageConfigBuilder {
    /// Create a builder primed with the specification defaults.
    pub fn new() -> Self {
        ShareUsageConfigBuilder {
            config: ShareUsageConfig {
                share_percentage: SHARE_USAGE_DEFAULT_SHARE_PERCENTAGE,
                minimum_entries_per_message: SHARE_USAGE_DEFAULT_MIN_ENTRIES_PER_MESSAGE,
                maximum_queue_size: SHARE_USAGE_DEFAULT_MAX_QUEUE_SIZE,
                add_timeout: Duration::from_millis(SHARE_USAGE_DEFAULT_ADD_TIMEOUT_MS),
                take_timeout: Duration::from_millis(SHARE_USAGE_DEFAULT_TAKE_TIMEOUT_MS),
                repeat_evidence_interval: Duration::from_secs(
                    SHARE_USAGE_DEFAULT_REPEAT_EVIDENCE_INTERVAL_MINUTES * 60,
                ),
                share_usage_url: SHARE_USAGE_DEFAULT_URL.to_owned(),
                blocked_http_headers: Vec::new(),
                included_query_string_parameters: None,
                share_all_evidence: false,
                ignore_flow_data_evidence_filter: Vec::new(),
                failures_to_enter_recovery: SHARE_USAGE_DEFAULT_FAILURES_TO_ENTER_RECOVERY,
                failures_window: Duration::from_secs(SHARE_USAGE_DEFAULT_FAILURES_WINDOW_SECONDS),
                initial_recovery_delay: Duration::from_secs_f64(
                    SHARE_USAGE_DEFAULT_INITIAL_RECOVERY_DELAY_SECONDS,
                ),
                max_recovery_delay: Duration::from_secs_f64(
                    SHARE_USAGE_DEFAULT_MAX_RECOVERY_DELAY_SECONDS,
                ),
                recovery_multiplier: SHARE_USAGE_DEFAULT_RECOVERY_MULTIPLIER,
                session_cookie_name: None,
            },
        }
    }

    /// Set the share percentage (`0.0..=1.0`). Values outside the range are
    /// clamped. Each request is in the sample with this probability. Returns
    /// `self` for chaining.
    pub fn share_percentage(mut self, share_percentage: f64) -> Self {
        self.config.share_percentage = share_percentage.clamp(0.0, 1.0);
        self
    }

    /// Set the minimum entries per message. Values below
    /// [`MIN_ENTRIES_PER_MESSAGE_FLOOR`] are raised to it. A message is sent
    /// once it holds this many entries and no more arrive within the take
    /// timeout, or once it holds twice this many. Returns `self` for chaining.
    pub fn minimum_entries_per_message(mut self, minimum_entries_per_message: usize) -> Self {
        self.config.minimum_entries_per_message =
            minimum_entries_per_message.max(MIN_ENTRIES_PER_MESSAGE_FLOOR);
        self
    }

    /// Set the maximum queue size. Returns `self` for chaining.
    pub fn maximum_queue_size(mut self, maximum_queue_size: usize) -> Self {
        self.config.maximum_queue_size = maximum_queue_size.max(1);
        self
    }

    /// Set how long a request waits for room when the queue is full. The
    /// request's data is discarded if no room appears in that time. A timeout
    /// too long to add to the clock, such as `Duration::MAX`, waits until there
    /// is room. Returns `self` for chaining.
    pub fn add_timeout(mut self, add_timeout: Duration) -> Self {
        self.config.add_timeout = add_timeout;
        self
    }

    /// Set how long the background thread waits for another entry once a
    /// message holds the minimum entries per message. The message is sent when
    /// none arrives in that time, or when it holds twice the minimum, as the
    /// .NET and Java pipelines do. Below the minimum the thread waits with no
    /// time limit, so an idle element uses no processor time. Returns `self`
    /// for chaining.
    pub fn take_timeout(mut self, take_timeout: Duration) -> Self {
        self.config.take_timeout = take_timeout;
        self
    }

    /// Set the repeat-evidence interval (the dedup window). Returns `self` for
    /// chaining.
    pub fn repeat_evidence_interval(mut self, interval: Duration) -> Self {
        self.config.repeat_evidence_interval = interval;
        self
    }

    /// Set the endpoint to send usage data to. Returns `self` for chaining.
    pub fn share_usage_url(mut self, url: impl Into<String>) -> Self {
        self.config.share_usage_url = url.into();
        self
    }

    /// Set the HTTP headers that must not be shared. Unless all evidence is
    /// shared, the `cookie` header is blocked whether or not it is in this
    /// list. Returns `self` for chaining.
    pub fn blocked_http_headers<I, S>(mut self, headers: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.config.blocked_http_headers = headers.into_iter().map(Into::into).collect();
        self
    }

    /// Set the included query string parameters. Returns `self` for
    /// chaining.
    ///
    /// Deprecated, and has no effect. A query string or form parameter is
    /// shared only when its name starts with `51d_` or an element of the
    /// pipeline accepts it, whatever the configuration.
    pub fn included_query_string_parameters<I, S>(mut self, params: Option<I>) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.config.included_query_string_parameters =
            params.map(|p| p.into_iter().map(Into::into).collect());
        self
    }

    /// Share every evidence value, ignoring the blocked-header and query
    /// filters, apart from the keys that are never shared, which include
    /// every cookie whose name does not start with `51D_` (see
    /// [`EvidenceKeyFilterShareUsage`]). Returns `self` for chaining.
    pub fn share_all_evidence(mut self, share_all: bool) -> Self {
        self.config.share_all_evidence = share_all;
        self
    }

    /// Turn track session on, naming the cookie that holds the session id.
    ///
    /// The cookie's value is then compared along with the evidence, so the
    /// same evidence from a new session is shared again while a repeat
    /// within one session is not, whether or not all evidence is shared. The
    /// cookie itself is shared only when its name starts with `51D_`, as no
    /// other cookie is. A name that is empty or only white space leaves
    /// track session off. Returns `self` for chaining.
    pub fn track_session(mut self, cookie_name: impl Into<String>) -> Self {
        let name = cookie_name.into().trim().to_owned();
        self.config.session_cookie_name = (!name.is_empty()).then_some(name);
        self
    }

    /// Set evidence key and value pairs that stop a request being shared. A
    /// request is not shared when its evidence, or a key of its web request
    /// that would be shared, holds any of the keys with exactly that value.
    /// Keys match in any case and values match exactly. Returns `self` for
    /// chaining.
    pub fn ignore_flow_data_evidence_filter<I, K, V>(mut self, entries: I) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: AsRef<str>,
        V: Into<String>,
    {
        self.config.ignore_flow_data_evidence_filter = entries
            .into_iter()
            .map(|(key, value)| (key.as_ref().to_lowercase(), value.into()))
            .collect();
        self
    }

    /// Set how many failed sends within the failures window pause sending,
    /// from 1 to 100 (default 10). Returns an error for a number outside that
    /// range, as the specification requires. Returns `self` for chaining.
    pub fn failures_to_enter_recovery(mut self, failures: u32) -> Result<Self> {
        if !(SHARE_USAGE_FAILURES_TO_ENTER_RECOVERY_MIN
            ..=SHARE_USAGE_FAILURES_TO_ENTER_RECOVERY_MAX)
            .contains(&failures)
        {
            return Err(Error::configuration(format!(
                "failuresToEnterRecovery must be within \
                 {SHARE_USAGE_FAILURES_TO_ENTER_RECOVERY_MIN} and \
                 {SHARE_USAGE_FAILURES_TO_ENTER_RECOVERY_MAX} (both inclusive). Received: \
                 {failures}. (Parameter 'failuresToEnterRecovery')"
            )));
        }
        self.config.failures_to_enter_recovery = failures;
        Ok(self)
    }

    /// Set the time over which failed sends are counted, 1 second or more
    /// (default 100 seconds). Returns an error for a shorter time. Returns
    /// `self` for chaining.
    pub fn failures_window(mut self, window: Duration) -> Result<Self> {
        if window < Duration::from_secs(SHARE_USAGE_FAILURES_WINDOW_SECONDS_MIN) {
            return Err(out_of_range(
                "failuresWindowSeconds",
                ONE_OR_MORE,
                window.as_secs_f64(),
            ));
        }
        self.config.failures_window = window;
        Ok(self)
    }

    /// Set the length of the first pause after failed sends, more than 0
    /// (default 2 seconds). Returns an error for zero. Returns `self` for
    /// chaining.
    pub fn initial_recovery_delay(mut self, delay: Duration) -> Result<Self> {
        if delay.is_zero() {
            return Err(out_of_range("initialDelaySeconds", MORE_THAN_ZERO, 0));
        }
        self.config.initial_recovery_delay = delay;
        Ok(self)
    }

    /// Set the longest a pause after failed sends can be, more than 0
    /// (default 300 seconds). Returns an error for zero. Returns `self` for
    /// chaining.
    pub fn max_recovery_delay(mut self, delay: Duration) -> Result<Self> {
        if delay.is_zero() {
            return Err(out_of_range("maxDelaySeconds", MORE_THAN_ZERO, 0));
        }
        self.config.max_recovery_delay = delay;
        Ok(self)
    }

    /// Set what a pause is multiplied by each time the send tried when it
    /// ends fails, 1 or more (default 2). Returns an error for a smaller
    /// number or one that is not a number. Returns `self` for chaining.
    pub fn recovery_multiplier(mut self, multiplier: f64) -> Result<Self> {
        if multiplier.is_nan() || multiplier < SHARE_USAGE_RECOVERY_MULTIPLIER_MIN {
            return Err(out_of_range("multiplier", ONE_OR_MORE, multiplier));
        }
        self.config.recovery_multiplier = multiplier;
        Ok(self)
    }

    /// Produce the configuration, raising the queue size so it can hold at
    /// least one message.
    pub fn build(mut self) -> ShareUsageConfig {
        self.config.minimum_entries_per_message = self
            .config
            .minimum_entries_per_message
            .max(MIN_ENTRIES_PER_MESSAGE_FLOOR);
        if self.config.maximum_queue_size < self.config.minimum_entries_per_message {
            self.config.maximum_queue_size = self.config.minimum_entries_per_message;
        }
        self.config
    }
}

impl Default for ShareUsageConfigBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl StaticInfo {
    /// The values for this machine and build.
    fn gather() -> Self {
        StaticInfo {
            core_version: env!("CARGO_PKG_VERSION").to_owned(),
            language_version: env!("_51DEGREES_RUSTC_VERSION").to_owned(),
            server_ip: crate::host_address::host_address(),
            platform: platform(),
        }
    }
}

/// The error a sink's `receive` gives.
type SinkError = Box<dyn std::error::Error + Send + Sync>;

/// The built-in transport, a blocking `reqwest` client posting the gzip
/// compressed document, which counts only a 200 answer as success. Compiled
/// only with the `share-usage-transport` feature, because reqwest does not
/// build for wasm32-wasip1.
///
/// The client is built by the first send, which runs on the background thread,
/// because building a blocking client inside an async runtime panics and an
/// element is often created inside one.
#[cfg(feature = "share-usage-transport")]
struct HttpUsageSink {
    client: OnceLock<std::result::Result<reqwest::blocking::Client, String>>,
    url: String,
}

#[cfg(feature = "share-usage-transport")]
impl HttpUsageSink {
    fn new(url: String) -> Self {
        HttpUsageSink {
            client: OnceLock::new(),
            url,
        }
    }

    /// The client, built on first use. A client that cannot be built makes
    /// every send fail with the reason, which is logged like any failed send.
    fn client(&self) -> std::result::Result<&reqwest::blocking::Client, String> {
        self.client
            .get_or_init(|| {
                reqwest::blocking::Client::builder()
                    .timeout(Duration::from_secs(HTTP_TIMEOUT_SECONDS))
                    .build()
                    .map_err(|e| format!("The HTTP client could not be built: {e}"))
            })
            .as_ref()
            .map_err(Clone::clone)
    }
}

#[cfg(feature = "share-usage-transport")]
impl UsageSink for HttpUsageSink {
    fn receive(&self, batch: UsageBatch) -> std::result::Result<(), SinkError> {
        let withheld = Withheld::of(batch.records());
        let body = batch
            .gzip()
            .map_err(|e| format!("The message could not be compressed: {e}"))?;
        let response = self
            .client()?
            .post(&self.url)
            .header("content-encoding", "gzip")
            .header("content-type", "text/xml")
            .body(body)
            .send()
            .map_err(|e| format!("The request to {} failed: {e}", self.url))?;
        let status = response.status();
        if status == reqwest::StatusCode::OK {
            return Ok(());
        }
        // The values are left out, and then the text is cut.
        let content = withheld.leave_out(&response.text().unwrap_or_default());
        let content: String = content
            .chars()
            .take(MAX_LOGGED_RESPONSE_CHARACTERS)
            .collect();
        Err(format!("{} answered {status} with {content:?}", self.url).into())
    }
}

/// The sink used when the built-in HTTP transport is not compiled in, which is
/// the default and the only option on `wasm32-wasip1`. The usage-sharing
/// element still runs and collects evidence, but each batch is dropped, so
/// nothing is sent to 51Degrees. Enable the `share-usage-transport` feature to
/// transmit over the built-in reqwest client.
#[cfg(not(feature = "share-usage-transport"))]
struct DiscardingSink;

#[cfg(not(feature = "share-usage-transport"))]
impl UsageSink for DiscardingSink {
    fn receive(&self, _batch: UsageBatch) -> std::result::Result<(), SinkError> {
        Ok(())
    }
}

/// Lets a repeated failure be logged at most once a minute.
///
/// Every call to [`LogThrottle::record`] counts one failure. When a message is
/// due, it returns the number of failures since the last message.
struct LogThrottle {
    start: Instant,
    /// Milliseconds after `start` of the last message plus one, or zero when
    /// nothing has been logged yet.
    last_logged: AtomicU64,
    failures: AtomicU64,
}

impl LogThrottle {
    fn new() -> Self {
        LogThrottle {
            start: Instant::now(),
            last_logged: AtomicU64::new(0),
            failures: AtomicU64::new(0),
        }
    }

    /// Count a failure. Returns the failures since the last message when a
    /// message is due now.
    fn record(&self) -> Option<u64> {
        self.failures.fetch_add(1, Ordering::Relaxed);
        let now = u64::try_from(self.start.elapsed().as_millis())
            .unwrap_or(u64::MAX - 1)
            .saturating_add(1);
        let last = self.last_logged.load(Ordering::Relaxed);
        if last != 0 && now.saturating_sub(last) < LOG_INTERVAL_MILLISECONDS {
            return None;
        }
        self.last_logged
            .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
            .ok()
            .map(|_| self.failures.swap(0, Ordering::Relaxed))
    }
}

/// Why a request's data did not reach the queue.
enum Discarded {
    /// The queue stayed full for the whole add timeout.
    QueueFull,
    /// The background thread is not running.
    Stopped,
}

/// Sends usage data to 51Degrees for analysis.
///
/// Construct one with [`ShareUsageElement::new`]. The background sending thread
/// is started on construction and stopped when the element is dropped, after
/// it sends what is queued for up to [`SHARE_USAGE_CLOSE_TIMEOUT_MS`].
///
/// One element can be in only one pipeline at a time. Building a second
/// pipeline with it fails while the first is still alive, and so does adding
/// it to one pipeline twice.
pub struct ShareUsageElement {
    /// The evidence the element accepts, which is none.
    accepted: EvidenceKeyFilterWhitelist,
    /// Which of the keys the element finds are shared.
    filter: Arc<EvidenceKeyFilterShareUsage>,
    properties: Vec<PropertyMetaData>,
    tracker: ShareUsageTracker,
    /// The tracker's filter, asked with each request's pipeline.
    tracker_filter: EvidenceKeyFilterShareUsageTracker,
    config: ShareUsageConfig,
    sender: SyncSender<UsageRecord>,
    worker: Mutex<Option<JoinHandle<()>>>,
    /// The pipeline the element is in, so a second can be refused.
    pipeline: Mutex<Weak<Pipeline>>,
    success_count: Arc<AtomicU64>,
    fail_count: Arc<AtomicU64>,
    discarded: LogThrottle,
    /// Shared with the background thread, so dropping the element can end a
    /// pause, wait for the thread and stop it sending.
    closing: Arc<Closing>,
    /// The records added to the queue and not yet taken from it.
    queued: Arc<AtomicUsize>,
}

impl ShareUsageElement {
    /// The default element data key, `"shareusage"`.
    pub const DEFAULT_ELEMENT_DATA_KEY: &'static str = SHARE_USAGE_DEFAULT_ELEMENT_DATA_KEY;

    /// Create a usage-sharing element with the given configuration.
    ///
    /// Whether the element transmits depends on the `share-usage-transport`
    /// feature (off by default). With the feature on, this wires the built-in
    /// blocking `reqwest` transport posting to `config.share_usage_url`. With it
    /// off, the element is constructed with a no-op transport: it collects and
    /// batches evidence but sends nothing to 51Degrees. See the module-level
    /// documentation for the full rationale. To receive each batch instead,
    /// use [`with_sink`](Self::with_sink).
    ///
    /// The element can be created inside an async runtime, because the HTTP
    /// client is built on the element's own background thread.
    pub fn new(config: ShareUsageConfig) -> Self {
        // With the built-in transport, post over a blocking reqwest client.
        // Without it (for example on wasm32-wasip1) drop each batch so the
        // element still constructs and runs.
        #[cfg(feature = "share-usage-transport")]
        let sink: Box<dyn UsageSink> = Box::new(HttpUsageSink::new(config.share_usage_url.clone()));
        #[cfg(not(feature = "share-usage-transport"))]
        let sink: Box<dyn UsageSink> = Box::new(DiscardingSink);

        Self::with_boxed_sink(config, sink)
    }

    /// Create a usage-sharing element that hands each batch to `sink` in place
    /// of the built-in transport, with or without the `share-usage-transport`
    /// feature. The configuration's endpoint is not used.
    ///
    /// The sink's `receive` runs on the element's background thread, and a
    /// batch it accepts counts towards [`success_count`](Self::success_count)
    /// and one it refuses towards [`fail_count`](Self::fail_count).
    pub fn with_sink(config: ShareUsageConfig, sink: impl UsageSink + 'static) -> Self {
        Self::with_boxed_sink(config, Box::new(sink))
    }

    /// Create a usage-sharing element with the default configuration.
    ///
    /// As with [`new`](Self::new), whether it transmits depends on the
    /// `share-usage-transport` feature (off by default); without it the element
    /// collects evidence but sends nothing.
    pub fn with_defaults() -> Self {
        Self::new(ShareUsageConfig::default())
    }

    fn with_boxed_sink(config: ShareUsageConfig, sink: Box<dyn UsageSink>) -> Self {
        // Build the evidence filter from the configured settings. Used for both
        // the element filter and the tracker filter so the two cannot diverge.
        let make_filter = || {
            if config.share_all_evidence {
                EvidenceKeyFilterShareUsage::share_all()
            } else {
                EvidenceKeyFilterShareUsage::new(config.blocked_http_headers.clone(), None)
            }
        };

        let filter = Arc::new(make_filter());

        // The tracker filter is built from the same settings but excludes the
        // session id and sequence so they cannot defeat deduplication, and
        // compares the session cookie when track session is on.
        let mut tracker_filter = EvidenceKeyFilterShareUsageTracker::new(make_filter());
        if let Some(name) = config.session_cookie_name.as_deref() {
            tracker_filter = tracker_filter.with_session_cookie(name);
        }
        let tracker = ShareUsageTracker::new(
            config.repeat_evidence_interval,
            config
                .maximum_queue_size
                .max(SHARE_USAGE_DEFAULT_MAX_QUEUE_SIZE),
            Box::new(tracker_filter.clone()),
        );

        let (tx, rx) = sync_channel::<UsageRecord>(config.maximum_queue_size);

        let success_count = Arc::new(AtomicU64::new(0));
        let fail_count = Arc::new(AtomicU64::new(0));
        let closing = Arc::new(Closing::default());
        let queued = Arc::new(AtomicUsize::new(0));

        let worker = Worker {
            receiver: rx,
            sink,
            config: config.clone(),
            static_info: OnceLock::new(),
            success_count: Arc::clone(&success_count),
            fail_count: Arc::clone(&fail_count),
            closing: Arc::clone(&closing),
            queued: Arc::clone(&queued),
        };
        // Without a background thread nothing can be sent. The receiver is
        // dropped with the closure, so every later add is discarded as stopped
        // and logged, and the pipeline carries on.
        let worker = match std::thread::Builder::new()
            .name("fiftyone-share-usage".to_owned())
            .spawn(move || worker.run())
        {
            Ok(handle) => Some(handle),
            Err(e) => {
                log::error!(
                    "Usage sharing cannot send anything because its background \
                     thread did not start: {e}"
                );
                None
            }
        };

        ShareUsageElement {
            accepted: EvidenceKeyFilterWhitelist::new(Vec::<String>::new()),
            filter,
            properties: Vec::new(),
            tracker,
            tracker_filter,
            config,
            sender: tx,
            worker: Mutex::new(worker),
            pipeline: Mutex::new(Weak::new()),
            success_count,
            fail_count,
            discarded: LogThrottle::new(),
            closing,
            queued,
        }
    }

    /// The number of payloads successfully sent. Intended for diagnostics and
    /// tests.
    pub fn success_count(&self) -> u64 {
        self.success_count.load(Ordering::Relaxed)
    }

    /// The number of payloads that failed to send. Intended for diagnostics and
    /// tests.
    pub fn fail_count(&self) -> u64 {
        self.fail_count.load(Ordering::Relaxed)
    }

    /// The configuration the element was made with.
    ///
    /// To read it from an element in a pipeline, get the element back with
    /// [`FlowElement::into_any`], which this element answers.
    pub fn config(&self) -> &ShareUsageConfig {
        &self.config
    }

    /// Which of the keys the element finds are shared, as the configuration
    /// sets it. The element itself accepts no evidence, so this is not its
    /// [`FlowElement::evidence_key_filter`]. A query string or form parameter
    /// also depends on the pipeline, so the element asks
    /// [`EvidenceKeyFilterShareUsage::include_for`] with the pipeline's
    /// filter.
    pub fn shared_evidence_filter(&self) -> &EvidenceKeyFilterShareUsage {
        &self.filter
    }

    /// True if a pair in the ignore filter matches, so the request is not
    /// shared. Each key is read from the evidence, and from the web request
    /// only when the shared evidence filter includes it or it is one that is
    /// never passed on, so any other key of the request that is not shared
    /// never stops a request being shared. A key in both has the evidence's
    /// value. `used` is the pipeline's filter.
    fn is_ignored(&self, evidence: &Evidence, used: &dyn EvidenceKeyFilter) -> bool {
        self.config
            .ignore_flow_data_evidence_filter
            .iter()
            .any(|(key, value)| {
                let found = evidence.get(key).or_else(|| {
                    evidence
                        .http_request()
                        .filter(|_| self.filter.include_for(key, used) || is_never_passed_on(key))
                        .and_then(|request| request.get(key))
                });
                found == Some(value.as_str())
            })
    }

    /// Decide whether this request is in the shared sample. Each request is
    /// included with the share percentage as its probability, using the
    /// calling thread's own random number generator.
    fn in_sample(&self) -> bool {
        let p = self.config.share_percentage;
        p >= 1.0 || (p > 0.0 && fastrand::f64() < p)
    }

    /// Copy what the record needs out of a request's flow data and the
    /// evidence the element found for it. The evidence is read in the order
    /// it was given, with each key spelled as given.
    fn extract(&self, data: &FlowData, evidence: &Evidence) -> UsageRecord {
        let used = data.evidence_key_filter();
        let mut record = UsageRecord::new(
            data.pipeline()
                .flow_elements()
                .iter()
                .map(|element| element.type_name())
                .collect(),
        );
        // The session id, sequence and client IP have XML elements of their
        // own, so they are not written again as evidence entries. A Sequence
        // element earlier in the pipeline has already written this request's
        // session id and sequence into the evidence. A sequence that is not a
        // 32-bit integer is written as 0.
        for entry in evidence.entries() {
            let key = entry.key();
            if key.eq_ignore_ascii_case(EVIDENCE_CLIENT_IP_KEY) {
                record.client_ip = entry.value().to_owned();
            } else if key.eq_ignore_ascii_case(EVIDENCE_SESSIONID) {
                record.session_id = entry.value().to_owned();
            } else if key.eq_ignore_ascii_case(EVIDENCE_SEQUENCE) {
                record.sequence = parse_sequence(entry.value()).unwrap_or(0);
            } else if self.filter.include_for(key, used) {
                record.add_evidence(entry.key_as_given(), entry.value());
            }
        }
        record
    }

    /// Log a discarded record, at most once a minute.
    fn log_discarded(&self, reason: Discarded) {
        let Some(count) = self.discarded.record() else {
            return;
        };
        match reason {
            Discarded::QueueFull => log::warn!(
                "Usage sharing discarded a record because its queue of {} was \
                 full, which means records arrive faster than they can be sent. \
                 Records discarded since the last report: {count}.",
                self.config.maximum_queue_size
            ),
            Discarded::Stopped => log::warn!(
                "Usage sharing discarded a record because its background thread \
                 is not running. Records discarded since the last report: {count}."
            ),
        }
    }
}

impl Default for ShareUsageElement {
    fn default() -> Self {
        Self::with_defaults()
    }
}

impl FlowElement for ShareUsageElement {
    /// Usage sharing runs last and outside any parallel group, so it shares
    /// the Evidence every other element added and reads it while nothing
    /// changes it.
    fn must_run_last(&self) -> bool {
        true
    }

    fn process(&self, data: &mut FlowData) -> Result<()> {
        // The keys the pipeline's elements accept, which decide whether a
        // query string or form parameter is shared.
        let used = data.evidence_key_filter();
        if self.is_ignored(data.evidence(), used) {
            return Ok(());
        }

        // Sampling first: a request not in the sample is never shared.
        if !self.in_sample() {
            return Ok(());
        }

        // Repeat-evidence deduplication: the tracker decides whether the
        // evidence found for this request is new enough to share.
        let found = found_evidence(data.evidence());
        let tracked = ForPipeline {
            tracker: &self.tracker_filter,
            used,
        };
        if !self.tracker.track_evidence_with(&found, &tracked) {
            return Ok(());
        }

        let usage = self.extract(data, &found);

        // Hand the data to the background sender, waiting up to the add
        // timeout for room. Data that does not fit is discarded, which the
        // specification permits, and logged. Sharing must never fail the
        // pipeline.
        // Counted before it is added, so the background thread never takes
        // a record that is not counted yet.
        self.queued.fetch_add(1, Ordering::Relaxed);
        if let Err(reason) = add_to_queue(&self.sender, usage, self.config.add_timeout) {
            self.queued.fetch_sub(1, Ordering::Relaxed);
            self.log_discarded(reason);
        }

        Ok(())
    }

    fn data_key(&self) -> &str {
        SHARE_USAGE_DEFAULT_ELEMENT_DATA_KEY
    }

    /// Accepts no evidence, so the cache keys, ETag and `Vary` header never
    /// depend on this element. [`ShareUsageElement::shared_evidence_filter`]
    /// decides which of the keys it finds are shared.
    fn evidence_key_filter(&self) -> &dyn EvidenceKeyFilter {
        &self.accepted
    }

    fn properties(&self) -> &[PropertyMetaData] {
        &self.properties
    }

    fn is_concurrent(&self) -> bool {
        // This element runs a background sending thread.
        true
    }

    /// Refuses a second pipeline while the first is alive, and the same
    /// pipeline twice. Unlike the .NET element, which refuses a second
    /// pipeline for its whole life, it accepts a new pipeline once the first
    /// has been dropped.
    fn add_pipeline(&self, pipeline: &Arc<Pipeline>) -> Result<()> {
        let mut current = self.pipeline.lock().unwrap_or_else(PoisonError::into_inner);
        // A pipeline that has been dropped no longer holds the element, so
        // only a live pipeline can be this one again.
        if current.strong_count() > 0 && std::ptr::eq(current.as_ptr(), Arc::as_ptr(pipeline)) {
            return Err(Error::configuration(
                "A ShareUsageElement can be in only one pipeline at a time, and \
                 this one was added to the same pipeline more than once. Add it \
                 once.",
            ));
        }
        if current.strong_count() > 0 {
            return Err(Error::configuration(
                "A ShareUsageElement can be in only one pipeline at a time, and \
                 this one is in a pipeline that is still alive. Give each \
                 pipeline its own ShareUsageElement. To build a pipeline from a \
                 facade's elements, build the facade with share_usage(false), \
                 keep the facade's pipeline, which for on-premise data runs the \
                 data file updates, and add a ShareUsageElement to the new \
                 pipeline.",
            ));
        }
        *current = Arc::downgrade(pipeline);
        Ok(())
    }

    /// Gives the element back, so its [`config`](ShareUsageElement::config)
    /// can be read from the pipeline.
    fn into_any(self: Arc<Self>) -> Option<Arc<dyn Any + Send + Sync>> {
        Some(self)
    }
}

impl Drop for ShareUsageElement {
    fn drop(&mut self) {
        // Closing first ends a pause after failed sends at once, and the
        // worker then sends nothing more. Dropping the sender closes the
        // channel, so the worker sends what is queued, even below the
        // minimum entries, and ends. The held sender is swapped for a
        // disconnected one so the original is dropped here.
        self.closing.close();
        let (dead_tx, _dead_rx) = sync_channel::<UsageRecord>(0);
        let live_tx = std::mem::replace(&mut self.sender, dead_tx);
        drop(live_tx);

        let handle = match self.worker.lock() {
            Ok(mut guard) => guard.take(),
            Err(poisoned) => poisoned.into_inner().take(),
        };
        let Some(handle) = handle else {
            return;
        };
        if self
            .closing
            .wait_finished(Duration::from_millis(SHARE_USAGE_CLOSE_TIMEOUT_MS))
        {
            let _ = handle.join();
            return;
        }
        // The worker finishes the send it is making, sends nothing more and
        // ends on its own, and what is still queued is discarded.
        self.closing.stop();
        log::warn!(
            "{} usage sharing entries were not sent, because sending did not \
             finish within {SHARE_USAGE_CLOSE_TIMEOUT_MS} ms when closing down.",
            self.queued.load(Ordering::Relaxed)
        );
    }
}

/// The tracker's filter in one pipeline, whose filter is `used`.
struct ForPipeline<'a> {
    tracker: &'a EvidenceKeyFilterShareUsageTracker,
    used: &'a dyn EvidenceKeyFilter,
}

impl EvidenceKeyFilter for ForPipeline<'_> {
    fn include(&self, key: &str) -> bool {
        self.tracker.include_for(key, self.used)
    }

    fn order(&self, key: &str) -> Option<i32> {
        self.include(key).then_some(100)
    }
}

/// The evidence usage sharing finds for a request, being the flow data's
/// evidence and, when a web integration gave it, the web request. A key in
/// both has the evidence's value and the web request's place and spelling,
/// so a record lists the request's values in the order the request gave
/// them, followed by the evidence the request does not hold. Each value is as
/// [`passed_on_value`] gives it, so a record and the repeat check hold the
/// same. Borrowed when there is no web request and no value differs.
pub(crate) fn found_evidence(evidence: &Evidence) -> Cow<'_, Evidence> {
    // The filter decides which keys are shared, so none is left out here.
    fn shared<'a>(key: &str, value: &'a str) -> &'a str {
        passed_on_value(key, value).unwrap_or(value)
    }
    let request = evidence.http_request();
    if request.is_none()
        && evidence
            .iter()
            .all(|(key, value)| shared(key, value).len() == value.len())
    {
        return Cow::Borrowed(evidence);
    }
    let mut found = Evidence::builder();
    for entry in request.iter().flat_map(|request| request.entries()) {
        let value = evidence.get(entry.key()).unwrap_or(entry.value());
        found = found.add(entry.key_as_given(), shared(entry.key(), value));
    }
    for entry in evidence.entries() {
        if !request.is_some_and(|request| request.contains_key(entry.key())) {
            found = found.add(entry.key_as_given(), shared(entry.key(), entry.value()));
        }
    }
    Cow::Owned(found.build())
}

/// Add a record to the queue, waiting up to `timeout` for room while it is
/// full.
fn add_to_queue(
    sender: &SyncSender<UsageRecord>,
    mut usage: UsageRecord,
    timeout: Duration,
) -> std::result::Result<(), Discarded> {
    // A timeout too long to add to the clock, such as Duration::MAX, has no
    // deadline, as with the standard library's own timeouts.
    let deadline = Instant::now().checked_add(timeout);
    loop {
        match sender.try_send(usage) {
            Ok(()) => return Ok(()),
            Err(TrySendError::Disconnected(_)) => return Err(Discarded::Stopped),
            Err(TrySendError::Full(returned)) => {
                let mut wait = Duration::from_millis(ADD_RETRY_INTERVAL_MILLISECONDS);
                if let Some(deadline) = deadline {
                    let now = Instant::now();
                    if now >= deadline {
                        return Err(Discarded::QueueFull);
                    }
                    wait = wait.min(deadline - now);
                }
                usage = returned;
                std::thread::sleep(wait);
            }
        }
    }
}

/// When to pause sending after failed sends, as the specification's back-off
/// section says. Only the background thread holds it, and it gives the time
/// of each failure.
struct BackOff {
    failures_to_enter_recovery: usize,
    failures_window: Duration,
    initial_delay_seconds: f64,
    max_delay_seconds: f64,
    multiplier: f64,
    /// When each failure that counts towards the next pause happened.
    failures: VecDeque<Instant>,
    /// The current pause in seconds while backing off, otherwise zero.
    delay_seconds: f64,
}

impl BackOff {
    fn new(config: &ShareUsageConfig) -> Self {
        BackOff {
            failures_to_enter_recovery: usize::try_from(config.failures_to_enter_recovery)
                .unwrap_or(usize::MAX),
            failures_window: config.failures_window,
            initial_delay_seconds: config.initial_recovery_delay.as_secs_f64(),
            max_delay_seconds: config.max_recovery_delay.as_secs_f64(),
            multiplier: config.recovery_multiplier,
            failures: VecDeque::new(),
            delay_seconds: 0.0,
        }
    }

    /// Record a send that failed at `now`, and return the pause in seconds
    /// that starts. That is zero while fewer sends than the setting have
    /// failed within the window, counting successful sends between them as
    /// nothing, then the initial delay, and the pause multiplied, up to the
    /// maximum, each time the send tried after a pause fails.
    fn failed(&mut self, now: Instant) -> f64 {
        if self.delay_seconds > 0.0 {
            self.delay_seconds = (self.delay_seconds * self.multiplier).min(self.max_delay_seconds);
            return self.delay_seconds;
        }
        self.failures.push_back(now);
        while self
            .failures
            .front()
            .is_some_and(|first| now.saturating_duration_since(*first) > self.failures_window)
        {
            self.failures.pop_front();
        }
        if self.failures.len() < self.failures_to_enter_recovery {
            return 0.0;
        }
        self.failures.clear();
        self.delay_seconds = self.initial_delay_seconds.min(self.max_delay_seconds);
        self.delay_seconds
    }

    /// Record a successful send. Returns true when it ends a back-off, after
    /// which failures are counted from zero and the next pause is the
    /// initial delay.
    fn succeeded(&mut self) -> bool {
        let backing_off = self.delay_seconds > 0.0;
        self.delay_seconds = 0.0;
        backing_off
    }
}

/// What dropping the element tells the background thread, and what the
/// thread tells the drop.
#[derive(Default)]
struct Closing {
    state: Mutex<ClosingState>,
    changed: Condvar,
}

#[derive(Default)]
struct ClosingState {
    /// The element is dropped, so a pause after failed sends ends at once.
    closed: bool,
    /// The close timeout ran out, so the thread sends nothing more.
    stopped: bool,
    /// The thread has ended.
    finished: bool,
    /// The time a test has stopped the clock of the pauses at, and how often
    /// a pause has read it there.
    #[cfg(test)]
    stopped_clock: Option<(Instant, usize)>,
}

impl ClosingState {
    /// The time now, as pauses are timed, which is the machine's own clock.
    /// The crate's own tests can stop it and move it on.
    fn now(&mut self) -> Instant {
        #[cfg(test)]
        if let Some((now, reads)) = &mut self.stopped_clock {
            *reads += 1;
            return *now;
        }
        Instant::now()
    }
}

impl Closing {
    fn state(&self) -> MutexGuard<'_, ClosingState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn close(&self) {
        self.state().closed = true;
        self.changed.notify_all();
    }

    fn stop(&self) {
        self.state().stopped = true;
    }

    fn stopped(&self) -> bool {
        self.state().stopped
    }

    fn finish(&self) {
        self.state().finished = true;
        self.changed.notify_all();
    }

    /// Wait up to `limit` for the thread to end. Returns true when it ended.
    fn wait_finished(&self, limit: Duration) -> bool {
        let deadline = Instant::now() + limit;
        let mut state = self.state();
        loop {
            if state.finished {
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            state = self
                .changed
                .wait_timeout(state, deadline - now)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Wait for `seconds`, or until the element is dropped. Returns true when
    /// the wait ran its course and false when the element was dropped.
    fn wait(&self, seconds: f64) -> bool {
        let mut state = self.state();
        let deadline = Duration::try_from_secs_f64(seconds)
            .ok()
            .and_then(|pause| state.now().checked_add(pause));
        let longest = Duration::from_secs(LONGEST_WAIT_SECONDS);
        loop {
            if state.closed {
                return false;
            }
            let wait = match deadline {
                Some(deadline) => {
                    let now = state.now();
                    if now >= deadline {
                        return true;
                    }
                    (deadline - now).min(longest)
                }
                None => longest,
            };
            state = self
                .changed
                .wait_timeout(state, wait)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}

/// Tells the drop that the background thread has ended, however it ends.
struct Finished<'a>(&'a Closing);

impl Drop for Finished<'_> {
    fn drop(&mut self) {
        self.0.finish();
    }
}

/// The background thread: what it reads from and where it delivers to.
struct Worker {
    receiver: Receiver<UsageRecord>,
    sink: Box<dyn UsageSink>,
    config: ShareUsageConfig,
    /// Gathered when the first batch is written, so creating the element
    /// never waits for the host's name to resolve.
    static_info: OnceLock<StaticInfo>,
    success_count: Arc<AtomicU64>,
    fail_count: Arc<AtomicU64>,
    closing: Arc<Closing>,
    queued: Arc<AtomicUsize>,
}

impl Worker {
    /// The consumer loop. Below the minimum entries it waits for each record
    /// with no time limit, so an idle element uses no processor time. Once it
    /// holds the minimum it takes more until none arrives within the take
    /// timeout or it holds twice the minimum, then sends the message. After a
    /// failed send that starts a pause it takes nothing until the pause ends,
    /// so records wait in the queue. Once the element is dropped and every
    /// queued record has been received, it sends what remains, even below the
    /// minimum, and exits, unless it is paused or the close timeout has run
    /// out, when it sends nothing more.
    fn run(self) {
        let _finished = Finished(self.closing.as_ref());
        let min_entries = self.config.minimum_entries_per_message;
        let max_entries = min_entries.saturating_mul(MAXIMUM_ENTRIES_MULTIPLE);
        let take_timeout = self.config.take_timeout;
        let mut back_off = BackOff::new(&self.config);
        let mut batch: Vec<UsageRecord> = Vec::with_capacity(max_entries);

        // `recv` fails only when the channel is closed and empty.
        while let Ok(item) = self.receiver.recv() {
            self.queued.fetch_sub(1, Ordering::Relaxed);
            batch.push(item);
            if batch.len() < min_entries {
                continue;
            }
            while batch.len() < max_entries {
                match self.receiver.recv_timeout(take_timeout) {
                    Ok(item) => {
                        self.queued.fetch_sub(1, Ordering::Relaxed);
                        batch.push(item);
                    }
                    Err(_) => break,
                }
            }
            if self.closing.stopped()
                || !self.send_then_pause(&mut back_off, std::mem::take(&mut batch))
            {
                return;
            }
        }
        if !batch.is_empty() && !self.closing.stopped() {
            self.send_then_pause(&mut back_off, batch);
        }
    }

    /// Send the batch, then pause for as long as `back_off` gives after a
    /// failure. Returns false when the element was dropped during the pause,
    /// having discarded the records still queued and logged how many.
    fn send_then_pause(&self, back_off: &mut BackOff, batch: Vec<UsageRecord>) -> bool {
        if self.send_batch(batch) {
            if back_off.succeeded() {
                log::info!("Usage sharing resumed after a send succeeded.");
            }
            return true;
        }
        let now = self.closing.state().now();
        let pause = back_off.failed(now);
        if pause <= 0.0 {
            return true;
        }
        log::warn!(
            "Usage sharing paused for {pause} seconds after failed sends. Usage data is still \
             queued, up to the maximum queue size, and sending starts again when the pause \
             ends."
        );
        if self.closing.wait(pause) {
            return true;
        }
        let discarded = self.receiver.try_iter().count();
        self.queued.fetch_sub(discarded, Ordering::Relaxed);
        if discarded > 0 {
            log::info!(
                "{discarded} usage sharing entries were not sent, as sending was paused after \
                 failed sends when usage sharing closed."
            );
        }
        false
    }

    /// Write the document and hand the batch to the sink, recording success
    /// or failure. Returns false when the send failed.
    fn send_batch(&self, batch: Vec<UsageRecord>) -> bool {
        if batch.is_empty() {
            return true;
        }
        let withheld = Withheld::of(&batch);
        match self.deliver(batch) {
            Ok(()) => {
                self.success_count.fetch_add(1, Ordering::Relaxed);
                true
            }
            Err(detail) => {
                // Expendable: a failure is counted and logged, never
                // propagated. Each failure is logged with what the endpoint
                // answered, without the values `Withheld` names, and the
                // back-off bounds how many there can be.
                self.fail_count.fetch_add(1, Ordering::Relaxed);
                log::warn!(
                    "Usage sharing failed to deliver a message. {}.",
                    withheld.leave_out(&detail)
                );
                false
            }
        }
    }

    /// Write the `<Devices>` document for the batch and hand both to the sink.
    /// A panic, which a caller's sink can raise, fails this batch alone, so
    /// the thread goes on to the next one.
    fn deliver(&self, records: Vec<UsageRecord>) -> std::result::Result<(), String> {
        // The worker's own state is counters and a cell that a panic during
        // its first fill leaves empty, so it can be used after a panic.
        catch_unwind(AssertUnwindSafe(|| self.write_and_receive(records)))
            .unwrap_or_else(|payload| Err(panic_detail(payload.as_ref())))
    }

    /// The body of [`Worker::deliver`].
    fn write_and_receive(&self, records: Vec<UsageRecord>) -> std::result::Result<(), String> {
        let static_info = self.static_info.get_or_init(StaticInfo::gather);
        let document = write_document(&records, static_info, &*self.sink, utc_now_iso8601)
            .map_err(|e| format!("A record could not be written, because {e}"))?;
        self.sink
            .receive(UsageBatch::new(records, document))
            .map_err(|e| e.to_string())
    }
}

/// What is logged for a batch whose writing or delivery panicked, with the
/// panic's message when it has one.
fn panic_detail(payload: &(dyn Any + Send)) -> String {
    let message = payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str));
    match message {
        Some(message) => format!("Writing or delivering the batch panicked with '{message}'"),
        None => "Writing or delivering the batch panicked".to_owned(),
    }
}

/// The operating system's name and version, with the service pack where the
/// system reports one.
fn platform() -> String {
    match os_version() {
        Some(version) => format!("{} {version}", std::env::consts::OS),
        None => std::env::consts::OS.to_owned(),
    }
}

/// The Windows version and service pack, from `RtlGetVersion`, which reports
/// the real version whatever the program's manifest says.
#[cfg(windows)]
fn os_version() -> Option<String> {
    /// The `OSVERSIONINFOW` structure.
    #[repr(C)]
    struct OsVersionInfo {
        size: u32,
        major: u32,
        minor: u32,
        build: u32,
        platform_id: u32,
        service_pack: [u16; 128],
    }

    #[link(name = "ntdll")]
    extern "system" {
        fn RtlGetVersion(info: *mut OsVersionInfo) -> i32;
    }

    let mut info = OsVersionInfo {
        size: u32::try_from(std::mem::size_of::<OsVersionInfo>()).ok()?,
        major: 0,
        minor: 0,
        build: 0,
        platform_id: 0,
        service_pack: [0; 128],
    };
    // SAFETY: `info` is a writable OSVERSIONINFOW whose size field is set,
    // which is all RtlGetVersion requires. It always succeeds.
    if unsafe { RtlGetVersion(&mut info) } != 0 {
        return None;
    }
    let length = info
        .service_pack
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(info.service_pack.len());
    let service_pack = String::from_utf16_lossy(&info.service_pack[..length]);
    let version = format!("{}.{}.{}", info.major, info.minor, info.build);
    if service_pack.trim().is_empty() {
        Some(version)
    } else {
        Some(format!("{version} {}", service_pack.trim()))
    }
}

/// The kernel release, with the distribution's name from `os-release` where
/// there is one, for example `6.8.0-1015-azure (Ubuntu 22.04.4 LTS)`.
#[cfg(target_os = "linux")]
fn os_version() -> Option<String> {
    let kernel = std::fs::read_to_string("/proc/sys/kernel/osrelease")
        .ok()
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty());
    let distribution = ["/etc/os-release", "/usr/lib/os-release"]
        .iter()
        .find_map(|path| std::fs::read_to_string(path).ok())
        .and_then(|text| os_release_name(&text));
    match (kernel, distribution) {
        (Some(kernel), Some(distribution)) => Some(format!("{kernel} ({distribution})")),
        (kernel, distribution) => kernel.or(distribution),
    }
}

/// The macOS version, for example `14.5`.
#[cfg(target_os = "macos")]
fn os_version() -> Option<String> {
    let plist = std::fs::read_to_string("/System/Library/CoreServices/SystemVersion.plist").ok()?;
    plist_string(&plist, "ProductVersion")
}

/// No version is known for other systems.
#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn os_version() -> Option<String> {
    None
}

/// The `PRETTY_NAME` value from an `os-release` file, without its quotes.
#[cfg(any(target_os = "linux", test))]
fn os_release_name(text: &str) -> Option<String> {
    text.lines()
        .find_map(|line| line.trim().strip_prefix("PRETTY_NAME="))
        .map(|value| value.trim().trim_matches('"').trim_matches('\'').to_owned())
        .filter(|value| !value.is_empty())
}

/// The `<string>` that follows `<key>key</key>` in a property list.
#[cfg(any(target_os = "macos", test))]
fn plist_string(plist: &str, key: &str) -> Option<String> {
    let after = plist.split(&format!("<key>{key}</key>")).nth(1)?;
    let start = after.find("<string>")? + "<string>".len();
    let end = start + after[start..].find("</string>")?;
    Some(after[start..end].trim().to_owned()).filter(|value| !value.is_empty())
}

/// The current UTC time formatted as `yyyy-MM-ddTHH:mm:ss`, as the payload
/// requires. Computed from the Unix epoch without pulling in a date library,
/// keeping the crate's dependency surface small.
fn utc_now_iso8601() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let (year, month, day, hour, minute, second) = civil_from_unix(secs);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}")
}

/// Convert seconds since the Unix epoch into a UTC civil date-time, using the
/// well-known Howard Hinnant days-from-civil inverse algorithm. Kept here so the
/// crate needs no date dependency for the single timestamp it formats.
fn civil_from_unix(secs: u64) -> (i64, u32, u32, u32, u32, u32) {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = (rem / 3_600) as u32;
    let minute = ((rem % 3_600) / 60) as u32;
    let second = (rem % 60) as u32;

    // days shift: algorithm counts from 0000-03-01.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097; // [0, 146096]
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 }; // [1, 12]
    let year = if m <= 2 { y + 1 } else { y };

    (year, m as u32, d as u32, hour, minute, second)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;
    use std::sync::mpsc;

    use fiftyone_pipeline_core::{Evidence, EvidenceKeyFilterWhitelist, Pipeline};

    use super::*;
    use crate::constants::SHARE_USAGE_MAX_EVIDENCE_LENGTH;
    use crate::sequence_element::SequenceElement;
    use crate::usage_record::{UsageWriteError, UsageWriter};

    /// A sink that keeps each batch, and fails with `failure` when one is
    /// set.
    #[derive(Clone, Default)]
    struct Capture {
        batches: Arc<Mutex<Vec<UsageBatch>>>,
        failure: Option<String>,
    }

    impl Capture {
        fn batches(&self) -> Vec<UsageBatch> {
            self.batches.lock().unwrap().clone()
        }

        /// Each batch's document.
        fn messages(&self) -> Vec<String> {
            self.batches()
                .iter()
                .map(|batch| batch.document().to_owned())
                .collect()
        }

        /// Every `<Device>` element across the captured messages.
        fn devices(&self) -> usize {
            self.messages()
                .iter()
                .map(|xml| xml.matches("<Device>").count())
                .sum()
        }
    }

    impl UsageSink for Capture {
        fn receive(&self, batch: UsageBatch) -> std::result::Result<(), SinkError> {
            self.batches.lock().unwrap().push(batch);
            match &self.failure {
                Some(failure) => Err(failure.clone().into()),
                None => Ok(()),
            }
        }
    }

    /// A sink that keeps each batch in a [`Capture`], writes an element
    /// before and after each record, and names its own product with no
    /// elements.
    struct Wrapping(Capture);

    impl UsageSink for Wrapping {
        fn receive(&self, batch: UsageBatch) -> std::result::Result<(), SinkError> {
            self.0.receive(batch)
        }

        fn write_before_record(
            &self,
            writer: &mut UsageWriter<'_>,
            record: &UsageRecord,
        ) -> std::result::Result<(), UsageWriteError> {
            writer.element("Before", record.session_id())
        }

        fn write_pipeline_info(
            &self,
            writer: &mut UsageWriter<'_>,
            _flow_elements: &[&str],
        ) -> std::result::Result<(), UsageWriteError> {
            writer.element("Product", "Pipeline.Custom")
        }

        fn write_after_record(
            &self,
            writer: &mut UsageWriter<'_>,
            _record: &UsageRecord,
        ) -> std::result::Result<(), UsageWriteError> {
            let server_ip = writer.server_ip();
            writer.element("After", server_ip)
        }
    }

    /// A sink that writes an element whose name cannot be an XML name, and
    /// counts the batches it is given.
    struct Misnamed(Arc<AtomicU64>);

    impl UsageSink for Misnamed {
        fn receive(&self, _batch: UsageBatch) -> std::result::Result<(), SinkError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }

        fn write_after_record(
            &self,
            writer: &mut UsageWriter<'_>,
            _record: &UsageRecord,
        ) -> std::result::Result<(), UsageWriteError> {
            writer.element("Two words", "x")
        }
    }

    /// A sink that keeps each batch in a [`Capture`] and panics the first
    /// time it is called, in `receive` or, with `in_writer`, whilst a record
    /// is written.
    struct PanicsOnce {
        capture: Capture,
        in_writer: bool,
        panicked: AtomicBool,
    }

    impl PanicsOnce {
        fn panic_the_first_time(&self) {
            if !self.panicked.swap(true, Ordering::SeqCst) {
                panic!("the sink failed");
            }
        }
    }

    impl UsageSink for PanicsOnce {
        fn receive(&self, batch: UsageBatch) -> std::result::Result<(), SinkError> {
            if !self.in_writer {
                self.panic_the_first_time();
            }
            self.capture.receive(batch)
        }

        fn write_after_record(
            &self,
            _writer: &mut UsageWriter<'_>,
            _record: &UsageRecord,
        ) -> std::result::Result<(), UsageWriteError> {
            if self.in_writer {
                self.panic_the_first_time();
            }
            Ok(())
        }
    }

    /// A sink that keeps every batch it is given in a [`Capture`] and fails
    /// the first, as the built-in transport does for an answer other than
    /// 200.
    struct FailsOnce {
        capture: Capture,
        failed: AtomicBool,
    }

    impl UsageSink for FailsOnce {
        fn receive(&self, batch: UsageBatch) -> std::result::Result<(), SinkError> {
            self.capture.receive(batch)?;
            if self.failed.swap(true, Ordering::SeqCst) {
                Ok(())
            } else {
                Err("the endpoint answered 503".into())
            }
        }
    }

    /// A sink that reports when a batch arrives, then holds it until it is
    /// released, so a test can keep the queue full.
    struct Gate {
        entered: Mutex<mpsc::Sender<()>>,
        release: Mutex<mpsc::Receiver<()>>,
        sent: Arc<AtomicU64>,
    }

    impl UsageSink for Gate {
        fn receive(&self, _batch: UsageBatch) -> std::result::Result<(), SinkError> {
            let _ = self.entered.lock().unwrap().send(());
            // A time limit, so a failing test ends instead of waiting for a
            // release its panic skipped.
            let _ = self
                .release
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(5));
            self.sent.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    /// Process each evidence set through a pipeline of `before` then a usage
    /// sharing element, then drop everything so the last message is sent.
    fn share(
        config: ShareUsageConfig,
        sink: impl UsageSink + 'static,
        before: Vec<Arc<dyn FlowElement>>,
        requests: Vec<Evidence>,
    ) {
        let element = Arc::new(ShareUsageElement::with_sink(config, sink));
        let mut builder = Pipeline::builder();
        for other in before {
            builder = builder.add_element(other);
        }
        let pipeline = builder
            .add_element(Arc::clone(&element) as Arc<dyn FlowElement>)
            .build()
            .unwrap();
        for evidence in requests {
            pipeline.create_flow_data_with(evidence).process().unwrap();
        }
        drop(pipeline);
        drop(element);
    }

    fn user_agent(value: &str) -> Evidence {
        Evidence::builder().add("header.user-agent", value).build()
    }

    /// Wait up to five seconds for `condition`.
    fn wait_for(condition: impl Fn() -> bool) {
        let start = Instant::now();
        while !condition() && start.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn long_values_are_truncated_and_marked() {
        let capture = Capture::default();
        let long = "a".repeat(SHARE_USAGE_MAX_EVIDENCE_LENGTH * 2);
        share(
            ShareUsageConfig::default(),
            capture.clone(),
            Vec::new(),
            vec![user_agent(&long)],
        );
        let kept = "a".repeat(SHARE_USAGE_MAX_EVIDENCE_LENGTH);
        assert!(
            capture.messages()[0].contains(&format!(
                "<header truncated=\"true\" Name=\"user-agent\">{kept}</header>"
            )),
            "the value is cut to the maximum length and marked"
        );
    }

    #[test]
    fn evidence_is_written_as_given_and_grouped_by_prefix() {
        let capture = Capture::default();
        share(
            ShareUsageConfig::default(),
            capture.clone(),
            Vec::new(),
            vec![Evidence::builder()
                .add("header.User-Agent", "agent")
                .add("query.51D_Test", "x")
                .add("server.client-ip", "192.0.2.7")
                .add("header.Accept-Language", "en")
                .build()],
        );
        let xml = &capture.messages()[0];
        assert!(
            xml.contains("<SessionId /><Sequence>0</Sequence>"),
            "no session id or sequence: {xml}"
        );
        assert!(xml.contains("<ClientIP>192.0.2.7</ClientIP>"), "{xml}");
        let end = "</Platform>";
        assert_eq!(
            &xml[xml.find(end).unwrap() + end.len()..],
            "<header Name=\"User-Agent\">agent</header>\
             <header Name=\"Accept-Language\">en</header>\
             <query Name=\"51D_Test\">x</query></Device></Devices>"
        );
    }

    /// Evidence in mixed case holding every key that is never shared, the
    /// `cookie` header, and a `session.` value that starts `51D_` and one
    /// that does not, beside a user agent.
    fn evidence_with_keys_never_shared() -> Evidence {
        Evidence::builder()
            .add("header.User-Agent", "agent")
            .add("Server.Request-Path", "/never-shared-1")
            .add("server.REQUEST-QUERY", "never-shared-2")
            .add("Query.ID.Email", "never-shared-3")
            .add("Id.Salt", "never-shared-4")
            .add("request-path", "/never-shared-5")
            .add("Query.HumanConfidence", "never-shared-6")
            .add("query.humanconfidencepage", "never-shared-7")
            .add("header.Cookie", "cookie-header")
            .add("Header.Authorization", "never-shared-8")
            .add("header.PROXY-Authorization", "never-shared-9")
            .add("session.51D_Seen", "session-51d")
            .add("Session.Other", "session-other")
            .build()
    }

    #[test]
    fn the_keys_never_shared_are_left_out_of_the_record() {
        let capture = Capture::default();
        share(
            ShareUsageConfig::default(),
            capture.clone(),
            Vec::new(),
            vec![evidence_with_keys_never_shared()],
        );
        let xml = &capture.messages()[0];
        assert!(!xml.contains("never-shared"), "{xml}");
        assert!(!xml.contains("cookie-header"), "{xml}");
        assert!(!xml.contains("session-other"), "{xml}");
        assert!(
            xml.contains("<session Name=\"51D_Seen\">session-51d</session>"),
            "{xml}"
        );
    }

    #[test]
    fn sharing_all_still_leaves_out_the_keys_never_shared() {
        let capture = Capture::default();
        share(
            ShareUsageConfig::builder().share_all_evidence(true).build(),
            capture.clone(),
            Vec::new(),
            vec![evidence_with_keys_never_shared()],
        );
        let xml = &capture.messages()[0];
        assert!(!xml.contains("never-shared"), "{xml}");
        assert!(!xml.contains("cookie-header"), "{xml}");
        assert!(
            xml.contains("<Session Name=\"Other\">session-other</Session>"),
            "{xml}"
        );
    }

    #[test]
    fn a_visitor_opening_another_page_is_not_shared_again() {
        let capture = Capture::default();
        let page = |path: &str, query: &str| {
            Evidence::builder()
                .add("header.user-agent", "agent")
                .add("server.client-ip", "192.0.2.7")
                .add("server.request-path", path)
                .add("server.request-query", query)
                .build()
        };
        share(
            ShareUsageConfig::default(),
            capture.clone(),
            Vec::new(),
            vec![page("/first", "a=1"), page("/second", "b=2")],
        );
        assert_eq!(capture.devices(), 1, "{:?}", capture.messages());
    }

    #[test]
    fn the_ignore_filter_stops_matching_requests() {
        let capture = Capture::default();
        let config = ShareUsageConfig::builder()
            .ignore_flow_data_evidence_filter([("Header.X-Test", "skip")])
            .build();
        let requests = vec![
            Evidence::builder()
                .add("header.user-agent", "one")
                .add("header.x-test", "skip")
                .build(),
            Evidence::builder()
                .add("header.user-agent", "two")
                .add("header.x-test", "Skip")
                .build(),
            user_agent("three"),
        ];
        share(config, capture.clone(), Vec::new(), requests);
        let xml = capture.messages().concat();
        assert!(
            !xml.contains(">one</"),
            "the exact match is not shared: {xml}"
        );
        assert!(xml.contains(">two</"), "values match exactly: {xml}");
        assert!(xml.contains(">three</"), "{xml}");
    }

    /// The web request is shared with the evidence, a key in both having the
    /// evidence's value and the web request's place and spelling, a key only
    /// in the evidence coming after the web request's keys, and the ignore
    /// filter reads it too.
    #[test]
    fn the_web_request_is_shared_and_the_evidence_wins() {
        let capture = Capture::default();
        let config = ShareUsageConfig::builder()
            .ignore_flow_data_evidence_filter([("header.x-skip", "yes")])
            .included_query_string_parameters(Some(["extra"]))
            .build();
        let request = |test: &str, skip: &str| {
            Evidence::builder()
                .add("header.User-Agent", "from the request")
                .add("header.X-Skip", skip)
                .add("header.X-Test", test)
                .build()
        };
        let requests = vec![
            Evidence::builder()
                .add("header.user-agent", "from the evidence")
                .add("query.extra", "added")
                .http_request(request("one", "no"))
                .build(),
            Evidence::builder()
                .http_request(request("two", "yes"))
                .build(),
        ];
        share(
            config,
            capture.clone(),
            vec![accepts(["query.extra"])],
            requests,
        );
        let xml = capture.messages().concat();
        assert!(
            xml.contains(
                "<header Name=\"User-Agent\">from the evidence</header>\
                 <header Name=\"X-Skip\">no</header>\
                 <header Name=\"X-Test\">one</header>\
                 <query Name=\"extra\">added</query>"
            ),
            "{xml}"
        );
        assert!(!xml.contains("from the request"), "{xml}");
        assert!(
            !xml.contains(">two</"),
            "the ignore filter reads the web request: {xml}"
        );
    }

    /// The ignore filter reads a key of the web request only when the key is
    /// shared, so a pair on a cookie that is not shared, found only in the
    /// web request, does not stop the request being shared.
    #[test]
    fn the_ignore_filter_reads_the_web_request_only_for_shared_keys() {
        let capture = Capture::default();
        let config = ShareUsageConfig::builder()
            .ignore_flow_data_evidence_filter([("cookie.internal", "1")])
            .build();
        let requests = vec![Evidence::builder()
            .add("header.user-agent", "one")
            .http_request(
                Evidence::builder()
                    .add("header.User-Agent", "one")
                    .add("cookie.internal", "1")
                    .build(),
            )
            .build()];
        share(config, capture.clone(), Vec::new(), requests);
        let xml = capture.messages().concat();
        assert!(xml.contains(">one</"), "{xml}");
    }

    /// A pair on a key that is never passed on stops a request being shared,
    /// in the evidence and in the web request, whatever the case of its key.
    #[test]
    fn the_ignore_filter_reads_the_keys_never_passed_on() {
        for key in [
            "Header.Authorization",
            "header.proxy-authorization",
            "Query.Signature",
            "query.request-path",
        ] {
            for in_request in [false, true] {
                let capture = Capture::default();
                share(
                    ShareUsageConfig::builder()
                        .ignore_flow_data_evidence_filter([(key, "1")])
                        .build(),
                    capture.clone(),
                    Vec::new(),
                    vec![
                        holding(in_request, &[(key, "1"), ("header.x-test", "a")]),
                        holding(in_request, &[(key, "2"), ("header.x-test", "b")]),
                    ],
                );
                let xml = capture.messages().concat();
                assert_eq!(capture.devices(), 1, "{key} {in_request}: {xml}");
                assert!(xml.contains(">b</"), "{key} {in_request}: {xml}");
            }
        }
    }

    #[test]
    fn the_share_percentage_is_the_proportion_shared() {
        const SAMPLES: usize = 100_000;
        for percentage in [0.25, 0.4, 0.6, 0.75] {
            let element = ShareUsageElement::with_sink(
                ShareUsageConfig::builder()
                    .share_percentage(percentage)
                    .build(),
                Capture::default(),
            );
            fastrand::seed(7);
            let shared = (0..SAMPLES).filter(|_| element.in_sample()).count();
            let proportion = shared as f64 / SAMPLES as f64;
            assert!(
                (proportion - percentage).abs() < 0.01,
                "{percentage} shared {proportion}"
            );
        }
    }

    #[test]
    fn small_minimum_entries_are_kept() {
        for (asked, kept) in [(0, 1), (1, 1), (10, 10), (50, 50)] {
            let config = ShareUsageConfig::builder()
                .minimum_entries_per_message(asked)
                .build();
            assert_eq!(config.minimum_entries_per_message(), kept);
        }
    }

    #[test]
    fn a_message_is_sent_once_the_minimum_is_reached() {
        let capture = Capture::default();
        let element = Arc::new(ShareUsageElement::with_sink(
            ShareUsageConfig::builder()
                .minimum_entries_per_message(2)
                .build(),
            capture.clone(),
        ));
        let pipeline = Pipeline::builder()
            .add_element(Arc::clone(&element) as Arc<dyn FlowElement>)
            .build()
            .unwrap();
        for agent in ["one", "two"] {
            pipeline
                .create_flow_data_with(user_agent(agent))
                .process()
                .unwrap();
        }
        wait_for(|| element.success_count() > 0);
        assert_eq!(element.success_count(), 1, "two records make a message");
        assert_eq!(capture.devices(), 2);
    }

    #[test]
    fn a_message_takes_up_to_twice_the_minimum_within_the_take_timeout() {
        // A take timeout far longer than processing five requests takes, so
        // every record after the minimum arrives within it.
        const TAKE_TIMEOUT_SECONDS: u64 = 5;
        let capture = Capture::default();
        share(
            ShareUsageConfig::builder()
                .minimum_entries_per_message(2)
                .take_timeout(Duration::from_secs(TAKE_TIMEOUT_SECONDS))
                .build(),
            capture.clone(),
            Vec::new(),
            ["one", "two", "three", "four", "five"]
                .into_iter()
                .map(user_agent)
                .collect(),
        );
        let sizes: Vec<usize> = capture
            .messages()
            .iter()
            .map(|xml| xml.matches("<Device>").count())
            .collect();
        assert_eq!(sizes, [4, 1], "twice the minimum, then the rest");
    }

    #[test]
    fn a_full_queue_waits_for_the_add_timeout_then_discards() {
        const ADD_TIMEOUT_MILLISECONDS: u64 = 50;
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let sent = Arc::new(AtomicU64::new(0));
        let element = Arc::new(ShareUsageElement::with_sink(
            ShareUsageConfig::builder()
                .minimum_entries_per_message(1)
                .maximum_queue_size(1)
                .add_timeout(Duration::from_millis(ADD_TIMEOUT_MILLISECONDS))
                .build(),
            Gate {
                entered: Mutex::new(entered_tx),
                release: Mutex::new(release_rx),
                sent: Arc::clone(&sent),
            },
        ));
        let pipeline = Pipeline::builder()
            .add_element(Arc::clone(&element) as Arc<dyn FlowElement>)
            .build()
            .unwrap();
        let process = |agent: &str| {
            pipeline
                .create_flow_data_with(user_agent(agent))
                .process()
                .unwrap()
        };

        // The first record goes straight to the sink, which holds it. The
        // second fills the queue of one.
        process("one");
        entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        process("two");

        // The third waits for the add timeout, then is discarded.
        let start = Instant::now();
        process("three");
        assert!(
            start.elapsed() >= Duration::from_millis(ADD_TIMEOUT_MILLISECONDS),
            "returned after {:?}",
            start.elapsed()
        );

        for _ in 0..3 {
            let _ = release_tx.send(());
        }
        drop(pipeline);
        drop(element);
        assert_eq!(sent.load(Ordering::SeqCst), 2, "the third was discarded");
    }

    #[test]
    fn a_stopped_or_full_queue_reports_why() {
        let (tx, rx) = sync_channel::<UsageRecord>(1);
        assert!(add_to_queue(&tx, UsageRecord::new(Vec::new()), Duration::ZERO).is_ok());
        assert!(matches!(
            add_to_queue(&tx, UsageRecord::new(Vec::new()), Duration::ZERO),
            Err(Discarded::QueueFull)
        ));
        drop(rx);
        assert!(matches!(
            add_to_queue(&tx, UsageRecord::new(Vec::new()), Duration::ZERO),
            Err(Discarded::Stopped)
        ));
    }

    #[test]
    fn an_add_timeout_too_long_for_the_clock_waits_for_room() {
        let (tx, rx) = sync_channel::<UsageRecord>(1);
        assert!(add_to_queue(&tx, UsageRecord::new(Vec::new()), Duration::MAX).is_ok());

        // The queue of one is full, so the next add waits until it has room.
        let taker = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            rx.recv().unwrap();
            rx
        });
        assert!(add_to_queue(&tx, UsageRecord::new(Vec::new()), Duration::MAX).is_ok());
        let rx = taker.join().unwrap();
        assert!(rx.try_recv().is_ok(), "the second record was queued");
    }

    #[test]
    fn a_request_is_shared_with_the_longest_add_timeout() {
        let capture = Capture::default();
        share(
            ShareUsageConfig::builder()
                .add_timeout(Duration::MAX)
                .build(),
            capture.clone(),
            Vec::new(),
            vec![user_agent("one")],
        );
        assert_eq!(capture.devices(), 1);
    }

    #[test]
    fn a_repeated_failure_is_logged_once_until_the_interval_passes() {
        let throttle = LogThrottle::new();
        assert_eq!(throttle.record(), Some(1));
        assert_eq!(throttle.record(), None);
        assert_eq!(throttle.record(), None);
        assert_eq!(throttle.failures.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn a_failed_send_is_counted() {
        let capture = Capture {
            failure: Some("the endpoint answered 500".to_owned()),
            ..Capture::default()
        };
        let element = Arc::new(ShareUsageElement::with_sink(
            ShareUsageConfig::builder()
                .minimum_entries_per_message(1)
                .build(),
            capture,
        ));
        let pipeline = Pipeline::builder()
            .add_element(Arc::clone(&element) as Arc<dyn FlowElement>)
            .build()
            .unwrap();
        pipeline
            .create_flow_data_with(user_agent("one"))
            .process()
            .unwrap();
        wait_for(|| element.fail_count() > 0);
        assert_eq!(element.fail_count(), 1);
        assert_eq!(element.success_count(), 0);
    }

    /// The values of each record in `batch`.
    fn values(batch: &UsageBatch) -> Vec<String> {
        batch
            .records()
            .iter()
            .flat_map(|record| record.evidence().map(|(_, _, value)| value.to_owned()))
            .collect()
    }

    #[test]
    fn a_batch_whose_send_failed_is_dropped() {
        let capture = Capture::default();
        let element = Arc::new(ShareUsageElement::with_sink(
            ShareUsageConfig::builder()
                .minimum_entries_per_message(1)
                .build(),
            FailsOnce {
                capture: capture.clone(),
                failed: AtomicBool::new(false),
            },
        ));
        let pipeline = Pipeline::builder()
            .add_element(Arc::clone(&element) as Arc<dyn FlowElement>)
            .build()
            .unwrap();
        let process = |agent: &str| {
            pipeline
                .create_flow_data_with(user_agent(agent))
                .process()
                .unwrap()
        };

        // The second request is only queued once the first batch has
        // failed, so the two are never one batch.
        process("one");
        wait_for(|| element.fail_count() > 0);
        process("two");
        wait_for(|| element.success_count() > 0);
        assert_eq!(element.fail_count(), 1);
        assert_eq!(element.success_count(), 1);
        drop(pipeline);
        drop(element);

        let batches = capture.batches();
        assert_eq!(batches.len(), 2, "nothing is sent after the second batch");
        assert_eq!(values(&batches[0]), ["one"]);
        assert_eq!(
            values(&batches[1]),
            ["two"],
            "the failed batch is not queued again"
        );
    }

    #[test]
    fn a_sink_that_panics_loses_one_batch() {
        for in_writer in [false, true] {
            let capture = Capture::default();
            let element = Arc::new(ShareUsageElement::with_sink(
                ShareUsageConfig::builder()
                    .minimum_entries_per_message(1)
                    .build(),
                PanicsOnce {
                    capture: capture.clone(),
                    in_writer,
                    panicked: AtomicBool::new(false),
                },
            ));
            let pipeline = Pipeline::builder()
                .add_element(Arc::clone(&element) as Arc<dyn FlowElement>)
                .build()
                .unwrap();
            let process = |agent: &str| {
                pipeline
                    .create_flow_data_with(user_agent(agent))
                    .process()
                    .unwrap()
            };

            // The first batch panics. The second is only queued once the
            // first has failed, so the two are never one batch.
            process("one");
            wait_for(|| element.fail_count() > 0);
            process("two");
            wait_for(|| element.success_count() > 0);

            assert_eq!(element.fail_count(), 1, "in_writer {in_writer}");
            assert_eq!(element.success_count(), 1, "in_writer {in_writer}");
            let xml = capture.messages().concat();
            assert!(!xml.contains(">one</"), "{xml}");
            assert!(
                xml.contains(">two</"),
                "the batch after the panic is delivered, in_writer {in_writer}: {xml}"
            );
            drop(pipeline);
            drop(element);
        }
    }

    #[test]
    fn a_panic_is_logged_with_its_message() {
        let text: Box<dyn Any + Send> = Box::new("text");
        let formatted: Box<dyn Any + Send> = Box::new(String::from("number 7"));
        let other: Box<dyn Any + Send> = Box::new(7_u8);
        assert_eq!(
            panic_detail(text.as_ref()),
            "Writing or delivering the batch panicked with 'text'"
        );
        assert_eq!(
            panic_detail(formatted.as_ref()),
            "Writing or delivering the batch panicked with 'number 7'"
        );
        assert_eq!(
            panic_detail(other.as_ref()),
            "Writing or delivering the batch panicked"
        );
    }

    #[test]
    fn each_record_lists_the_elements_of_the_pipeline_that_made_it() {
        let capture = Capture::default();
        let element = Arc::new(ShareUsageElement::with_sink(
            ShareUsageConfig::default(),
            capture.clone(),
        ));
        // The first pipeline is dropped before the second is built, because
        // the element can be in only one pipeline at a time.
        let first = Pipeline::builder()
            .add_element(Arc::new(SequenceElement::new()))
            .add_element(Arc::clone(&element) as Arc<dyn FlowElement>)
            .build()
            .unwrap();
        first
            .create_flow_data_with(user_agent("first-agent"))
            .process()
            .unwrap();
        drop(first);
        let second = Pipeline::builder()
            .add_element(Arc::clone(&element) as Arc<dyn FlowElement>)
            .build()
            .unwrap();
        second
            .create_flow_data_with(user_agent("second-agent"))
            .process()
            .unwrap();
        drop(second);
        drop(element);

        let xml = capture.messages().concat();
        let device = |agent: &str| {
            xml.split("<Device>")
                .find(|device| device.contains(agent))
                .unwrap()
                .to_owned()
        };
        let sequence = "<FlowElement>fiftyone_pipeline_engines_fiftyone::\
                        sequence_element::SequenceElement</FlowElement>";
        let share = "<FlowElement>fiftyone_pipeline_engines_fiftyone::\
                     share_usage_element::ShareUsageElement</FlowElement>";
        let first = device("first-agent");
        assert!(first.contains(sequence) && first.contains(share), "{first}");
        let second = device("second-agent");
        assert!(
            !second.contains(sequence) && second.contains(share),
            "{second}"
        );
    }

    #[test]
    fn the_static_values_describe_this_machine_and_pipeline() {
        let capture = Capture::default();
        share(
            ShareUsageConfig::default(),
            capture.clone(),
            vec![Arc::new(SequenceElement::new())],
            vec![user_agent("one")],
        );
        let xml = &capture.messages()[0];
        let text = |name: &str| {
            if xml.contains(&format!("<{name} />")) {
                return String::new();
            }
            let start = xml.find(&format!("<{name}>")).unwrap() + name.len() + 2;
            let end = start + xml[start..].find(&format!("</{name}>")).unwrap();
            xml[start..end].to_owned()
        };

        assert_eq!(text("Language"), "rust");
        let version = text("LanguageVersion");
        assert!(
            version.split('.').count() >= 3
                && version
                    .split('.')
                    .take(2)
                    .all(|part| part.parse::<u32>().is_ok()),
            "the compiler version, not {version}"
        );
        let platform = text("Platform");
        assert!(platform.starts_with(std::env::consts::OS), "{platform}");
        let server_ip = text("ServerIP");
        let address = server_ip.split('%').next().unwrap_or_default();
        assert!(
            server_ip.is_empty() || address.parse::<std::net::IpAddr>().is_ok(),
            "{server_ip}"
        );
        assert!(
            server_ip != "127.0.0.1" && server_ip != "::1",
            "{server_ip}"
        );
        for name in [
            "fiftyone_pipeline_engines_fiftyone::sequence_element::SequenceElement",
            "fiftyone_pipeline_engines_fiftyone::share_usage_element::ShareUsageElement",
        ] {
            assert!(
                xml.contains(&format!("<FlowElement>{name}</FlowElement>")),
                "{xml}"
            );
        }
    }

    #[test]
    fn the_sequence_elements_values_are_shared() {
        let capture = Capture::default();
        share(
            ShareUsageConfig::default(),
            capture.clone(),
            vec![Arc::new(SequenceElement::new())],
            vec![Evidence::builder()
                .add("header.user-agent", "one")
                .add(EVIDENCE_SESSIONID, "session")
                .add(EVIDENCE_SEQUENCE, "3")
                .build()],
        );
        let xml = &capture.messages()[0];
        assert!(xml.contains("<SessionId>session</SessionId>"), "{xml}");
        assert!(
            xml.contains("<Sequence>4</Sequence>"),
            "the incremented sequence: {xml}"
        );
    }

    /// Three calls in one session, as the cloud's own test makes them. The
    /// first has no sequence, the second the sequence the first was given
    /// and the same values, and the third the next sequence and a changed
    /// `51D_` value. The session id and sequence never take part in the
    /// repeat comparison, whatever is shared, so the second call is a repeat
    /// and is not shared, and the third is shared with the same session id
    /// and its own sequence. Every record is sent before the element is
    /// dropped, so a missing record is not a matter of timing.
    #[test]
    fn a_repeat_in_one_session_is_shared_once_whatever_its_sequence() {
        for share_all in [false, true] {
            let capture = Capture::default();
            let element = Arc::new(ShareUsageElement::with_sink(
                ShareUsageConfig::builder()
                    .share_all_evidence(share_all)
                    .build(),
                capture.clone(),
            ));
            let pipeline = Pipeline::builder()
                .add_element(Arc::new(SequenceElement::new()))
                .add_element(Arc::clone(&element) as Arc<dyn FlowElement>)
                .build()
                .unwrap();
            // Process one call and return the session id it ended with.
            let call = |session: Option<&str>, sequence: Option<&str>, width: &str| {
                let mut evidence = Evidence::builder()
                    .add("header.user-agent", "agent")
                    .add("query.51D_ScreenPixelsWidth", width);
                if let Some(session) = session {
                    evidence = evidence.add(EVIDENCE_SESSIONID, session);
                }
                if let Some(sequence) = sequence {
                    evidence = evidence.add(EVIDENCE_SEQUENCE, sequence);
                }
                let mut data = pipeline.create_flow_data_with(evidence.build());
                data.process().unwrap();
                data.evidence()
                    .get(EVIDENCE_SESSIONID)
                    .expect("the sequence element adds a session id")
                    .to_owned()
            };
            let session = call(None, None, "1080");
            call(Some(&session), Some("1"), "1080");
            call(Some(&session), Some("2"), "1440");
            drop(pipeline);
            drop(element);

            let xml = capture.messages().concat();
            let records: Vec<&str> = xml.split("<Device>").skip(1).collect();
            assert_eq!(records.len(), 2, "share all {share_all}: {xml}");
            for (record, sequence) in records.iter().zip([1, 3]) {
                let ids =
                    format!("<SessionId>{session}</SessionId><Sequence>{sequence}</Sequence>");
                assert!(record.contains(&ids), "share all {share_all}: {xml}");
            }
            assert!(records[0].contains(">1080</query>"), "{xml}");
            assert!(records[1].contains(">1440</query>"), "{xml}");
        }
    }

    /// Process one request for each of the given values of the cookie
    /// `cookie`, all with the same User-Agent and a `51D_Other` cookie, and
    /// return the usage sharing message. The values are the flow data's
    /// evidence, or with `in_request` only the web request's.
    fn shared_for_sessions(
        config: ShareUsageConfig,
        cookie: &str,
        sessions: &[&str],
        in_request: bool,
    ) -> String {
        let capture = Capture::default();
        let element = Arc::new(ShareUsageElement::with_sink(config, capture.clone()));
        let pipeline = Pipeline::builder()
            .add_element(Arc::clone(&element) as Arc<dyn FlowElement>)
            .build()
            .unwrap();
        for session in sessions {
            let values = Evidence::builder()
                .add("header.user-agent", "agent")
                .add(format!("cookie.{cookie}"), *session)
                .add("cookie.51D_Other", "other")
                .build();
            let evidence = if in_request {
                Evidence::builder().http_request(values).build()
            } else {
                values
            };
            let mut data = pipeline.create_flow_data_with(evidence);
            data.process().unwrap();
        }
        drop(pipeline);
        drop(element);
        capture.messages().concat()
    }

    /// With track session on, the session cookie is compared with the
    /// evidence, so the same evidence from a new session is shared again
    /// while a repeat within one session is not. With it off, the session
    /// makes no difference.
    #[test]
    fn a_new_session_is_shared_again_only_with_track_session_on() {
        for share_all in [false, true] {
            let off = shared_for_sessions(
                ShareUsageConfig::builder()
                    .share_all_evidence(share_all)
                    .build(),
                "sid",
                &["a", "a", "b"],
                false,
            );
            assert_eq!(
                off.matches("<Device>").count(),
                1,
                "share all {share_all}: {off}"
            );

            let on = shared_for_sessions(
                ShareUsageConfig::builder()
                    .share_all_evidence(share_all)
                    .track_session("sid")
                    .build(),
                "sid",
                &["a", "a", "b"],
                false,
            );
            assert_eq!(
                on.matches("<Device>").count(),
                2,
                "share all {share_all}: {on}"
            );
            assert!(!on.contains("Name=\"sid\""), "share all {share_all}: {on}");
        }
    }

    /// The session cookie is read from the web request as well as from the
    /// evidence, and its name matches in any letter case.
    #[test]
    fn the_session_cookie_is_read_from_the_web_request_in_any_case() {
        for in_request in [false, true] {
            let xml = shared_for_sessions(
                ShareUsageConfig::builder().track_session("SID").build(),
                "sid",
                &["a", "a", "b"],
                in_request,
            );
            assert_eq!(
                xml.matches("<Device>").count(),
                2,
                "in the web request {in_request}: {xml}"
            );
            assert!(
                !xml.to_lowercase().contains("name=\"sid\""),
                "in the web request {in_request}: {xml}"
            );
            assert!(
                xml.contains("<cookie Name=\"51D_Other\">other</cookie>"),
                "in the web request {in_request}: {xml}"
            );
        }
    }

    /// usage-sharing-element.md: the session cookie is shared only when its
    /// name starts with `51D_`, as no other cookie is, whether or not all
    /// evidence is shared.
    #[test]
    fn the_session_cookie_is_shared_only_when_its_name_starts_51d() {
        for share_all in [false, true] {
            for (cookie, shared) in [("51D_Session", true), ("sid", false)] {
                let xml = shared_for_sessions(
                    ShareUsageConfig::builder()
                        .share_all_evidence(share_all)
                        .track_session(cookie)
                        .build(),
                    cookie,
                    &["a"],
                    false,
                );
                assert!(
                    xml.contains("<cookie Name=\"51D_Other\">other</cookie>"),
                    "share all {share_all}, {cookie}: {xml}"
                );
                assert_eq!(
                    xml.contains(&format!("<cookie Name=\"{cookie}\">a</cookie>")),
                    shared,
                    "share all {share_all}, {cookie}: {xml}"
                );
            }
        }
    }

    /// A sink that holds every send until the test lets it go.
    struct Held {
        release: Arc<Mutex<mpsc::Receiver<()>>>,
        received: Arc<AtomicUsize>,
    }

    impl UsageSink for Held {
        fn receive(&self, _batch: UsageBatch) -> std::result::Result<(), SinkError> {
            let _ = self.release.lock().unwrap().recv();
            self.received.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    /// usage-sharing-element.md: "The process function SHOULD get the data
    /// it needs and complete as soon as possible." Process returns while
    /// the send it queued is still held, so it never waits for a send. The
    /// test does not measure how long process takes. It fails only when
    /// process waits for the held send, which then never ends.
    #[test]
    fn process_completes_while_the_send_is_held() {
        const RECORDS: usize = 5;
        let (release, held) = mpsc::channel();
        let received = Arc::new(AtomicUsize::new(0));
        let element = Arc::new(ShareUsageElement::with_sink(
            ShareUsageConfig::builder()
                .minimum_entries_per_message(1)
                .maximum_queue_size(RECORDS * 2)
                .build(),
            Held {
                release: Arc::new(Mutex::new(held)),
                received: Arc::clone(&received),
            },
        ));
        let pipeline = Pipeline::builder()
            .add_element(Arc::clone(&element) as Arc<dyn FlowElement>)
            .build()
            .unwrap();

        let (done, finished) = mpsc::channel();
        let processing = {
            let pipeline = Arc::clone(&pipeline);
            std::thread::spawn(move || {
                for i in 0..RECORDS {
                    let mut data = pipeline.create_flow_data_with(
                        Evidence::builder()
                            .add("header.user-agent", format!("agent-{i}"))
                            .build(),
                    );
                    data.process().unwrap();
                }
                done.send(()).unwrap();
            })
        };

        // Nothing releases the sink before this, so process finishing here
        // shows it did not wait for a send.
        let returned = finished.recv_timeout(Duration::from_secs(60)).is_ok();
        let sent_before_return = received.load(Ordering::SeqCst);
        for _ in 0..RECORDS {
            let _ = release.send(());
        }
        drop(release);
        assert!(returned, "process waited for the held send");
        assert_eq!(
            sent_before_return, 0,
            "a send ended before the sink was released"
        );
        processing.join().unwrap();
        drop(pipeline);
        drop(element);
    }

    /// An element that accepts the evidence its filter lists and does nothing,
    /// so the Pipeline uses those keys.
    struct Accepts {
        filter: EvidenceKeyFilterWhitelist,
    }

    impl FlowElement for Accepts {
        fn process(&self, _data: &mut FlowData) -> Result<()> {
            Ok(())
        }
        fn data_key(&self) -> &str {
            "accepts"
        }
        fn evidence_key_filter(&self) -> &dyn EvidenceKeyFilter {
            &self.filter
        }
        fn properties(&self) -> &[PropertyMetaData] {
            &[]
        }
    }

    /// An element in the Pipeline that accepts `keys`.
    fn accepts<const N: usize>(keys: [&str; N]) -> Arc<dyn FlowElement> {
        Arc::new(Accepts {
            filter: EvidenceKeyFilterWhitelist::new(keys),
        })
    }

    /// A request with a `password` parameter no element accepts, a `51D_`
    /// parameter and a `campaign` parameter, in the evidence or, as a web
    /// integration gives the query string and a POST request's form, in the
    /// web request.
    fn with_parameters(in_request: bool) -> Evidence {
        let parameters = [
            ("query.password", "secret"),
            ("query.51D_ScreenPixelsWidth", "1080"),
            ("query.campaign", "spring"),
        ];
        let mut builder = Evidence::builder().add("header.user-agent", "agent");
        if in_request {
            let mut request = Evidence::builder();
            for (key, value) in parameters {
                request = request.add(key, value);
            }
            builder = builder.http_request(request.build());
        } else {
            for (key, value) in parameters {
                builder = builder.add(key, value);
            }
        }
        builder.build()
    }

    /// usage-sharing-element.md: a query string or form parameter is shared
    /// only when its name starts with `51D_` or a Flow Element in the
    /// Pipeline accepts it, whatever the configuration and even when all
    /// evidence is shared.
    #[test]
    fn only_51d_parameters_and_those_the_pipeline_uses_are_shared() {
        for share_all in [false, true] {
            for in_request in [false, true] {
                let case = format!("share all {share_all}, in the web request {in_request}");
                for (used, campaign) in [(Vec::new(), false), (vec!["query.campaign"], true)] {
                    let capture = Capture::default();
                    let before = used.iter().map(|key| accepts([*key])).collect::<Vec<_>>();
                    share(
                        ShareUsageConfig::builder()
                            .share_all_evidence(share_all)
                            .build(),
                        capture.clone(),
                        before,
                        vec![with_parameters(in_request)],
                    );
                    let xml = capture.messages().concat();
                    assert!(!xml.contains("secret"), "{case}: {xml}");
                    assert!(
                        xml.contains("Name=\"51D_ScreenPixelsWidth\""),
                        "{case}: {xml}"
                    );
                    assert_eq!(
                        xml.contains(">spring</query>"),
                        campaign,
                        "{case}, campaign used {campaign}: {xml}"
                    );
                }
            }
        }
    }

    /// Evidence with `values`, or with `in_request`, a web request with them.
    fn holding(in_request: bool, values: &[(&str, &str)]) -> Evidence {
        let mut held = Evidence::builder();
        for (key, value) in values {
            held = held.add(key, *value);
        }
        if in_request {
            Evidence::builder().http_request(held.build()).build()
        } else {
            held.build()
        }
    }

    /// The two headers that hold credentials are not shared and the Referer
    /// header is shared up to its first `?`, whatever the configuration and
    /// whatever an element accepts.
    #[test]
    fn credentials_are_not_shared_and_the_referer_has_no_query_string() {
        for share_all in [false, true] {
            for in_request in [false, true] {
                let case = format!("share all {share_all}, in the web request {in_request}");
                let capture = Capture::default();
                share(
                    ShareUsageConfig::builder()
                        .share_all_evidence(share_all)
                        .build(),
                    capture.clone(),
                    vec![accepts([
                        "header.authorization",
                        "header.proxy-authorization",
                        "header.referer",
                    ])],
                    vec![holding(
                        in_request,
                        &[
                            ("header.Authorization", "secret-1"),
                            ("header.Proxy-Authorization", "secret-2"),
                            ("header.Referer", "https://example.com/a?secret-3"),
                            ("header.X-Test", "a?b"),
                        ],
                    )],
                );
                let xml = capture.messages().concat();
                assert!(!xml.contains("secret"), "{case}: {xml}");
                assert!(!xml.contains("uthorization"), "{case}: {xml}");
                assert!(
                    xml.contains(
                        "<header Name=\"Referer\">https://example.com/a</header>\
                         <header Name=\"X-Test\">a?b</header>"
                    ),
                    "{case}: {xml}"
                );
            }
        }
    }

    /// Requests that would share the same values are a repeat, so the Referer
    /// header is compared without its query string and credentials are not
    /// compared.
    #[test]
    fn a_repeat_is_found_by_the_values_shared() {
        for in_request in [false, true] {
            let capture = Capture::default();
            let request = |page: &str, credentials: &str| {
                holding(
                    in_request,
                    &[
                        ("header.referer", &format!("https://example.com/{page}")),
                        ("header.authorization", credentials),
                    ],
                )
            };
            share(
                ShareUsageConfig::default(),
                capture.clone(),
                Vec::new(),
                vec![
                    request("one?a=1", "1"),
                    request("one?a=2", "1"),
                    request("one", "2"),
                    request("two?a=1", "1"),
                ],
            );
            assert_eq!(capture.devices(), 2, "{:?}", capture.messages());
        }
    }

    /// The eight query keys are not shared from the evidence or from the web
    /// request, though an element accepts them, and the headers are.
    #[test]
    fn the_evidence_never_passed_on_is_not_shared_from_the_web_request() {
        const KEYS: [&str; 9] = [
            "query.signature",
            "query.signature-input",
            "query.signature-agent",
            "query.host",
            "query.protocol",
            "query.request-method",
            "query.request-path",
            "query.request-query",
            "query.campaign",
        ];
        for share_all in [false, true] {
            for in_request in [false, true] {
                let capture = Capture::default();
                let mut values = KEYS.map(|key| (key, "parameter")).to_vec();
                values.push(("header.host", "example.com"));
                share(
                    ShareUsageConfig::builder()
                        .share_all_evidence(share_all)
                        .build(),
                    capture.clone(),
                    vec![accepts(KEYS)],
                    vec![holding(in_request, &values)],
                );
                let xml = capture.messages().concat();
                let case = format!("share all {share_all}, in the web request {in_request}");
                assert_eq!(xml.matches("parameter").count(), 1, "{case}: {xml}");
                assert!(
                    xml.contains("<query Name=\"campaign\">parameter</query>"),
                    "{case}: {xml}"
                );
                assert!(
                    xml.contains("<header Name=\"host\">example.com</header>"),
                    "{case}: {xml}"
                );
            }
        }
    }

    /// usage-sharing-element.md: the included query string parameters and
    /// share all query string parameters options are deprecated and change
    /// nothing that is shared. Share all query string parameters gives `None`
    /// here, and an included parameter gives a list.
    #[test]
    fn the_deprecated_parameter_options_change_nothing_shared() {
        let configs = [
            ShareUsageConfig::builder()
                .included_query_string_parameters(Some(["password", "campaign"]))
                .build(),
            ShareUsageConfig::builder()
                .included_query_string_parameters(None::<Vec<&str>>)
                .build(),
        ];
        for config in configs {
            let capture = Capture::default();
            share(
                config,
                capture.clone(),
                Vec::new(),
                vec![with_parameters(false)],
            );
            let xml = capture.messages().concat();
            assert!(!xml.contains("secret"), "{xml}");
            assert!(!xml.contains(">spring</query>"), "{xml}");
            assert!(xml.contains("Name=\"51D_ScreenPixelsWidth\""), "{xml}");
        }
    }

    /// A parameter that is not shared does not make a request new to the
    /// repeat evidence tracker, and one the Pipeline uses does.
    #[test]
    fn only_a_shared_parameter_makes_a_request_new() {
        for (key, used, devices) in [("query.password", false, 1), ("query.campaign", true, 2)] {
            let capture = Capture::default();
            let before = if used {
                vec![accepts([key])]
            } else {
                Vec::new()
            };
            let request = |value: &str| {
                Evidence::builder()
                    .add("header.user-agent", "agent")
                    .add(key, value)
                    .build()
            };
            share(
                ShareUsageConfig::default(),
                capture.clone(),
                before,
                vec![request("one"), request("two")],
            );
            assert_eq!(capture.devices(), devices, "{key}");
        }
    }

    /// An element that replaces the session id and sequence evidence.
    struct Rewrite {
        filter: EvidenceKeyFilterWhitelist,
    }

    impl FlowElement for Rewrite {
        fn process(&self, data: &mut FlowData) -> Result<()> {
            data.add_evidence(EVIDENCE_SESSIONID, "rewritten");
            data.add_evidence(EVIDENCE_SEQUENCE, "9");
            Ok(())
        }
        fn data_key(&self) -> &str {
            "rewrite"
        }
        fn evidence_key_filter(&self) -> &dyn EvidenceKeyFilter {
            &self.filter
        }
        fn properties(&self) -> &[PropertyMetaData] {
            &[]
        }
    }

    #[test]
    fn the_session_id_and_sequence_are_read_from_the_evidence() {
        let capture = Capture::default();
        let rewrite = Rewrite {
            filter: EvidenceKeyFilterWhitelist::new([EVIDENCE_SESSIONID, EVIDENCE_SEQUENCE]),
        };
        share(
            ShareUsageConfig::default(),
            capture.clone(),
            vec![
                Arc::new(SequenceElement::new()) as Arc<dyn FlowElement>,
                Arc::new(rewrite) as Arc<dyn FlowElement>,
            ],
            vec![Evidence::builder()
                .add("header.user-agent", "one")
                .add(EVIDENCE_SESSIONID, "session")
                .add(EVIDENCE_SEQUENCE, "3")
                .build()],
        );
        let xml = &capture.messages()[0];
        assert!(xml.contains("<SessionId>rewritten</SessionId>"), "{xml}");
        assert!(xml.contains("<Sequence>9</Sequence>"), "{xml}");
    }

    #[test]
    fn without_a_sequence_element_the_evidence_values_are_shared() {
        let capture = Capture::default();
        share(
            ShareUsageConfig::default(),
            capture.clone(),
            Vec::new(),
            vec![Evidence::builder()
                .add("header.user-agent", "one")
                .add(EVIDENCE_SESSIONID, "session")
                .add(EVIDENCE_SEQUENCE, "3")
                .build()],
        );
        let xml = &capture.messages()[0];
        assert!(xml.contains("<SessionId>session</SessionId>"), "{xml}");
        assert!(xml.contains("<Sequence>3</Sequence>"), "{xml}");
    }

    #[test]
    fn a_sequence_that_is_not_a_32_bit_integer_is_written_as_0() {
        let capture = Capture::default();
        share(
            ShareUsageConfig::default(),
            capture.clone(),
            Vec::new(),
            ["2147483648", "five"]
                .into_iter()
                .map(|sequence| {
                    Evidence::builder()
                        .add("header.user-agent", sequence)
                        .add(EVIDENCE_SEQUENCE, sequence)
                        .build()
                })
                .collect(),
        );
        let xml = capture.messages().concat();
        assert_eq!(xml.matches("<Sequence>0</Sequence>").count(), 2, "{xml}");
    }

    #[test]
    fn a_sink_receives_the_records_and_the_document() {
        // An Arc of the sink, so the test keeps a handle to it.
        let capture = Arc::new(Capture::default());
        share(
            ShareUsageConfig::default(),
            Arc::clone(&capture),
            Vec::new(),
            vec![Evidence::builder()
                .add("header.User-Agent", "agent")
                .add(EVIDENCE_SESSIONID, "session")
                .add(EVIDENCE_SEQUENCE, "3")
                .add(EVIDENCE_CLIENT_IP_KEY, "192.0.2.7")
                .build()],
        );
        let batches = capture.batches();
        assert_eq!(batches.len(), 1);
        assert_eq!(batches[0].records().len(), 1);
        let record = &batches[0].records()[0];
        assert_eq!(record.session_id(), "session");
        assert_eq!(record.sequence(), 3);
        assert_eq!(record.client_ip(), "192.0.2.7");
        assert_eq!(
            record.flow_elements(),
            ["fiftyone_pipeline_engines_fiftyone::share_usage_element::ShareUsageElement"]
        );
        assert_eq!(
            record.evidence().collect::<Vec<_>>(),
            [("header", "User-Agent", "agent")]
        );
        let xml = batches[0].document();
        assert!(
            xml.starts_with("\u{FEFF}<?xml version=\"1.0\" encoding=\"utf-8\"?><Devices><Device>"),
            "{xml}"
        );
        assert!(
            xml.contains("<SessionId>session</SessionId><Sequence>3</Sequence>"),
            "{xml}"
        );
        assert!(xml.contains("<ClientIP>192.0.2.7</ClientIP>"), "{xml}");
    }

    #[test]
    fn a_sinks_elements_are_written_around_each_record() {
        let capture = Capture::default();
        share(
            ShareUsageConfig::default(),
            Arc::new(Wrapping(capture.clone())),
            Vec::new(),
            vec![Evidence::builder()
                .add("header.User-Agent", "agent")
                .add(EVIDENCE_SESSIONID, "session")
                .build()],
        );
        let xml = &capture.messages()[0];
        assert!(
            xml.contains("<Device><Before>session</Before><SessionId>session</SessionId>"),
            "{xml}"
        );
        assert!(
            xml.contains("</Version><Product>Pipeline.Custom</Product><Language>"),
            "the product is replaced and no FlowElement is written: {xml}"
        );
        let after = if xml.contains("<ServerIP />") {
            "<After />".to_owned()
        } else {
            let start = xml.find("<ServerIP>").unwrap() + "<ServerIP>".len();
            let end = xml.find("</ServerIP>").unwrap();
            format!("<After>{}</After>", &xml[start..end])
        };
        assert!(
            xml.ends_with(&format!(
                "<header Name=\"User-Agent\">agent</header>\
                 {after}</Device></Devices>"
            )),
            "{xml}"
        );
    }

    #[test]
    fn a_sink_element_that_cannot_be_named_fails_the_batch() {
        let received = Arc::new(AtomicU64::new(0));
        let element = Arc::new(ShareUsageElement::with_sink(
            ShareUsageConfig::builder()
                .minimum_entries_per_message(1)
                .build(),
            Misnamed(Arc::clone(&received)),
        ));
        let pipeline = Pipeline::builder()
            .add_element(Arc::clone(&element) as Arc<dyn FlowElement>)
            .build()
            .unwrap();
        pipeline
            .create_flow_data_with(user_agent("one"))
            .process()
            .unwrap();
        wait_for(|| element.fail_count() > 0);
        assert_eq!(element.fail_count(), 1);
        assert_eq!(element.success_count(), 0);
        assert_eq!(
            received.load(Ordering::SeqCst),
            0,
            "the sink is not given the batch"
        );
    }

    #[test]
    fn the_distribution_name_is_read_from_os_release() {
        let text = "NAME=\"Ubuntu\"\nVERSION_ID=\"22.04\"\nPRETTY_NAME=\"Ubuntu 22.04.4 LTS\"\n";
        assert_eq!(os_release_name(text).as_deref(), Some("Ubuntu 22.04.4 LTS"));
        assert_eq!(
            os_release_name("PRETTY_NAME=Alpine").as_deref(),
            Some("Alpine")
        );
        assert_eq!(os_release_name("NAME=x"), None);
    }

    #[test]
    fn the_product_version_is_read_from_a_property_list() {
        let plist = "<dict>\n\t<key>ProductName</key>\n\t<string>macOS</string>\n\t\
                     <key>ProductVersion</key>\n\t<string>14.5</string>\n</dict>";
        assert_eq!(
            plist_string(plist, "ProductVersion").as_deref(),
            Some("14.5")
        );
        assert_eq!(plist_string(plist, "Missing"), None);
    }

    /// A sink that keeps each batch in a [`Capture`], and fails the first
    /// `failures` batches.
    struct FailsFirst {
        capture: Capture,
        failures: usize,
    }

    impl UsageSink for FailsFirst {
        fn receive(&self, batch: UsageBatch) -> std::result::Result<(), SinkError> {
            self.capture.receive(batch)?;
            if self.capture.batches().len() <= self.failures {
                Err("the endpoint answered 503".into())
            } else {
                Ok(())
            }
        }
    }

    /// The pause the specification's defaults give after ten failed sends.
    const DEFAULT_FIRST_PAUSE: Duration = Duration::from_secs(2);

    /// How long a test waits for a pause to read the stopped clock, so it
    /// only ends a hang.
    const PAUSE_GUARD: Duration = Duration::from_secs(60);

    impl Closing {
        /// Stop the clock of the pauses at the time it is.
        fn stop_clock(&self) {
            self.state().stopped_clock = Some((Instant::now(), 0));
        }

        /// Move the stopped clock on, and wake a pause to read it.
        fn advance_clock(&self, by: Duration) {
            let mut state = self.state();
            let (now, _) = state.stopped_clock.expect("the clock is not stopped");
            state.stopped_clock = Some((now + by, 0));
            drop(state);
            self.changed.notify_all();
        }

        /// True once a pause has read the clock twice from now, which one
        /// that ends at its first read does not.
        fn still_paused(&self) -> bool {
            if let Some((_, reads)) = &mut self.state().stopped_clock {
                *reads = 0;
            }
            let guard = Instant::now() + PAUSE_GUARD;
            while Instant::now() < guard {
                self.changed.notify_all();
                if self
                    .state()
                    .stopped_clock
                    .is_some_and(|(_, reads)| reads > 1)
                {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            false
        }
    }

    /// A usage sharing element with the default recovery settings in a
    /// pipeline of its own, sending each record in a message of its own as
    /// soon as it is queued.
    fn sending_each_record(
        sink: impl UsageSink + 'static,
    ) -> (Arc<ShareUsageElement>, Arc<Pipeline>) {
        let config = ShareUsageConfig::builder()
            .minimum_entries_per_message(1)
            .take_timeout(Duration::ZERO)
            .build();
        let element = Arc::new(ShareUsageElement::with_sink(config, sink));
        let pipeline = Pipeline::builder()
            .add_element(Arc::clone(&element) as Arc<dyn FlowElement>)
            .build()
            .unwrap();
        (element, pipeline)
    }

    /// Stop the clock of the element's pauses, then process ten requests,
    /// waiting for each to be sent, so that ten sends fail within the default
    /// window of 100 seconds and the pause they start lasts until a test
    /// moves the clock on.
    fn fail_ten_sends(element: &ShareUsageElement, pipeline: &Arc<Pipeline>, capture: &Capture) {
        element.closing.stop_clock();
        for n in 0..10 {
            pipeline
                .create_flow_data_with(user_agent(&format!("failing-{n}")))
                .process()
                .unwrap();
            wait_for(|| capture.batches().len() == n + 1);
        }
        assert_eq!(capture.batches().len(), 10);
    }

    /// usage-sharing-element.md, "Back-off after failed sends": ten failed
    /// sends within 100 seconds pause sending for 2 seconds, Evidence is
    /// still queued and processing does not wait, and when the pause ends
    /// the queue drains without more requests.
    #[test]
    fn sending_pauses_after_failed_sends_and_the_queue_drains_when_it_ends() {
        let capture = Capture::default();
        let (element, pipeline) = sending_each_record(FailsFirst {
            capture: capture.clone(),
            failures: 10,
        });
        fail_ten_sends(&element, &pipeline, &capture);

        for n in 0..3 {
            pipeline
                .create_flow_data_with(user_agent(&format!("queued-{n}")))
                .process()
                .unwrap();
        }
        // The clock is stopped, so processing returned during the pause.
        assert!(element.closing.still_paused(), "no pause started");
        element
            .closing
            .advance_clock(DEFAULT_FIRST_PAUSE - Duration::from_millis(1));
        assert!(element.closing.still_paused(), "the pause ended early");
        assert_eq!(capture.devices(), 10, "a message was sent while paused");

        element.closing.advance_clock(Duration::from_millis(1));
        wait_for(|| capture.devices() == 13);
        assert_eq!(capture.devices(), 13, "the queue did not drain");
        drop(pipeline);
        drop(element);
    }

    /// usage-sharing-element.md, "Cleanup": while sending is paused,
    /// cleanup does not send, and the entries still queued are discarded.
    #[test]
    fn closing_while_sending_is_paused_sends_nothing_more() {
        let capture = Capture {
            failure: Some("the endpoint answered 503".to_owned()),
            ..Capture::default()
        };
        let (element, pipeline) = sending_each_record(capture.clone());
        fail_ten_sends(&element, &pipeline, &capture);

        for n in 0..2 {
            pipeline
                .create_flow_data_with(user_agent(&format!("queued-{n}")))
                .process()
                .unwrap();
        }
        drop(pipeline);
        drop(element);

        assert_eq!(
            capture.batches().len(),
            10,
            "a message was sent while paused"
        );
    }

    /// A back-off with the default settings.
    fn default_back_off() -> BackOff {
        BackOff::new(&ShareUsageConfig::default())
    }

    /// Fail `count` sends one second apart from `start`, returning the
    /// pause the last one starts.
    fn fail_sends(back_off: &mut BackOff, start: Instant, count: u64) -> f64 {
        let mut pause = 0.0;
        for n in 0..count {
            pause = back_off.failed(start + Duration::from_secs(n));
        }
        pause
    }

    /// Item 1: the failures to enter recovery within the failures window
    /// pause sending for the initial recovery delay.
    #[test]
    fn ten_failures_within_the_window_pause_for_the_initial_delay() {
        let mut back_off = default_back_off();
        let start = Instant::now();
        assert_eq!(fail_sends(&mut back_off, start, 9), 0.0);
        assert_eq!(back_off.failed(start + Duration::from_secs(9)), 2.0);
    }

    /// Item 1: failures older than the window are not counted.
    #[test]
    fn failures_older_than_the_window_are_not_counted() {
        let mut back_off = default_back_off();
        let start = Instant::now();
        assert_eq!(back_off.failed(start), 0.0);
        let later = start + Duration::from_secs(101);
        assert_eq!(fail_sends(&mut back_off, later, 9), 0.0);
        assert_eq!(back_off.failed(later + Duration::from_secs(9)), 2.0);
    }

    /// Item 1: successful sends between the failures do not reset the count.
    #[test]
    fn successful_sends_between_failures_do_not_reset_the_count() {
        let mut back_off = default_back_off();
        let start = Instant::now();
        for n in 0..9 {
            assert_eq!(back_off.failed(start + Duration::from_secs(n)), 0.0);
            assert!(!back_off.succeeded(), "no back-off to end");
        }
        assert_eq!(back_off.failed(start + Duration::from_secs(9)), 2.0);
    }

    /// Items 2 and 3: a failed trial multiplies the pause up to the maximum,
    /// and a successful send ends the back-off, so failures are counted from
    /// zero again and the next pause is the initial delay.
    #[test]
    fn failed_trials_lengthen_the_pause_and_a_success_ends_it() {
        let mut back_off = default_back_off();
        let start = Instant::now();
        assert_eq!(fail_sends(&mut back_off, start, 10), 2.0);
        let mut pauses = Vec::new();
        for n in 0..9 {
            pauses.push(back_off.failed(start + Duration::from_secs(20 + n)));
        }
        assert_eq!(
            pauses,
            [4.0, 8.0, 16.0, 32.0, 64.0, 128.0, 256.0, 300.0, 300.0]
        );
        assert!(back_off.succeeded(), "the success ends the back-off");
        assert!(!back_off.succeeded());
        let after = start + Duration::from_secs(40);
        assert_eq!(fail_sends(&mut back_off, after, 9), 0.0);
        assert_eq!(back_off.failed(after + Duration::from_secs(9)), 2.0);
    }

    /// The pause is never longer than the maximum, even the first.
    #[test]
    fn the_first_pause_is_no_longer_than_the_maximum() {
        let config = ShareUsageConfig::builder()
            .failures_to_enter_recovery(1)
            .and_then(|builder| builder.initial_recovery_delay(Duration::from_secs(10)))
            .and_then(|builder| builder.max_recovery_delay(Duration::from_secs(3)))
            .unwrap()
            .build();
        let mut back_off = BackOff::new(&config);
        assert_eq!(back_off.failed(Instant::now()), 3.0);
    }

    /// "Configuration options": the defaults, and a value outside the range
    /// given is rejected.
    #[test]
    fn the_recovery_settings_have_the_defaults_and_ranges_given() {
        let config = ShareUsageConfig::default();
        assert_eq!(config.failures_to_enter_recovery(), 10);
        assert_eq!(config.failures_window(), Duration::from_secs(100));
        assert_eq!(config.initial_recovery_delay(), Duration::from_secs(2));
        assert_eq!(config.max_recovery_delay(), Duration::from_secs(300));
        assert_eq!(config.recovery_multiplier(), 2.0);

        let builder = ShareUsageConfig::builder;
        let message = |result: Result<ShareUsageConfigBuilder>| match result {
            Err(error) => error.to_string(),
            Ok(_) => panic!("the value was accepted"),
        };
        for failures in [0, 101] {
            assert!(
                message(builder().failures_to_enter_recovery(failures))
                    .contains("failuresToEnterRecovery must be within 1 and 100"),
                "{failures}"
            );
        }
        assert!(
            message(builder().failures_window(Duration::from_millis(999)))
                .contains("Must be 1 or more. (Parameter 'failuresWindowSeconds')")
        );
        assert!(message(builder().initial_recovery_delay(Duration::ZERO))
            .contains("Must be more than 0. (Parameter 'initialDelaySeconds')"));
        assert!(message(builder().max_recovery_delay(Duration::ZERO))
            .contains("Must be more than 0. (Parameter 'maxDelaySeconds')"));
        for multiplier in [0.99, f64::NAN] {
            assert!(
                message(builder().recovery_multiplier(multiplier))
                    .contains("Must be 1 or more. (Parameter 'multiplier')"),
                "{multiplier}"
            );
        }

        let config = builder()
            .failures_to_enter_recovery(100)
            .and_then(|b| b.failures_window(Duration::from_secs(1)))
            .and_then(|b| b.initial_recovery_delay(Duration::from_nanos(1)))
            .and_then(|b| b.max_recovery_delay(Duration::from_nanos(1)))
            .and_then(|b| b.recovery_multiplier(1.0))
            .expect("the limits are accepted")
            .build();
        assert_eq!(config.failures_to_enter_recovery(), 100);
        assert_eq!(config.failures_window(), Duration::from_secs(1));
        assert_eq!(config.initial_recovery_delay(), Duration::from_nanos(1));
        assert_eq!(config.max_recovery_delay(), Duration::from_nanos(1));
        assert_eq!(config.recovery_multiplier(), 1.0);
    }

    /// The longest a drop during a pause of 300 seconds may take before the
    /// test fails. A drop that waited for the pause would take 300 seconds.
    const DROP_DURING_A_LONG_PAUSE_LIMIT: Duration = Duration::from_secs(60);

    /// "Cleanup": while sending is paused, cleanup does not wait for the
    /// pause to end and sends nothing.
    #[test]
    fn closing_does_not_wait_for_a_pause_to_end() {
        let capture = Capture {
            failure: Some("the endpoint answered 503".to_owned()),
            ..Capture::default()
        };
        let config = ShareUsageConfig::builder()
            .minimum_entries_per_message(1)
            .take_timeout(Duration::ZERO)
            .failures_to_enter_recovery(1)
            .and_then(|b| b.initial_recovery_delay(Duration::from_secs(300)))
            .unwrap()
            .build();
        let element = Arc::new(ShareUsageElement::with_sink(config, capture.clone()));
        let pipeline = Pipeline::builder()
            .add_element(Arc::clone(&element) as Arc<dyn FlowElement>)
            .build()
            .unwrap();
        pipeline
            .create_flow_data_with(user_agent("failing"))
            .process()
            .unwrap();
        wait_for(|| element.fail_count() == 1);
        pipeline
            .create_flow_data_with(user_agent("queued"))
            .process()
            .unwrap();

        let start = Instant::now();
        drop(pipeline);
        drop(element);
        let took = start.elapsed();

        assert!(took < DROP_DURING_A_LONG_PAUSE_LIMIT, "{took:?}");
        assert_eq!(
            capture.batches().len(),
            1,
            "a message was sent while paused"
        );
    }
}
