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

//! Evidence: the case-insensitive input to a flow data instance.
//!
//! This module implements the
//! [evidence specification](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/features/evidence.md).
//! The key points it enforces:
//!
//! - Keys are case-insensitive. Each is lowercased when it is added, so later
//!   lookups are exact and need no per-lookup case folding.
//! - Each key is also kept as it was first spelled, and entries keep the order
//!   they were first added in, for reading back with [`Evidence::entries()`].
//!   The usage sharing record writes them that way.
//! - Values are kept exactly as supplied (values are case-sensitive).
//! - Keys are usually `prefix.field`. [`EvidencePrefix`] models the known
//!   prefixes and their precedence: `query` > `header` > `cookie` > `server` >
//!   `fiftyone` > `location`, then any other prefix in alphabetical order.
//! - Once built, an [`Evidence`] cannot be changed by whoever holds it, so
//!   concurrent `&` reads are safe with no locking (see the
//!   [thread-safety specification](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/features/thread-safety.md#evidence)).
//!   A flow data's own evidence gains the values its elements add with
//!   [`crate::FlowData::add_evidence`], which needs the flow data mutably.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::Arc;

use ahash::RandomState;
use indexmap::map::Entry;
use indexmap::IndexMap;

use crate::ci_map::{ci_get, ci_lookup};
use crate::constants;

/// A known evidence prefix, in precedence order.
///
/// The prefix indicates where an evidence value came from. When the same value
/// is supplied under two prefixes (for example `header.user-agent` and
/// `query.user-agent`), the one whose prefix appears earlier in this list MUST
/// win. See the
/// [evidence specification](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/features/evidence.md).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EvidencePrefix {
    /// `query`. Set by the application, a query string or a POST body.
    Query,
    /// `header`. An HTTP header.
    Header,
    /// `cookie`. A cookie.
    Cookie,
    /// `server`. The server that received the request.
    Server,
    /// `fiftyone`. Used internally by 51Degrees.
    FiftyOne,
    /// `location`. Geo-location information.
    Location,
}

impl EvidencePrefix {
    /// The lowercase string spelling of this prefix, for example `"header"`.
    pub fn as_str(&self) -> &'static str {
        match self {
            EvidencePrefix::Query => constants::EVIDENCE_QUERY_PREFIX,
            EvidencePrefix::Header => constants::EVIDENCE_HTTP_HEADER_PREFIX,
            EvidencePrefix::Cookie => constants::EVIDENCE_COOKIE_PREFIX,
            EvidencePrefix::Server => constants::EVIDENCE_SERVER_PREFIX,
            EvidencePrefix::FiftyOne => constants::EVIDENCE_FIFTYONE_PREFIX,
            EvidencePrefix::Location => constants::EVIDENCE_LOCATION_PREFIX,
        }
    }

    /// The precedence rank of this prefix, lower meaning higher precedence.
    ///
    /// `query` is `0`, then `header`, `cookie`, `server`, `fiftyone` and
    /// `location` ascend in that order.
    pub fn precedence(&self) -> u32 {
        match self {
            EvidencePrefix::Query => 0,
            EvidencePrefix::Header => 1,
            EvidencePrefix::Cookie => 2,
            EvidencePrefix::Server => 3,
            EvidencePrefix::FiftyOne => 4,
            EvidencePrefix::Location => 5,
        }
    }

    /// Parse a known prefix from its lowercase string spelling. Returns `None`
    /// for any other (unknown) prefix.
    ///
    /// This is intentionally named `parse` (not `from_str`) and returns an
    /// [`Option`] rather than implementing [`std::str::FromStr`], because an
    /// unknown prefix is an ordinary, expected outcome (it just sorts
    /// alphabetically) rather than an error.
    pub fn parse(prefix: &str) -> Option<EvidencePrefix> {
        match prefix {
            constants::EVIDENCE_QUERY_PREFIX => Some(EvidencePrefix::Query),
            constants::EVIDENCE_HTTP_HEADER_PREFIX => Some(EvidencePrefix::Header),
            constants::EVIDENCE_COOKIE_PREFIX => Some(EvidencePrefix::Cookie),
            constants::EVIDENCE_SERVER_PREFIX => Some(EvidencePrefix::Server),
            constants::EVIDENCE_FIFTYONE_PREFIX => Some(EvidencePrefix::FiftyOne),
            constants::EVIDENCE_LOCATION_PREFIX => Some(EvidencePrefix::Location),
            _ => None,
        }
    }
}

