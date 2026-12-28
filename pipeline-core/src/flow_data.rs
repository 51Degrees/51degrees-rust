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

//! Flow data: the unit of work that flows through a pipeline.
//!
//! A flow data holds the [`Evidence`] for one request, with any values its
//! elements add, the element data produced as it is processed, and any errors
//! and warnings recorded along the way. It keeps an [`Arc`] back-reference to
//! the pipeline that created it, so it can be processed by simply calling
//! [`FlowData::process`]. See the
//! [conceptual overview](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/conceptual-overview.md#flow-data).
//!
//! A flow data belongs to exactly one pipeline and is created by it
//! ([`crate::Pipeline::create_flow_data`]). It is used by one thread at a
//! time, as the
//! [thread-safety specification](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/features/thread-safety.md#flow-data)
//! says, so it takes no lock. It may move from one thread to another, but it
//! is not safe to use from several threads at once, and a caller that needs
//! to is responsible for any locking.
//!
//! A parallel group gives each of its elements a flow data of its own, which
//! reads the evidence, element data, errors and warnings from before the group
//! through a shared view and keeps the element data, errors and warnings the
//! element adds. The pipeline moves what each element added back into the
//! original flow data once every element has finished.
//!
//! The elements of a group read the element data from before the group from
//! several threads at once, and nothing in the view takes a lock. So
//! [`FlowData::get`], [`FlowData::get_str`] and the other reads that need no
//! `unsafe` give an element of the group that data only when its type is
//! `Sync`, as [`ElementData::as_sync`] shows. An element reads the rest only
//! with [`FlowData::get_unchecked`] or [`FlowData::get_str_unchecked`], which
//! are `unsafe`, because it is responsible for the thread safety of those
//! reads, as the
//! [parallel processing specification](https://github.com/51Degrees/specifications/blob/0dbb50966a22658724e32f407fc95c5ff4776a99/pipeline-specification/advanced-features/parallel-processing.md#L44-L47)
//! says.
//!
//! An element of a group must not add evidence, because the others read the
//! evidence at the same time, and evidence one adds all the same stays in its
//! own flow data, which is dropped when the group finishes.

use std::collections::hash_map::Entry;
use std::collections::HashMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use ahash::RandomState;

use crate::ci_map::ci_get;
use crate::element_data::ElementData;
use crate::error::{Error, FlowError, NoValueError, Result};
use crate::evidence::{DataKey, Evidence, EvidenceKeyFilter};
use crate::flow_element::FlowElement;
use crate::pipeline::Pipeline;
use crate::pool;
use crate::typed_key::TypedKey;
use crate::value::PropertyValue;
use crate::warning::FlowWarning;

/// The data that is processed by a pipeline.
///
/// Construct one via [`crate::Pipeline::create_flow_data`], add evidence when
/// creating it, call [`FlowData::process`], then read results with
/// [`FlowData::get`] (typed), [`FlowData::get_str`] (by key) or
/// [`FlowData::get_from_element`] (by element).
///
/// A flow data is not safe to use from several threads at once, even once it
/// has been processed, because element data that reads an on-premise
/// engine's results writes into them when it is read. It may move from one
/// thread to another, as an asynchronous task does. A caller that needs to
/// use one from several threads at once is responsible for any locking, for
/// example by wrapping its calls in a lock of its own. Work handed to another
/// thread takes the values it needs, read from the flow data first, rather
/// than the flow data.
pub struct FlowData {
    source: Source,
    evidence: Evidence,
    /// The evidence as it was when processing started, copied the first
    /// time a value is added after that. `None` while nothing has been, when
    /// `evidence` is still the evidence supplied.
    supplied: Option<Evidence>,
    data: DataMap,
    /// The keys of `data` in the order their element data was added.
    order: Vec<String>,
    errors: Vec<FlowError>,
    warnings: Vec<FlowWarning>,
    processed: bool,
    /// Set when processing has finished, after which nothing is added.
    finished: bool,
    /// Which element data may be written now. See [`FlowData::get_or_add`].
    writing: Writing,
}

/// Which element data in a flow data may be written.
#[derive(Clone, Copy)]
enum Writing {
    /// Processing has not started, so the caller may write what it added.
    Caller,
    /// The element at `index` in the pipeline is processing. It may write the
    /// element data under its own data key, which another element may have
    /// added first, and what it added itself, being the keys of `order` from
    /// `first_added` on.
    Element { index: usize, first_added: usize },
    /// No element is processing, so no element data may be written.
    Nothing,
}

/// Where a flow data finds its pipeline.
enum Source {
    /// The pipeline that created the flow data.
    Pipeline(Arc<Pipeline>),
    /// For an element in a parallel group, what the group's flow data held
    /// before the group, read but never changed. The pipeline, evidence,
    /// errors and warnings are read from here in place of the flow data's own.
    Group(Arc<BeforeGroup>),
}

/// The pipeline, evidence, element data, errors and warnings of a flow data
/// before a parallel group runs, shared by every element in the group. Holding
/// the pipeline here means an element of the group does not write the
/// pipeline's reference count, which every thread processing with it shares.
///
/// The elements of a group read it from several threads at once and never
/// write it. Each element data is held as a [`SharedData`], which gives it to
/// code that needs no `unsafe` only when its type is `Sync`, so the view is
/// `Sync` through its parts and takes no lock.
pub(crate) struct BeforeGroup {
    pipeline: Arc<Pipeline>,
    evidence: Evidence,
    supplied: Option<Evidence>,
    data: HashMap<String, SharedData, RandomState>,
    order: Vec<String>,
    errors: Vec<FlowError>,
    warnings: Vec<FlowWarning>,
}

use shared::SharedData;

/// Element data from before a parallel group, which the elements of the
/// group read from several threads at once. The fields are private to this
/// module, so the rest of the crate reaches the data only through the
/// methods that keep the `Sync` promise.
mod shared {
    use std::any::{Any, TypeId};

    use crate::element_data::ElementData;

    /// Element data from before a parallel group, with whether its type is
    /// `Sync`.
    pub(crate) struct SharedData {
        data: Box<dyn ElementData>,
        /// Whether the type of `data` is `Sync`, as
        /// [`ElementData::as_sync`] showed when the group began.
        sync: bool,
    }

    // Safety: the elements of a parallel group read a `SharedData` from
    // several threads at once. A shared reference reaches `data` only through
    // `sync`, which gives it only when `sync` is set, and through
    // `unchecked`, which is `unsafe` and whose caller is responsible for the
    // thread safety of its reads. `new` sets `sync` only when `as_sync` gave
    // data of the same type as `data`, which compiles only for a `Sync` type.
    // Both types are found through `Any`, which runs none of the element
    // data's own code, so data that is not `Sync` cannot pass for data that
    // is.
    unsafe impl Sync for SharedData {}

    impl SharedData {
        /// Hold `data`, asking it whether its type is `Sync` on the thread
        /// that owns it, before the group's threads can reach it.
        pub(crate) fn new(data: Box<dyn ElementData>) -> Self {
            let sync = data
                .as_sync()
                .is_some_and(|sync| type_of(sync) == type_of(data.as_ref()));
            SharedData { data, sync }
        }

        /// The element data, when its type is `Sync`.
        pub(crate) fn sync(&self) -> Option<&dyn ElementData> {
            self.sync.then_some(self.data.as_ref())
        }

        /// The element data, whatever its type.
        ///
        /// # Safety
        ///
        /// When the type of the data is not `Sync`, the caller is
        /// responsible for the thread safety of its reads, as
        /// [`crate::FlowData::get_str_unchecked`] says.
        pub(crate) unsafe fn unchecked(&self) -> &dyn ElementData {
            self.data.as_ref()
        }

        /// The element data, once every element of the group has finished.
        pub(crate) fn into_inner(self) -> Box<dyn ElementData> {
            self.data
        }
    }

    /// The type of `data`, found through `Any`, so none of the element data's
    /// own code runs.
    fn type_of(data: &dyn ElementData) -> TypeId {
        let any: &dyn Any = data;
        any.type_id()
    }
}

/// What one element of a parallel group added to its flow data.
pub(crate) struct GroupMemberAdded {
    /// The element data it added, keyed by lowercased data key.
    pub(crate) data: DataMap,
    /// The keys of `data` in the order the element added them.
    pub(crate) order: Vec<String>,
    /// The errors it recorded.
    pub(crate) errors: Vec<FlowError>,
    /// The warnings it recorded.
    pub(crate) warnings: Vec<FlowWarning>,
}

impl FlowData {
    /// Create a new flow data for the given pipeline and evidence.
    ///
    /// This is called by [`crate::Pipeline::create_flow_data`]; application code
    /// uses that method (or its builder) rather than calling this directly.
    pub(crate) fn new(pipeline: Arc<Pipeline>, evidence: Evidence) -> Self {
        FlowData {
            source: Source::Pipeline(pipeline),
            evidence,
            supplied: None,
            data: HashMap::default(),
            order: Vec::new(),
            errors: Vec::new(),
            warnings: Vec::new(),
            processed: false,
            finished: false,
            writing: Writing::Caller,
        }
    }

    /// The pipeline that created this flow data.
    pub fn pipeline(&self) -> &Arc<Pipeline> {
        match &self.source {
            Source::Pipeline(pipeline) => pipeline,
            Source::Group(before) => &before.pipeline,
        }
    }

    /// The evidence supplied to this flow data, with the values its elements
    /// have added with [`FlowData::add_evidence`].
    ///
    /// An element in a parallel group sees the evidence from before the
    /// group.
    pub fn evidence(&self) -> &Evidence {
        match self.before_group() {
            Some(before) => &before.evidence,
            None => &self.evidence,
        }
    }

    /// The evidence as it was when processing started, without the values
    /// elements added or replaced while processing, or the caller added
    /// after it. Before processing it is [`FlowData::evidence`].
    ///
    /// Read this for anything that must depend on the request alone, such
    /// as the ETag a web integration works out, because an element such as
    /// the Sequence element adds a new value on every request.
    pub fn supplied_evidence(&self) -> &Evidence {
        let (supplied, evidence) = match self.before_group() {
            Some(before) => (&before.supplied, &before.evidence),
            None => (&self.supplied, &self.evidence),
        };
        supplied.as_ref().unwrap_or(evidence)
    }

    /// Add an evidence value, so the elements that run after this one and the
    /// caller read it from [`FlowData::evidence`], as .NET's `AddEvidence`
    /// does. A key already present, ignoring case, keeps its first spelling
    /// and place and takes the new value, and a new key goes last.
    ///
    /// An element in a parallel group must not add evidence, because the
    /// other elements of the group read the evidence at the same time, as the
    /// [thread-safety specification](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/features/thread-safety.md#evidence)
    /// says. That is the element's responsibility, and nothing checks it. An
    /// element that adds evidence runs on its own, before the elements that
    /// read the value. Evidence an element of a group adds all the same goes
    /// into its own flow data, which is dropped when the group finishes, so
    /// no other element sees it.
    ///
    /// Evidence added once processing has started is left out of
    /// [`FlowData::supplied_evidence`], so the first such value copies the
    /// evidence held before it.
    ///
    /// The key is logged at debug level. The value is not, because evidence
    /// can carry credentials.
    ///
    /// # Panics
    ///
    /// When the flow data has finished processing, because a flow data is
    /// then read only, as the
    /// [thread-safety specification](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/features/thread-safety.md#flow-data)
    /// requires.
    pub fn add_evidence(&mut self, key: impl AsRef<str>, value: impl Into<String>) {
        let key = key.as_ref();
        if self.finished {
            panic!(
                "Evidence cannot be added to a flow data that has finished \
                 processing. Add '{key}' before processing."
            );
        }
        if matches!(self.source, Source::Group(_)) {
            // Kept in this element's own view, which is dropped when the
            // group finishes. The group adds nothing on its behalf.
            self.evidence.insert(key, value.into());
            return;
        }
        log::debug!("Evidence '{key}' was added to a flow data.");
        if self.processed && self.supplied.is_none() {
            self.supplied = Some(self.evidence.clone());
        }
        self.evidence.insert(key, value.into());
    }