/// Compute the precedence ordering of two evidence keys.
///
/// Known prefixes are ranked first by [`EvidencePrefix::precedence`]. A known
/// prefix always outranks an unknown one. Two unknown prefixes (and ties within
/// the same prefix) are ordered alphabetically by the full key, which is the
/// deterministic tie-break the specification requires so that conflicts resolve
/// the same way every time.
fn key_precedence(key: &str) -> (u32, &str) {
    // Split into prefix and the remainder. A key without a separator has no
    // recognized prefix, so it falls into the alphabetical bucket.
    let prefix = key
        .split_once(constants::EVIDENCE_SEPARATOR)
        .map(|(p, _)| p);
    match prefix.and_then(EvidencePrefix::parse) {
        // Known prefixes occupy ranks 0..=5.
        Some(p) => (p.precedence(), key),
        // Unknown prefixes are ranked after every known prefix, then ordered
        // alphabetically by the whole key.
        None => (u32::MAX, key),
    }
}

/// Order two evidence keys by precedence, then alphabetically.
///
/// This is the single ordering used by both conflict resolution and
/// [`Evidence::generate_key`], so caching, the web `ETag` and any other
/// consumer all agree on key order.
pub fn compare_keys(left: &str, right: &str) -> Ordering {
    let (lp, lk) = key_precedence(left);
    let (rp, rk) = key_precedence(right);
    lp.cmp(&rp).then_with(|| lk.cmp(rk))
}

/// The names of the credentials of the request.
const CREDENTIAL_NAMES: [&str; 2] = ["authorization", "proxy-authorization"];

/// The name of the address of the page before.
const REFERER_NAME: &str = "referer";

/// Whether `key` is `name`, as the whole key or after a `.`, without regard to
/// case.
fn is_key_or_ends_with(key: &str, name: &str) -> bool {
    let Some(start) = key.len().checked_sub(name.len()) else {
        return false;
    };
    let (rest, end) = key.as_bytes().split_at(start);
    end.eq_ignore_ascii_case(name.as_bytes())
        && (rest.is_empty() || rest.ends_with(constants::EVIDENCE_SEPARATOR.as_bytes()))
}

/// What the cloud request engine and usage sharing pass on of `value`, the
/// value of the evidence `key`, or `None` where they leave it out.
///
/// The credentials of the request are left out. The address of the page before
/// is passed on as the address of a page alone. Every other value is given
/// back as it is. Keys are compared without regard to case. See
/// [What is never shared](https://github.com/51Degrees/specifications/blob/4f84037bbbeaa2253681e3f3c0b913b42c244755/pipeline-specification/pipeline-elements/usage-sharing-element.md#what-is-never-shared).
///
/// ```
/// use fiftyone_pipeline_core::passed_on_value;
///
/// assert_eq!(passed_on_value("header.authorization", "Basic YQ=="), None);
/// assert_eq!(
///     passed_on_value("header.referer", "https://example.com/a?b=1"),
///     Some("https://example.com/a")
/// );
/// ```
pub fn passed_on_value<'a>(key: &str, value: &'a str) -> Option<&'a str> {
    if CREDENTIAL_NAMES
        .iter()
        .any(|name| is_key_or_ends_with(key, name))
    {
        return None;
    }
    if is_key_or_ends_with(key, REFERER_NAME) {
        return value.split(['?', '#']).next();
    }
    Some(value)
}

/// One stored value, with the key as first spelled when that differs from
/// the lowercase key the map holds it under.
#[derive(Debug, Clone)]
struct Stored {
    key_as_given: Option<Box<str>>,
    value: String,
}

/// Lowercase key to stored value, in the order each key was first added.
type EntryMap = IndexMap<String, Stored, RandomState>;

/// Add one entry. A key already present in any case keeps its first spelling
/// and position and takes the new value.
fn insert(entries: &mut EntryMap, key: &str, value: String) {
    match entries.entry(key.to_lowercase()) {
        Entry::Occupied(mut occupied) => occupied.get_mut().value = value,
        Entry::Vacant(vacant) => {
            let key_as_given = (vacant.key().as_str() != key).then(|| Box::<str>::from(key));
            vacant.insert(Stored {
                key_as_given,
                value,
            });
        }
    }
}

/// An immutable, case-insensitive store of evidence key-value pairs.
///
/// Build one with an [`EvidenceBuilder`] (via [`Evidence::builder`]). Keys are
/// lowercased on insertion for lookups, and each is also kept as first
/// spelled. Entries keep the order their keys were first added in. Values are
/// stored verbatim. Once built the store cannot be changed by whoever holds
/// it, so it is cheap to share by reference across threads during processing.
/// Only a flow data adds to its own evidence, through
/// [`crate::FlowData::add_evidence`].
///
/// A web integration also gives the whole web request, read with
/// [`Evidence::http_request`], which is not one of the text values.
#[derive(Debug, Clone, Default)]
pub struct Evidence {
    entries: EntryMap,
    /// The web request under [`constants::EVIDENCE_HTTP_REQUEST_KEY`].
    http_request: Option<Arc<Evidence>>,
    /// True where the filter this was built with did not know its keys yet.
    keys_unknown: bool,
}

impl Evidence {
    /// Start building an [`Evidence`] instance.
    pub fn builder() -> EvidenceBuilder {
        EvidenceBuilder::new()
    }

    /// An empty evidence using this one's hasher. Seeding a new hasher writes
    /// a counter every thread shares, so copying one is cheaper under load.
    pub(crate) fn empty_with_same_hasher(&self) -> Evidence {
        Evidence {
            entries: IndexMap::with_hasher(self.entries.hasher().clone()),
            http_request: None,
            keys_unknown: false,
        }
    }

    /// Add one entry as [`EvidenceBuilder::add`] does, for
    /// [`crate::FlowData::add_evidence`]. A key already present in any case
    /// keeps its first spelling and position and takes the new value.
    pub(crate) fn insert(&mut self, key: &str, value: String) {
        insert(&mut self.entries, key, value);
    }

    /// The hasher of the entries, so a test can check that a copy has it.
    #[cfg(test)]
    pub(crate) fn hasher(&self) -> &RandomState {
        self.entries.hasher()
    }

    /// Look up a value by key. The key is matched case-insensitively.
    pub fn get(&self, key: &str) -> Option<&str> {
        ci_lookup(key, |exact| self.entries.get(exact)).map(|stored| stored.value.as_str())
    }

    /// The web request a web integration gave under
    /// [`constants::EVIDENCE_HTTP_REQUEST_KEY`], whether or not any element
    /// accepts it, as an evidence of its own. It holds every header, cookie,
    /// query string and form parameter of the request, the client IP, the
    /// protocol and the request line, each under the key it has as evidence,
    /// for example `header.user-agent`. `None` when the evidence was not
    /// built from a web request.
    ///
    /// It is not a text value, so [`Evidence::get`], [`Evidence::iter`] and
    /// [`Evidence::generate_key`] do not see it, and no element ever receives
    /// it as an evidence value, whatever its filter names.
    pub fn http_request(&self) -> Option<&Evidence> {
        self.http_request.as_deref()
    }

    /// Whether the filter a web integration built this with knew the keys it
    /// accepts, as [`EvidenceKeyFilter::keys_known`] says. Where false, the
    /// evidence can lack values of the web request that an element accepts.
    /// True for evidence no web integration built.
    pub fn keys_known(&self) -> bool {
        !self.keys_unknown
    }