    /// The errors recorded during processing. Empty if processing has not run
    /// or completed without error.
    ///
    /// An element in a parallel group sees the errors recorded before the
    /// group. Errors from the group, including those its elements record
    /// with [`FlowData::add_error`], are recorded once every element in it
    /// has finished, in the order the elements were given.
    pub fn errors(&self) -> &[FlowError] {
        match self.before_group() {
            Some(before) => &before.errors,
            None => &self.errors,
        }
    }

    /// The warnings recorded during processing, in the order they were added.
    /// Empty when there are none.
    ///
    /// An element in a parallel group sees the warnings recorded before the
    /// group. The group's own are added once every element in it has
    /// finished, in the order the elements were given.
    pub fn warnings(&self) -> &[FlowWarning] {
        match self.before_group() {
            Some(before) => &before.warnings,
            None => &self.warnings,
        }
    }

    /// True once [`FlowData::process`] has been called.
    pub fn is_processed(&self) -> bool {
        self.processed
    }

    /// Process this flow data using its pipeline.
    ///
    /// Each element is run in order, and the elements of a parallel group at
    /// the same time. Whether errors propagate or are recorded
    /// is governed by the pipeline's `suppress_process_exceptions` flag (see
    /// [`crate::Pipeline::is_suppress_process_exceptions`] for the exact
    /// behavior).
    ///
    /// A flow data is processed once, as the
    /// [automated testing specification](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/automated-testing.md#test-cases)
    /// requires. A second call runs no element and returns
    /// [`Error::PipelineConfiguration`], so create a new flow data for each
    /// set of evidence.
    ///
    /// Once this returns, whether or not processing failed, the flow data has
    /// finished processing and is read only, as the
    /// [thread-safety specification](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/features/thread-safety.md#flow-data)
    /// requires. [`FlowData::add_evidence`], [`FlowData::add_error`] and
    /// [`FlowData::add_warning`] then panic, and [`FlowData::get_or_add`]
    /// returns an error for data under a new key.
    pub fn process(&mut self) -> Result<()> {
        if self.processed {
            return Err(Error::configuration(
                "This flow data has already been processed. A flow data is \
                 processed once, so create a new one for each set of evidence.",
            ));
        }
        self.processed = true;
        // Clone the Arc so we do not hold an immutable borrow of `self` (via
        // `self.pipeline()`) while `process` needs `&mut self`.
        let pipeline = Arc::clone(self.pipeline());
        let result = pipeline.process(self);
        self.finished = true;
        result
    }

    /// Record an error against this flow data, and log it at error level when
    /// `should_log` is set.
    ///
    /// The pipeline records each error an element returns, logging it unless
    /// errors are suppressed. An element that carries on past a failure
    /// records it here instead, using [`FlowError::with_should_throw`] with
    /// `false` when processing should not fail because of it.
    ///
    /// # Panics
    ///
    /// When the flow data has finished processing, because it is then read
    /// only.
    pub fn add_error(&mut self, error: FlowError, should_log: bool) {
        if self.finished {
            panic!(
                "An error cannot be added to a flow data that has finished \
                 processing: {}",
                self.written_error(&error.source)
            );
        }
        if should_log {
            log::error!(
                "An error occurred in element '{}': {}",
                error.element_data_key,
                self.written_error(&error.source)
            );
        }
        self.errors.push(error);
    }

    /// A copy of the error of any element, of the same kind, with each text it
    /// holds as [`FlowData::error_log_text`] gives it. Its display is what the
    /// pipeline logs, and its [`Error::message`] is what the JSON builder
    /// writes. A number, a reason and the data key each error of an aggregate
    /// is recorded under are copied as they are.
    pub fn written_error(&self, error: &Error) -> Error {
        error.with_texts(&|text| self.error_log_text(&text))
    }

    /// A text about the request, such as a warning, as the elements of the
    /// pipeline let it be written. For an error, use
    /// [`FlowData::written_error`]. See [`FlowElement::error_log_text`].
    pub fn error_log_text(&self, error: &impl std::fmt::Display) -> String {
        self.pipeline()
            .flow_elements()
            .iter()
            .fold(error.to_string(), |text, element| {
                catch_unwind(AssertUnwindSafe(|| {
                    element.error_log_text(text.clone(), self)
                }))
                .unwrap_or(text)
            })
    }

    /// Record a message for the caller about something that was wrong with the
    /// request but did not stop it being served, and log it at warning level.
    ///
    /// Use this rather than [`FlowData::add_error`] for a problem that should
    /// not fail the request, such as an evidence value an element could not
    /// use. `element` is the element the warning relates to, if any, and the
    /// log record names its type.
    ///
    /// # Panics
    ///
    /// When the flow data has finished processing, because it is then read
    /// only.
    pub fn add_warning(&mut self, message: impl Into<String>, element: Option<&dyn FlowElement>) {
        let message = message.into();
        if self.finished {
            panic!(
                "A warning cannot be added to a flow data that has finished \
                 processing: {}",
                self.error_log_text(&message)
            );
        }
        match element {
            Some(element) => {
                log::warn!(
                    "{} (from {})",
                    self.error_log_text(&message),
                    short_type_name(element.type_name())
                )
            }
            None => log::warn!("{}", self.error_log_text(&message)),
        }
        let element_data_key = element.map(|element| element.data_key().to_owned());
        self.warnings
            .push(FlowWarning::new(message, element_data_key));
    }

    /// Add the warnings one element of a parallel group recorded, which
    /// [`FlowData::add_warning`] logged as they were recorded.
    pub(crate) fn add_group_member_warnings(&mut self, warnings: Vec<FlowWarning>) {
        self.warnings.extend(warnings);
    }