    /// True if the store contains the given key (matched case-insensitively).
    pub fn contains_key(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    /// The number of evidence entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// True if there is no evidence.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Iterate over the `(key, value)` pairs, in the order each key was first
    /// added. Keys are lowercase. Use [`Evidence::generate_key`] for the
    /// precedence order, and [`Evidence::entries()`] for the keys as spelled.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.entries
            .iter()
            .map(|(key, stored)| (key.as_str(), stored.value.as_str()))
    }

    /// Iterate over the entries in the order each key was first added, each
    /// giving its key as first spelled, its key in lowercase and its value.
    pub fn entries(&self) -> impl Iterator<Item = EvidenceEntry<'_>> {
        self.entries.iter().map(|(key, stored)| EvidenceEntry {
            key,
            key_as_given: stored.key_as_given.as_deref().unwrap_or(key),
            value: &stored.value,
        })
    }

    /// Build a deterministic [`DataKey`] from the evidence entries selected by
    /// the supplied filter.
    ///
    /// The selected entries are ordered by [`compare_keys`] (precedence then
    /// name), so the same evidence always produces an equal [`DataKey`]. This
    /// is what makes the key usable as a cache key and as the stable basis for
    /// the web `ETag`. See the
    /// [advertise-accepted-evidence specification](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/features/advertize-accepted-evidence.md#usage).
    pub fn generate_key(&self, filter: &dyn EvidenceKeyFilter) -> DataKey {
        let mut selected: Vec<(&str, &str)> = self
            .entries
            .iter()
            .filter(|(k, _)| filter.include(k))
            .map(|(k, stored)| (k.as_str(), stored.value.as_str()))
            .collect();
        // Order primarily by the filter's declared precedence, falling back to
        // the global key precedence so the result is fully deterministic even
        // when the filter assigns equal ranks.
        selected.sort_by(|(lk, _), (rk, _)| {
            let lo = filter.order(lk);
            let ro = filter.order(rk);
            lo.cmp(&ro).then_with(|| compare_keys(lk, rk))
        });
        DataKey {
            entries: selected
                .into_iter()
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .collect(),
        }
    }
}

/// Builder for an immutable [`Evidence`] instance.
///
/// Adding a key that already exists (after case folding) overwrites the earlier
/// value, because evidence keys are matched case-insensitively. The key keeps
/// its first spelling and its place in the order.
#[derive(Debug, Default)]
pub struct EvidenceBuilder {
    entries: EntryMap,
    http_request: Option<Arc<Evidence>>,
    keys_unknown: bool,
}

impl EvidenceBuilder {
    /// Create an empty builder.
    pub fn new() -> Self {
        EvidenceBuilder {
            entries: EntryMap::default(),
            http_request: None,
            keys_unknown: false,
        }
    }

    /// Add a single evidence entry. The key is lowercased for lookups and kept
    /// as spelled for [`Evidence::entries()`]. The value is kept verbatim.
    /// Returns `self` for chaining.
    pub fn add(mut self, key: impl AsRef<str>, value: impl Into<String>) -> Self {
        insert(&mut self.entries, key.as_ref(), value.into());
        self
    }

    /// Add several evidence entries from any iterator of key-value pairs.
    pub fn add_all<K, V, I>(mut self, entries: I) -> Self
    where
        K: AsRef<str>,
        V: Into<String>,
        I: IntoIterator<Item = (K, V)>,
    {
        for (key, value) in entries {
            insert(&mut self.entries, key.as_ref(), value.into());
        }
        self
    }

    /// Give the whole web request, read back with [`Evidence::http_request`].
    /// A web integration calls this on every request with each value of the
    /// request under the key it has as evidence. Returns `self` for chaining.
    pub fn http_request(mut self, request: Evidence) -> Self {
        self.http_request = Some(Arc::new(request));
        self
    }

    /// Say whether the filter the evidence is built with knows the keys it
    /// accepts, read back with [`Evidence::keys_known`]. True unless given.
    /// Returns `self` for chaining.
    pub fn keys_known(mut self, known: bool) -> Self {
        self.keys_unknown = !known;
        self
    }

    /// Consume the builder and produce the immutable [`Evidence`].
    pub fn build(self) -> Evidence {
        Evidence {
            entries: self.entries,
            http_request: self.http_request,
            keys_unknown: self.keys_unknown,
        }
    }
}

/// One evidence entry, as [`Evidence::entries()`] gives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EvidenceEntry<'a> {
    key: &'a str,
    key_as_given: &'a str,
    value: &'a str,
}

impl<'a> EvidenceEntry<'a> {
    /// The key in lowercase, as [`Evidence::iter`] gives it and as an
    /// [`EvidenceKeyFilter`] is asked about it.
    pub fn key(&self) -> &'a str {
        self.key
    }

    /// The key as it was spelled when first added.
    pub fn key_as_given(&self) -> &'a str {
        self.key_as_given
    }

    /// The value last added under the key.
    pub fn value(&self) -> &'a str {
        self.value
    }
}

/// A multi-field key built from selected evidence, for use as a cache key.
///
/// Two `DataKey`s are equal when they contain the same key-value entries in the
/// same order, so they implement [`Eq`] and [`Hash`]. The entries are stored in
/// the deterministic order produced by [`Evidence::generate_key`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DataKey {
    entries: Vec<(String, String)>,
}

impl DataKey {
    /// The ordered `(key, value)` entries that make up this key.
    pub fn entries(&self) -> &[(String, String)] {
        &self.entries
    }

    /// True if no evidence matched the filter that produced this key.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Decides which evidence keys an element or pipeline can make use of, and the
/// relative precedence of those keys.
///
/// Every flow element MUST advertise the evidence it accepts via one of these,
/// per the
/// [advertise-accepted-evidence specification](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/features/advertize-accepted-evidence.md).
/// The filter is also what derives a cache key (and the web `Vary` whitelist)
/// from a flow data's evidence.
pub trait EvidenceKeyFilter: Send + Sync {
    /// True if the given evidence key is accepted by this filter. The key is
    /// supplied lowercased.
    fn include(&self, key: &str) -> bool;

    /// The precedence order of the given key, where a lower number means higher
    /// precedence. Returns `None` if the key is not included.
    ///
    /// The default implementation returns `Some(0)` for any included key (all
    /// keys equal precedence) and `None` otherwise, which suits filters that do
    /// not care about ordering.
    fn order(&self, key: &str) -> Option<i32> {
        if self.include(key) {
            Some(0)
        } else {
            None
        }
    }

    /// The keys this filter names, lowercased, when it has a list of them,
    /// so a caller can advertise them or name the headers among them in a
    /// `Vary` header. `None` when the filter decides key by key and has no
    /// list. A filter that lists its keys may still accept further keys by
    /// pattern.
    fn named_keys(&self) -> Option<Vec<String>> {
        None
    }

    /// A number that grows each time the filter replaces the keys it accepts,
    /// as an on-premise engine's does when a data file is loaded. The default
    /// is always 0, which suits a filter whose keys stay the same.
    ///
    /// A consumer that keeps the filter's keys, such as the web `Vary` list,
    /// collects them again when this changes. A filter stores its new keys
    /// before it gives the new number. A filter that wraps another forwards
    /// this.
    fn keys_version(&self) -> u64 {
        0
    }

    /// Whether the filter knows the keys it accepts. The default is true. A
    /// filter that has yet to learn them, as a cloud request engine's does
    /// until the service has given its list, gives false. A web integration
    /// then marks the evidence it builds (see [`Evidence::keys_known`]).
    ///
    /// A filter that wraps another and accepts the same keys forwards this.
    /// One that leaves keys out does not, so that no element takes them from
    /// the web request.
    fn keys_known(&self) -> bool {
        true
    }