    /// Move the evidence, element data, errors and warnings into the view
    /// every element of a parallel group shares. [`FlowData::end_group`] puts
    /// them back.
    pub(crate) fn begin_group(&mut self) -> Arc<BeforeGroup> {
        let evidence = self.evidence.empty_with_same_hasher();
        let empty = DataMap::with_hasher(self.data.hasher().clone());
        let data = std::mem::replace(&mut self.data, empty);
        let mut shared = HashMap::with_hasher(data.hasher().clone());
        shared.extend(
            data.into_iter()
                .map(|(key, element_data)| (key, SharedData::new(element_data))),
        );
        Arc::new(BeforeGroup {
            pipeline: Arc::clone(self.pipeline()),
            evidence: std::mem::replace(&mut self.evidence, evidence),
            supplied: self.supplied.take(),
            data: shared,
            order: std::mem::take(&mut self.order),
            errors: std::mem::take(&mut self.errors),
            warnings: std::mem::take(&mut self.warnings),
        })
    }

    /// A flow data for one element of a parallel group, reading what the
    /// group's flow data held before the group. It counts as processed, so
    /// the element cannot process it again. Its maps copy the hasher of the
    /// group's, because seeding a new hasher writes a counter every thread
    /// shares.
    pub(crate) fn group_member(before: &Arc<BeforeGroup>) -> Self {
        FlowData {
            source: Source::Group(Arc::clone(before)),
            evidence: before.evidence.empty_with_same_hasher(),
            supplied: None,
            data: DataMap::with_hasher(before.data.hasher().clone()),
            order: Vec::new(),
            errors: Vec::new(),
            warnings: Vec::new(),
            processed: true,
            finished: false,
            writing: Writing::Nothing,
        }
    }

    /// What a group member's element added. Dropping the member releases its
    /// share of the view.
    pub(crate) fn into_added(mut self) -> GroupMemberAdded {
        GroupMemberAdded {
            data: std::mem::take(&mut self.data),
            order: std::mem::take(&mut self.order),
            errors: std::mem::take(&mut self.errors),
            warnings: std::mem::take(&mut self.warnings),
        }
    }

    /// Put back what [`FlowData::begin_group`] took.
    ///
    /// # Panics
    ///
    /// When an element of the group kept the flow data it was given after
    /// processing, for example by swapping it for another, because the view
    /// cannot then be taken back.
    pub(crate) fn end_group(&mut self, before: Arc<BeforeGroup>) {
        let before = Arc::into_inner(before).expect(
            "an element of a parallel group kept the flow data it was given \
             after processing",
        );
        self.evidence = before.evidence;
        self.supplied = before.supplied;
        self.data = DataMap::with_hasher(before.data.hasher().clone());
        self.data.extend(
            before
                .data
                .into_iter()
                .map(|(key, shared)| (key, shared.into_inner())),
        );
        self.order = before.order;
        self.errors = before.errors;
        self.warnings = before.warnings;
    }

    /// Add the element data one element of a parallel group added, in the
    /// order it added it. Data under a key this flow data already holds is
    /// left as it is, and its key is returned so the pipeline can record an
    /// error.
    pub(crate) fn add_group_member_data(
        &mut self,
        mut added: DataMap,
        order: Vec<String>,
    ) -> Vec<String> {
        let mut refused = Vec::new();
        for key in order {
            let Some(value) = added.remove(&key) else {
                continue;
            };
            match self.data.entry(key) {
                Entry::Occupied(entry) => refused.push(entry.key().clone()),
                Entry::Vacant(entry) => {
                    self.order.push(entry.key().clone());
                    entry.insert(value);
                }
            }
        }
        refused
    }

    /// Get the element data stored under the given string data key, if any.
    ///
    /// This is mechanism 1 of the
    /// [access-to-results specification](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/features/access-to-results.md#accessing-results)
    /// (get element data by string key). The key is matched
    /// case-insensitively. The data is returned as a `&dyn ElementData` so the
    /// caller can use its dynamic property bag without knowing the concrete
    /// type.
    ///
    /// In an element of a parallel group, element data added before the
    /// group is returned only when its type is `Sync`, as
    /// [`ElementData::as_sync`] shows, because the other elements of the
    /// group may read it at the same time. [`FlowData::get_str_unchecked`]
    /// returns the rest.
    pub fn get_str(&self, data_key: &str) -> Option<&dyn ElementData> {
        self.lookup(data_key)
    }

    /// Get the element data for a [`TypedKey`], downcast to its concrete type.
    ///
    /// This is mechanism 2 of the
    /// [access-to-results specification](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/features/access-to-results.md#accessing-results)
    /// (get element data by type). The compile-time type travels in the typed
    /// key, and the value is recovered with an [`std::any::Any`] downcast, so no
    /// reflection is used. Returns `None` if there is no data under the key, or
    /// the stored data is not of type `T`.
    ///
    /// In an element of a parallel group, element data added before the
    /// group is returned only when its type is `Sync`, as
    /// [`ElementData::as_sync`] shows, because the other elements of the
    /// group may read it at the same time. [`FlowData::get_unchecked`]
    /// returns the rest.
    pub fn get<T: ElementData>(&self, key: TypedKey<T>) -> Option<&T> {
        self.lookup(key.name())
            .and_then(|data| data.as_any().downcast_ref::<T>())
    }

    /// [`FlowData::get`], which in an element of a parallel group also
    /// returns element data added before the group whose type is not `Sync`.
    ///
    /// Outside a parallel group, and for data the element added itself, this
    /// returns what [`FlowData::get`] returns.
    ///
    /// # Safety
    ///
    /// The
    /// [parallel processing specification](https://github.com/51Degrees/specifications/blob/0dbb50966a22658724e32f407fc95c5ff4776a99/pipeline-specification/advanced-features/parallel-processing.md#L44-L47)
    /// says: "A member that reads Element Data that reads from a results
    /// instance is responsible for the thread safety of those reads, because
    /// other members may read the same results at the same time." The same
    /// holds for any element data whose type is not `Sync`.
    ///
    /// So when the data was added before the parallel group of the element
    /// calling this, and its type is not `Sync`, the caller must make sure
    /// that no other element of the group reads it while the returned
    /// reference is in use, for example by holding a lock that every element
    /// of the group that reads it shares. Cloud and on-premise Device
    /// Detection and IP Intelligence data are not `Sync`, because their
    /// types can read from a results instance. Element data that reads from
    /// a results instance writes into the results each time a value is
    /// read, so two reads at once are a data race.
    pub unsafe fn get_unchecked<T: ElementData>(&self, key: TypedKey<T>) -> Option<&T> {
        // SAFETY: the caller keeps the promise this method's safety section
        // asks for.
        unsafe { self.lookup_unchecked(key.name()) }
            .and_then(|data| data.as_any().downcast_ref::<T>())
    }