    /// The `header.` keys, lowercased, that a `Vary` header names beside
    /// those in [`EvidenceKeyFilter::named_keys`]. A filter gives here a
    /// header that can change its element's result and that a caller should
    /// not learn to send. The default is none.
    fn unlisted_vary_keys(&self) -> Vec<String> {
        Vec::new()
    }
}

/// An [`EvidenceKeyFilter`] that includes only the keys present in a fixed
/// inclusion list (a whitelist).
///
/// This is the common case described in the
/// [advertise-accepted-evidence specification](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/features/advertize-accepted-evidence.md#flow-elements):
/// an element returns the finite set of keys it understands. Keys are stored
/// lowercased so matching is case-insensitive. Each key may carry an explicit
/// precedence order; keys added without one default to `0`.
#[derive(Debug, Clone, Default)]
pub struct EvidenceKeyFilterWhitelist {
    inclusion: HashMap<String, i32, RandomState>,
}

impl EvidenceKeyFilterWhitelist {
    /// Create a whitelist from a list of keys, all at the same (default)
    /// precedence of `0`.
    pub fn new<I, S>(keys: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let inclusion = keys
            .into_iter()
            .map(|k| (k.as_ref().to_lowercase(), 0))
            .collect();
        EvidenceKeyFilterWhitelist { inclusion }
    }

    /// Create a whitelist from `(key, order)` pairs, where a lower order means
    /// higher precedence.
    pub fn with_orders<I, S>(keys: I) -> Self
    where
        I: IntoIterator<Item = (S, i32)>,
        S: AsRef<str>,
    {
        let inclusion = keys
            .into_iter()
            .map(|(k, order)| (k.as_ref().to_lowercase(), order))
            .collect();
        EvidenceKeyFilterWhitelist { inclusion }
    }

    /// The keys in the whitelist, with their precedence orders.
    pub fn whitelist(&self) -> impl Iterator<Item = (&str, i32)> {
        self.inclusion.iter().map(|(k, o)| (k.as_str(), *o))
    }
}

impl EvidenceKeyFilter for EvidenceKeyFilterWhitelist {
    fn include(&self, key: &str) -> bool {
        ci_get(&self.inclusion, key).is_some()
    }

    fn order(&self, key: &str) -> Option<i32> {
        ci_get(&self.inclusion, key).copied()
    }

    fn named_keys(&self) -> Option<Vec<String>> {
        Some(self.inclusion.keys().cloned().collect())
    }
}

/// An [`EvidenceKeyFilter`] that aggregates several child filters with a
/// logical OR.
///
/// A key is included if any child filter includes it. Its order is taken from
/// the first child that recognizes it. This is how a pipeline combines the
/// filters of all its elements into one pipeline-wide filter (used for the web
/// `Vary` whitelist).
#[derive(Default)]
pub struct EvidenceKeyFilterAggregator {
    filters: Vec<Box<dyn EvidenceKeyFilter>>,
}

impl EvidenceKeyFilterAggregator {
    /// Create an empty aggregator.
    pub fn new() -> Self {
        EvidenceKeyFilterAggregator {
            filters: Vec::new(),
        }
    }

    /// Add a child filter.
    pub fn add_filter(&mut self, filter: Box<dyn EvidenceKeyFilter>) {
        self.filters.push(filter);
    }
}

impl EvidenceKeyFilter for EvidenceKeyFilterAggregator {
    fn include(&self, key: &str) -> bool {
        self.filters.iter().any(|f| f.include(key))
    }

    fn order(&self, key: &str) -> Option<i32> {
        self.filters.iter().find_map(|f| f.order(key))
    }

    /// The union of the children's named keys, or `None` when any child has
    /// no list, because a union missing one child's keys would misname what
    /// the aggregate accepts.
    fn named_keys(&self) -> Option<Vec<String>> {
        let mut keys = Vec::new();
        for filter in &self.filters {
            keys.extend(filter.named_keys()?);
        }
        keys.sort();
        keys.dedup();
        Some(keys)
    }