    /// [`FlowData::get_str`], which in an element of a parallel group also
    /// returns element data added before the group whose type is not `Sync`.
    ///
    /// Outside a parallel group, and for data the element added itself, this
    /// returns what [`FlowData::get_str`] returns. A call outside an `unsafe`
    /// block does not compile:
    ///
    /// ```compile_fail,E0133
    /// use fiftyone_pipeline_core::FlowData;
    ///
    /// fn has_device_data(data: &FlowData) -> bool {
    ///     data.get_str_unchecked("device").is_some()
    /// }
    /// ```
    ///
    /// # Safety
    ///
    /// The
    /// [parallel processing specification](https://github.com/51Degrees/specifications/blob/0dbb50966a22658724e32f407fc95c5ff4776a99/pipeline-specification/advanced-features/parallel-processing.md#L44-L47)
    /// says: "A member that reads Element Data that reads from a results
    /// instance is responsible for the thread safety of those reads, because
    /// other members may read the same results at the same time." The same
    /// holds for any element data whose type is not `Sync`.
    ///
    /// So when the data was added before the parallel group of the element
    /// calling this, and its type is not `Sync`, the caller must make sure
    /// that no other element of the group reads it while the returned
    /// reference is in use, for example by holding a lock that every element
    /// of the group that reads it shares. Cloud and on-premise Device
    /// Detection and IP Intelligence data are not `Sync`, because their
    /// types can read from a results instance. Element data that reads from
    /// a results instance writes into the results each time a value is
    /// read, so two reads at once are a data race.
    pub unsafe fn get_str_unchecked(&self, data_key: &str) -> Option<&dyn ElementData> {
        // SAFETY: the caller keeps the promise this method's safety section
        // asks for.
        unsafe { self.lookup_unchecked(data_key) }
    }

    /// Get the element data the given element added, found under its
    /// [`FlowElement::data_key`].
    ///
    /// This is mechanism 3 of the
    /// [access-to-results specification](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/features/access-to-results.md#accessing-results)
    /// (get element data by supplying an element instance). The key is
    /// matched case-insensitively, as for [`FlowData::get_str`], and the
    /// concrete type is recovered with [`ElementData::as_any`]. Returns
    /// `None` if there is no data under the element's key. In an element of
    /// a parallel group it returns element data added before the group only
    /// when its type is `Sync`, as [`FlowData::get_str`] does.
    pub fn get_from_element(&self, element: &dyn FlowElement) -> Option<&dyn ElementData> {
        self.lookup(element.data_key())
    }

    /// Get the element data for a [`TypedKey`], or insert it using `create` if
    /// it is not already present.
    ///
    /// Elements call this from `process` to add their data exactly once. If
    /// data already exists under the key but is not of type `T`, this returns a
    /// configuration error rather than overwriting it.
    ///
    /// An element in a parallel group can read the data added before the
    /// group but not change it, so for a key added before the group this
    /// returns a configuration error.
    ///
    /// Element data is written only by the element that provides it, or the
    /// elements that share it, and only while they process, as the
    /// [thread-safety specification](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/features/thread-safety.md#element-data)
    /// requires. So for data already added, this returns a configuration
    /// error once the element that added it has finished, and while any
    /// other element processes. An element whose data key is that of data
    /// already added, such as a second engine sharing one instance, may write
    /// it while it processes. Data the caller adds before processing can be
    /// written until processing starts.
    pub fn get_or_add<T, F>(&mut self, key: TypedKey<T>, create: F) -> Result<&mut T>
    where
        T: ElementData,
        F: FnOnce() -> T,
    {
        self.get_or_insert(key, || Box::new(create()))
    }

    /// As [`FlowData::get_or_add`], with new data taken from those that flow
    /// data dropped earlier gave back, on any thread, or `T::default()` when
    /// there is none, so an element does not create its data for every
    /// request. Data taken this way starts with no values, as
    /// [`ElementData::reset`] left it.
    ///
    /// Only a type some element takes this way has a pool, which every thread
    /// shares and which keeps a bounded number. When a flow data is dropped,
    /// on any thread, each element data it holds that [`ElementData::reset`]
    /// clears goes back to the pool for its type. So keeping a reference to
    /// element data after its flow data is dropped is not supported. The
    /// borrow checker stops a reference outliving the flow data, and a clone
    /// made before then is a copy of its own.
    pub fn get_or_add_pooled<T>(&mut self, key: TypedKey<T>) -> Result<&mut T>
    where
        T: ElementData + Default,
    {
        self.get_or_insert(key, || {
            pool::take::<T>().unwrap_or_else(|| Box::new(T::default()))
        })
    }

    /// Get the element data under `key`, or insert what `create` gives, which
    /// is of type `T`.
    fn get_or_insert<T, F>(&mut self, key: TypedKey<T>, create: F) -> Result<&mut T>
    where
        T: ElementData,
        F: FnOnce() -> Box<dyn ElementData>,
    {
        let stored_key = key.name().to_lowercase();
        if let Some(before) = self.before_group() {
            if before.data.contains_key(&stored_key) {
                return Err(Error::configuration(format!(
                    "Element data under key '{}' was added before the parallel \
                     group, so an element in the group cannot change it.",
                    key.name()
                )));
            }
        }
        let writable = self.may_write(&stored_key);
        let boxed = match self.data.entry(stored_key) {
            Entry::Occupied(_) if !writable => {
                return Err(Error::configuration(format!(
                    "Element data under key '{}' cannot be written, because \
                     the element that writes it is not processing. Element \
                     data is read only once its element has finished.",
                    key.name()
                )));
            }
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(_) if self.finished => {
                return Err(Error::configuration(format!(
                    "Element data under key '{}' cannot be added to a flow \
                     data that has finished processing.",
                    key.name()
                )));
            }
            Entry::Vacant(entry) => {
                self.order.push(entry.key().clone());
                entry.insert(create())
            }
        };
        boxed.as_any_mut().downcast_mut::<T>().ok_or_else(|| {
            Error::configuration(format!(
                "Element data already present under key '{}' is not of the \
                 expected type.",
                key.name()
            ))
        })
    }

    /// Set the property `name` in the element data under `data_key` to
    /// `value`, for an element that shares that data, as
    /// [`FlowElement::shared_data_keys`](crate::FlowElement::shared_data_keys)
    /// declares, while it processes.
    ///
    /// Returns `Ok(false)` when no element data is under `data_key`, such as
    /// a pipeline with no element that provides it, or when that data takes
    /// no value set this way, so nothing was set.
    ///
    /// # Errors
    ///
    /// A configuration error when the data was added before a parallel
    /// group this element belongs to, or when the element now processing
    /// neither provides nor shares it, as [`FlowData::get_or_add`] refuses.
    pub fn set_value(
        &mut self,
        data_key: &str,
        name: &str,
        value: impl Into<PropertyValue>,
    ) -> Result<bool> {
        let stored_key = data_key.to_lowercase();
        if let Some(before) = self.before_group() {
            if before.data.contains_key(&stored_key) {
                return Err(Error::configuration(format!(
                    "Element data under key '{data_key}' was added before the parallel \
                     group, so an element in the group cannot change it."
                )));
            }
        }
        if !self.data.contains_key(&stored_key) {
            return Ok(false);
        }
        if !self.may_write(&stored_key) {
            return Err(Error::configuration(format!(
                "Element data under key '{data_key}' cannot be written, because the \
                 element now processing neither provides nor shares it."
            )));
        }
        Ok(self
            .data
            .get_mut(&stored_key)
            .is_some_and(|data| data.set_value(name, value.into())))
    }

    /// Whether the element data under `stored_key`, which is lowercased, may
    /// be written now.
    fn may_write(&self, stored_key: &str) -> bool {
        match self.writing {
            Writing::Caller => true,
            Writing::Nothing => false,
            Writing::Element { index, first_added } => {
                self.pipeline().stored_data_key(index) == stored_key
                    || self
                        .pipeline()
                        .stored_shared_keys(index)
                        .iter()
                        .any(|shared| shared == stored_key)
                    || self.order[first_added..]
                        .iter()
                        .any(|added| added == stored_key)
            }
        }
    }

    /// Open the element data of the element at `index` in the pipeline for
    /// writing while it processes, with whatever it adds.
    pub(crate) fn begin_element(&mut self, index: usize) {
        self.writing = Writing::Element {
            index,
            first_added: self.order.len(),
        };
    }

    /// Record that no element is processing, so no element data is written.
    pub(crate) fn end_element(&mut self) {
        self.writing = Writing::Nothing;
    }

    /// List the data keys present in this flow data, lowercased, in the order
    /// their element data was added. The JSON builder writes the element data
    /// in this order.
    ///
    /// The data a parallel group adds comes after the group, in the order its
    /// elements were given. An element in a group sees the keys added before
    /// the group, then its own.
    pub fn data_keys(&self) -> Vec<String> {
        self.before_group()
            .into_iter()
            .flat_map(|before| before.order.iter())
            .chain(self.order.iter())
            .cloned()
            .collect()
    }

    /// Get a property value, preferring element data and falling back to
    /// evidence.
    ///
    /// This realises the helper described in the
    /// [evidence specification](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/features/evidence.md#adding-evidence-values),
    /// for an element that gives a value to later elements in its element
    /// data rather than adding it with [`FlowData::add_evidence`], so later
    /// lookups read either source the same way.
    ///
    /// The search is: every element data that holds the property, as
    /// [`ElementData::has_property`] says, is asked for it by its full name,
    /// so data known to lack it is not asked and logs nothing. If exactly one
    /// element data has a value, it is returned. If more than one does, that is
    /// ambiguous and an error is returned, as the specification allows. If none
    /// do, the value is taken from evidence (as a [`PropertyValue::String`]).
    /// Returns `Err(NoValueError)` if nothing matches.
    ///
    /// In an element of a parallel group, element data added before the
    /// group is searched only when its type is `Sync`, as
    /// [`FlowData::get_str`] says.
    pub fn get_evidence_or_property(
        &self,
        name: &str,
    ) -> std::result::Result<PropertyValue, Error> {
        let mut found: Option<PropertyValue> = None;
        for boxed in self.all_data() {
            if !boxed.has_property(name) {
                continue;
            }
            if let Ok(value) = boxed.get(name) {
                if found.is_some() {
                    return Err(Error::configuration(format!(
                        "Multiple element data instances contain a property \
                         named '{name}'; the value is ambiguous."
                    )));
                }
                found = Some(value);
            }
        }
        if let Some(value) = found {
            return Ok(value);
        }
        if let Some(value) = self.evidence().get(name) {
            return Ok(PropertyValue::String(value.to_owned()));
        }
        Err(Error::NoValue(NoValueError::new(format!(
            "No element data property or evidence value found for '{name}'."
        ))))
    }

    /// A filter including the evidence keys usable by any element in this flow
    /// data's pipeline. Delegates to [`crate::Pipeline::evidence_key_filter`].
    pub fn evidence_key_filter(&self) -> &dyn EvidenceKeyFilter {
        self.pipeline().evidence_key_filter()
    }

    /// Build a deterministic [`DataKey`] from this flow data's evidence using
    /// the supplied filter. See [`Evidence::generate_key`].
    pub fn generate_key(&self, filter: &dyn EvidenceKeyFilter) -> DataKey {
        self.evidence().generate_key(filter)
    }

    /// Case-insensitive lookup of the element data for a data key, in this
    /// flow data and then in what it held before a parallel group, which is
    /// given only when its type is `Sync`.
    fn lookup(&self, data_key: &str) -> Option<&dyn ElementData> {
        if let Some(own) = ci_get(&self.data, data_key) {
            return Some(own.as_ref());
        }
        let shared = ci_get(&self.before_group()?.data, data_key)?;
        let sync = shared.sync();
        if sync.is_none() {
            report_not_sync(data_key);
        }
        sync
    }