    /// True when every child knows its keys.
    fn keys_known(&self) -> bool {
        self.filters.iter().all(|filter| filter.keys_known())
    }

    /// The sum of the children's numbers, which grows when any of them does.
    fn keys_version(&self) -> u64 {
        self.filters
            .iter()
            .fold(0, |sum, filter| sum.wrapping_add(filter.keys_version()))
    }

    /// The union of the children's keys.
    fn unlisted_vary_keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = self
            .filters
            .iter()
            .flat_map(|filter| filter.unlisted_vary_keys())
            .collect();
        keys.sort();
        keys.dedup();
        keys
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The credentials are left out, the address of the page before is passed
    /// on as the address of a page alone, and every other value is unchanged.
    #[test]
    fn the_value_passed_on_for_a_key() {
        const PAGE: &str = "https://example.com/a";
        for key in [
            "header.authorization",
            "Header.Authorization",
            "header.proxy-authorization",
            "HEADER.PROXY-AUTHORIZATION",
            "server.header.authorization",
        ] {
            assert_eq!(passed_on_value(key, "Basic YQ=="), None, "{key}");
        }
        for key in ["header.x-authorization", "header.authorization-x", ""] {
            assert_eq!(passed_on_value(key, "a?b"), Some("a?b"), "{key}");
        }
        for key in ["header.referer", "HEADER.Referer", "server.header.referer"] {
            for (rest, expected) in [
                ("", PAGE.to_owned()),
                ("?", PAGE.to_owned()),
                ("?q=1?r=2", PAGE.to_owned()),
            ] {
                assert_eq!(
                    passed_on_value(key, &format!("{PAGE}{rest}")),
                    Some(expected.as_str()),
                    "{key} {rest}"
                );
            }
            assert_eq!(passed_on_value(key, "?q=1"), Some(""), "{key}");
            assert_eq!(passed_on_value(key, ""), Some(""), "{key}");
        }
        assert_eq!(passed_on_value("header.x-referer", "a?b"), Some("a?b"));
    }

    /// The web request is read through its own accessor, never as one of the
    /// text values, so nothing that reads the text values sees it.
    #[test]
    fn the_web_request_is_not_a_text_value() {
        let request = Evidence::builder().add("header.X-Test", "a").build();
        let evidence = Evidence::builder()
            .add("header.user-agent", "b")
            .http_request(request)
            .build();
        let given = evidence.http_request().expect("the web request");
        assert_eq!(given.get("header.x-test"), Some("a"));
        assert_eq!(evidence.get(constants::EVIDENCE_HTTP_REQUEST_KEY), None);
        assert_eq!(evidence.len(), 1);
        assert!(evidence.clone().http_request().is_some());
        assert!(Evidence::default().http_request().is_none());
    }

    /// Evidence made for a parallel group copies the hasher of the evidence
    /// it was made from, so a key hashes the same through both, where a
    /// freshly seeded hasher hashes it differently.
    #[test]
    fn empty_with_same_hasher_copies_the_hasher() {
        const KEY: &str = "header.user-agent";
        let evidence = Evidence::builder().add(KEY, "A").build();
        let hash = evidence.entries.hasher().hash_one(KEY);
        assert_ne!(RandomState::new().hash_one(KEY), hash);

        let copy = evidence.empty_with_same_hasher();
        assert_eq!(copy.entries.hasher().hash_one(KEY), hash);
    }

    /// A key added in lowercase stores no second spelling, so evidence with
    /// lowercase keys holds one copy of each key.
    #[test]
    fn a_lowercase_key_stores_no_second_spelling() {
        let evidence = Evidence::builder()
            .add("header.user-agent", "A")
            .add("header.X-Test", "B")
            .build();
        let stored = |key: &str| evidence.entries.get(key).unwrap().key_as_given.as_deref();
        assert_eq!(stored("header.user-agent"), None);
        assert_eq!(stored("header.x-test"), Some("header.X-Test"));
    }
}