    /// [`FlowData::lookup`], also giving what was held before a parallel
    /// group whose type is not `Sync`.
    ///
    /// # Safety
    ///
    /// As [`FlowData::get_str_unchecked`].
    unsafe fn lookup_unchecked(&self, data_key: &str) -> Option<&dyn ElementData> {
        if let Some(own) = ci_get(&self.data, data_key) {
            return Some(own.as_ref());
        }
        let shared = ci_get(&self.before_group()?.data, data_key)?;
        // SAFETY: the caller is responsible for the thread safety of its
        // reads, as this method's safety section says.
        Some(unsafe { shared.unchecked() })
    }

    /// Every element data, with what was held before a parallel group last,
    /// leaving out what was held before the group whose type is not `Sync`.
    fn all_data(&self) -> impl Iterator<Item = &dyn ElementData> {
        let before = self.before_group().into_iter().flat_map(|before| {
            before.data.iter().filter_map(|(key, shared)| {
                let sync = shared.sync();
                if sync.is_none() {
                    report_not_sync(key);
                }
                sync
            })
        });
        self.data.values().map(|boxed| boxed.as_ref()).chain(before)
    }

    /// For an element in a parallel group, what the group's flow data held
    /// before the group.
    fn before_group(&self) -> Option<&BeforeGroup> {
        match &self.source {
            Source::Pipeline(_) => None,
            Source::Group(before) => Some(before),
        }
    }
}

/// A flow data gives back to the pool each element data it holds that
/// [`ElementData::reset`] clears, as the
/// [resource cleanup specification](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/features/resource-cleanup.md#reusing-element-data)
/// recommends.
impl Drop for FlowData {
    fn drop(&mut self) {
        for (_, data) in self.data.drain() {
            pool::give(data);
        }
    }
}

/// Set once [`report_not_sync`] has logged.
static REPORTED_NOT_SYNC: AtomicBool = AtomicBool::new(false);

/// Log, once for the process, that an element of a parallel group asked for
/// element data from before the group whose type is not `Sync`, and was not
/// given it, so that an element that leaves the data out says why somewhere.
fn report_not_sync(data_key: &str) {
    if REPORTED_NOT_SYNC.swap(true, Ordering::Relaxed) {
        return;
    }
    log::warn!(
        "An element of a parallel group asked for the element data '{data_key}', \
         which was added before the group and is not safe to read from several \
         threads at once, so it was not given it. Add the element on its own, \
         after the group, or read the data with FlowData::get_unchecked or \
         FlowData::get_str_unchecked and keep those reads thread safe. This is \
         logged once."
    );
}

/// The last segment of a type's path, without generic arguments, as .NET's
/// type name gives it.
fn short_type_name(full: &str) -> &str {
    let path = full.split('<').next().unwrap_or(full);
    path.rsplit("::").next().unwrap_or(path)
}

/// Element data keyed by lowercased data key, matching the case-insensitive
/// access rule.
pub(crate) type DataMap = HashMap<String, Box<dyn ElementData>, RandomState>;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EvidenceKeyFilterWhitelist, FlowElement, PropertyMetaData};

    /// An element that does nothing.
    struct Idle(EvidenceKeyFilterWhitelist);

    impl FlowElement for Idle {
        fn process(&self, _data: &mut FlowData) -> Result<()> {
            Ok(())
        }
        fn data_key(&self) -> &str {
            "idle"
        }
        fn evidence_key_filter(&self) -> &dyn EvidenceKeyFilter {
            &self.0
        }
        fn properties(&self) -> &[PropertyMetaData] {
            &[]
        }
    }

    /// Implemented for every type, and a second time for every `Sync` type,
    /// so naming the item through it is ambiguous, and fails to compile,
    /// exactly when the type is `Sync`.
    trait AmbiguousIfSync<A> {
        fn check() {}
    }
    impl<T: ?Sized> AmbiguousIfSync<()> for T {}
    struct IsSync;
    impl<T: ?Sized + Sync> AmbiguousIfSync<IsSync> for T {}

    fn assert_sync<T: Sync + ?Sized>() {}

    /// The element data from before a group need not be `Sync`, so the view
    /// the group's threads share holds each one as a `SharedData`, which
    /// gives it to safe code only when its type is `Sync`. Holding the
    /// element data in the view directly makes the view not `Sync`, and the
    /// pipeline that hands it to the group's threads then fails to compile.
    #[test]
    fn the_view_a_group_shares_is_sync_only_through_shared_data() {
        <DataMap as AmbiguousIfSync<_>>::check();
        assert_sync::<SharedData>();
        assert_sync::<BeforeGroup>();
    }

    /// Element data that keeps a count in a `Cell`, so it is not `Sync`, as
    /// element data that reads a results instance is not.
    struct Counted(std::cell::Cell<usize>);

    impl ElementData for Counted {
        fn get(&self, _name: &str) -> std::result::Result<PropertyValue, NoValueError> {
            self.0.set(self.0.get() + 1);
            Ok(PropertyValue::Integer(self.0.get() as i64))
        }
        fn keys(&self) -> Vec<String> {
            vec!["reads".to_owned()]
        }
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
        fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
            self
        }
    }

    /// Element data that is not `Sync` and claims to be by returning data of
    /// another type that is.
    struct Pretends(Counted);

    static SOMETHING_SYNC: std::sync::LazyLock<crate::MapElementData> =
        std::sync::LazyLock::new(crate::MapElementData::new);

    impl ElementData for Pretends {
        fn get(&self, name: &str) -> std::result::Result<PropertyValue, NoValueError> {
            self.0.get(name)
        }
        fn keys(&self) -> Vec<String> {
            self.0.keys()
        }
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
        fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
            self
        }
        fn as_sync(&self) -> Option<&(dyn ElementData + Sync)> {
            Some(&*SOMETHING_SYNC)
        }
    }

    /// A flow data holding `Sync` data under "sync", data that is not under
    /// "counted", and data that pretends to be under "pretends".
    fn data_of_each_kind(pipeline: &Arc<Pipeline>) -> FlowData {
        let mut data = pipeline.create_flow_data();
        let mut values = crate::MapElementData::new();
        values.insert("Value", PropertyValue::String("before".to_owned()));
        let each: [(&str, Box<dyn ElementData>); 3] = [
            ("sync", Box::new(values)),
            ("counted", Box::new(Counted(std::cell::Cell::new(0)))),
            (
                "pretends",
                Box::new(Pretends(Counted(std::cell::Cell::new(0)))),
            ),
        ];
        for (key, element_data) in each {
            data.data.insert(key.to_owned(), element_data);
            data.order.push(key.to_owned());
        }
        data
    }

    fn idle_pipeline() -> Arc<Pipeline> {
        Pipeline::builder()
            .add_element(Arc::new(Idle(EvidenceKeyFilterWhitelist::default())))
            .build()
            .unwrap()
    }

    /// A member of a group reads `Sync` data from before the group by name
    /// and by type, and data that is not `Sync` only with the reads that are
    /// `unsafe`. Data that claims to be `Sync` by returning data of another
    /// type counts as not `Sync`. Every element data is put back unchanged
    /// when the group ends.
    #[test]
    fn a_member_reads_data_from_before_the_group_that_is_not_sync_only_unchecked() {
        let pipeline = idle_pipeline();
        let mut data = data_of_each_kind(&pipeline);
        let sync = TypedKey::<crate::MapElementData>::new("sync");
        let counted = TypedKey::<Counted>::new("counted");

        let before = data.begin_group();
        let member = FlowData::group_member(&before);
        assert_eq!(
            member.get_str("SYNC").unwrap().get("value").unwrap(),
            PropertyValue::String("before".to_owned())
        );
        assert_eq!(member.get(sync).unwrap().len(), 1);
        for key in ["counted", "pretends"] {
            assert!(member.get_str(key).is_none(), "{key}");
        }
        assert!(member.get(counted).is_none());
        assert!(member.get_evidence_or_property("reads").is_err());
        assert!(member.get_str("absent").is_none());
        // SAFETY: this test is the only reader of the data from before the
        // group, on one thread.
        unsafe {
            assert!(member.get_unchecked(sync).is_some());
            assert_eq!(
                member.get_unchecked(counted).unwrap().get("reads").unwrap(),
                PropertyValue::Integer(1)
            );
            assert!(member.get_str_unchecked("PRETENDS").is_some());
            assert!(member.get_str_unchecked("absent").is_none());
        }
        assert_eq!(member.data_keys(), ["sync", "counted", "pretends"]);

        drop(member);
        data.end_group(before);
        assert_eq!(data.get(sync).unwrap().len(), 1);
        assert_eq!(data.get(counted).unwrap().0.get(), 1);
        assert!(data.get_str("pretends").is_some());
        assert_eq!(
            data.get_evidence_or_property("reads")
                .unwrap_err()
                .to_string(),
            "pipeline configuration error: Multiple element data instances \
             contain a property named 'reads'; the value is ambiguous."
        );
    }

    /// Outside a group, and for its own data, a flow data gives the same
    /// data with or without `unsafe`, `Sync` or not.
    #[test]
    fn outside_a_group_the_unchecked_reads_give_what_the_others_give() {
        let pipeline = idle_pipeline();
        let data = data_of_each_kind(&pipeline);
        let counted = TypedKey::<Counted>::new("counted");
        for key in ["sync", "counted", "pretends"] {
            // SAFETY: no parallel group is running.
            let unchecked = unsafe { data.get_str_unchecked(key) };
            assert!(
                std::ptr::addr_eq(
                    unchecked.unwrap() as *const dyn ElementData,
                    data.get_str(key).unwrap() as *const dyn ElementData
                ),
                "{key}"
            );
        }
        // SAFETY: no parallel group is running.
        assert!(unsafe { data.get_unchecked(counted) }.is_some());
        assert!(data.get(counted).is_some());
    }

    /// The element data maps of a group's flow data and of each member copy
    /// the hasher of the map from before the group, so a key hashes the same
    /// through each, where a freshly seeded hasher hashes it differently.
    #[test]
    fn group_maps_copy_the_hasher_of_the_data_before_the_group() {
        const KEY: &str = "device";
        let pipeline = Pipeline::builder()
            .add_element(Arc::new(Idle(EvidenceKeyFilterWhitelist::default())))
            .build()
            .unwrap();
        let mut data = pipeline.create_flow_data();
        let hash = data.data.hasher().hash_one(KEY);
        assert_ne!(RandomState::new().hash_one(KEY), hash);

        let before = data.begin_group();
        let member = FlowData::group_member(&before);
        assert_eq!(before.data.hasher().hash_one(KEY), hash);
        assert_eq!(data.data.hasher().hash_one(KEY), hash);
        assert_eq!(member.data.hasher().hash_one(KEY), hash);

        drop(member);
        data.end_group(before);
    }

    /// The empty evidence a group's flow data and each member hold copies the
    /// hasher of the evidence from before the group, so a key hashes the same
    /// through each, where a freshly seeded hasher hashes it differently.
    #[test]
    fn group_evidence_copies_the_hasher_of_the_evidence_before_the_group() {
        const KEY: &str = "header.user-agent";
        let pipeline = Pipeline::builder()
            .add_element(Arc::new(Idle(EvidenceKeyFilterWhitelist::default())))
            .build()
            .unwrap();
        let mut data = pipeline.create_flow_data();
        let hash = data.evidence.hasher().hash_one(KEY);
        assert_ne!(RandomState::new().hash_one(KEY), hash);

        let before = data.begin_group();
        let member = FlowData::group_member(&before);
        assert_eq!(before.evidence.hasher().hash_one(KEY), hash);
        assert_eq!(data.evidence.hasher().hash_one(KEY), hash);
        assert_eq!(member.evidence.hasher().hash_one(KEY), hash);

        drop(member);
        data.end_group(before);
    }
}
