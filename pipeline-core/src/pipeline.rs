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

//! The pipeline and its builder.
//!
//! A [`Pipeline`] groups an ordered list of flow elements into a single process.
//! It is immutable once built and shared via [`Arc`], so the same pipeline
//! serves many concurrent requests. See the
//! [conceptual overview](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/conceptual-overview.md#pipeline).
//!
//! Build one with [`PipelineBuilder`]: add elements in execution order, then
//! call [`PipelineBuilder::build`] to obtain an `Arc<Pipeline>`. Elements added
//! with [`PipelineBuilder::add_parallel_elements`] run at the same time, as the
//! [parallel processing specification](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/advanced-features/parallel-processing.md)
//! describes.

use std::any::Any;
use std::collections::HashSet;
use std::ops::Range;
use std::panic::{self, AssertUnwindSafe};
use std::sync::Arc;
use std::thread;

use crate::constants;
use crate::error::{Error, FlowError, Result};
use crate::evidence::{Evidence, EvidenceKeyFilter, EvidenceKeyFilterAggregator};
use crate::flow_data::{BeforeGroup, FlowData};
use crate::flow_element::FlowElement;
use crate::group_threads::Job;
use crate::property::PropertyMetaData;

/// An immutable, shareable container of ordered flow elements.
///
/// A pipeline runs its elements in the order they were added, for each flow
/// data it processes, and the elements of a parallel group at the same time.
/// It exposes a pipeline-wide evidence filter (the union of its elements'
/// filters) and the `suppress_process_exceptions` flag that controls error
/// handling.
pub struct Pipeline {
    /// The elements in the order they run, which `steps` indexes.
    elements: Vec<Arc<dyn FlowElement>>,
    /// The data key of each element in `elements`, lowercased as flow data
    /// stores it.
    stored_data_keys: Vec<String>,
    /// The data keys each element in `elements` shares with the element that
    /// provides them, lowercased, which it may write while it processes.
    stored_shared_keys: Vec<Vec<String>>,
    steps: Vec<Step>,
    /// The elements in the order [`Pipeline::flow_elements`] lists them.
    listed: Vec<Arc<dyn FlowElement>>,
    evidence_key_filter: EvidenceKeyFilterAggregator,
    suppress_process_exceptions: bool,
    concurrent: bool,
    /// Objects the pipeline keeps alive for as long as it lives, such as the
    /// data update service that refreshes an engine's data file.
    resources: Vec<Arc<dyn Any + Send + Sync>>,
}

impl Pipeline {
    /// Start building a pipeline.
    pub fn builder() -> PipelineBuilder {
        PipelineBuilder::new()
    }

    /// The flow elements in this pipeline. Elements added on their own come
    /// first, in the order they were added, then the elements of each
    /// parallel group in the order given to the group, as .NET's
    /// `Pipeline.FlowElements` and the
    /// [derived property element specification](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/pipeline-elements/derived-property-element.md)
    /// list them. So a position in this list does not say what ran before
    /// what. A group itself is not an element.
    pub fn flow_elements(&self) -> &[Arc<dyn FlowElement>] {
        &self.listed
    }

    /// Metadata for every property that the elements of this pipeline can
    /// populate, element by element in the order of
    /// [`Pipeline::flow_elements`], and within an element in the order it
    /// gives them.
    ///
    /// The list is read from the elements on each call, because an element
    /// such as a cloud aspect engine learns its properties after it is built
    /// (see [`FlowElement::properties_loaded`]). This answers the
    /// [properties specification](https://github.com/51Degrees/specifications/blob/706de1f0cb3edd560eb7fd7ef3bb19b93a4883dc/pipeline-specification/features/properties.md#property-metadata),
    /// which says it must be possible to get property metadata at the
    /// pipeline level for all properties of all its elements.
    pub fn properties(&self) -> Vec<PropertyMetaData> {
        self.listed
            .iter()
            .flat_map(|element| element.properties().iter().cloned())
            .collect()
    }

    /// Metadata for the property with the given name that the element with
    /// the given data key populates, if any. Both are matched ignoring case,
    /// as string keys are.
    pub fn property(&self, element_data_key: &str, name: &str) -> Option<PropertyMetaData> {
        self.listed
            .iter()
            .filter(|element| element.data_key().eq_ignore_ascii_case(element_data_key))
            .flat_map(|element| element.properties().iter())
            .find(|property| property.name.eq_ignore_ascii_case(name))
            .cloned()
    }

    /// A filter including the evidence keys usable by any element in this
    /// pipeline. This is the union (logical OR) of every element's filter and
    /// is used, for example, to build the web `Vary` whitelist.
    pub fn evidence_key_filter(&self) -> &dyn EvidenceKeyFilter {
        &self.evidence_key_filter
    }

    /// Whether the pipeline suppresses processing exceptions.
    ///
    /// When `true`, processing (via [`crate::FlowData::process`]) records
    /// per-element errors on the flow data, logs each at debug level and
    /// returns `Ok`. When `false`, it logs each at error level, runs every
    /// element and then returns `Err(Error::Aggregate(..))` if any failed.
    /// This is the `SuppressProcessExceptions` flag from the
    /// [exception-handling specification](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/features/exception-handling.md#process-function).
    pub fn is_suppress_process_exceptions(&self) -> bool {
        self.suppress_process_exceptions
    }

    /// True if this pipeline has a parallel group, or any element in it runs
    /// multiple threads internally.
    pub fn is_concurrent(&self) -> bool {
        self.concurrent
    }

    /// The first resource of type `T` attached with
    /// [`PipelineBuilder::add_resource`], such as the data update service that
    /// keeps an on-premise engine's data file current.
    pub fn resource<T: Any + Send + Sync>(&self) -> Option<Arc<T>> {
        self.resources
            .iter()
            .find_map(|resource| Arc::clone(resource).downcast::<T>().ok())
    }

    /// The data key of the element at `index` in the order the elements run,
    /// lowercased as flow data stores it.
    pub(crate) fn stored_data_key(&self, index: usize) -> &str {
        &self.stored_data_keys[index]
    }

    /// The data keys the element at `index` shares, lowercased as flow data
    /// stores them.
    pub(crate) fn stored_shared_keys(&self, index: usize) -> &[String] {
        &self.stored_shared_keys[index]
    }

    /// Create a new, unprocessed flow data bound to this pipeline, with no
    /// evidence. Add evidence to it before processing.
    pub fn create_flow_data(self: &Arc<Self>) -> FlowData {
        FlowData::new(Arc::clone(self), Evidence::default())
    }

    /// Create a new, unprocessed flow data bound to this pipeline, with the
    /// given evidence.
    pub fn create_flow_data_with(self: &Arc<Self>, evidence: Evidence) -> FlowData {
        FlowData::new(Arc::clone(self), evidence)
    }

    /// Run every element against the flow data in order.
    ///
    /// Each element's `process` is called in turn, and the elements of a
    /// parallel group at the same time. On an element error the behavior
    /// depends on `suppress_process_exceptions`:
    ///
    /// - **Suppressed** (`true`): the error is recorded on the flow data via
    ///   [`FlowData::errors`], logged at debug level, and the remaining
    ///   elements still run. The method returns `Ok(())`.
    /// - **Not suppressed** (`false`, the default): the error is recorded and
    ///   logged at error level. Every element is still run so that all errors
    ///   are gathered, then the method returns
    ///   `Err(Error::Aggregate(..))` containing the errors whose
    ///   [`FlowError::should_throw`] is `true`. If none qualify, it returns
    ///   `Ok(())`.
    ///
    /// A parallel group's errors are recorded in the order its elements were
    /// given, whichever finished first.
    ///
    /// This follows the
    /// [exception-handling specification](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/features/exception-handling.md#process-function).
    pub(crate) fn process(&self, data: &mut FlowData) -> Result<()> {
        data.end_element();
        for step in &self.steps {
            match step {
                Step::Element(index) => {
                    let element = &self.elements[*index];
                    data.begin_element(*index);
                    let result = element.process(data);
                    data.end_element();
                    if let Err(error) = result {
                        self.record_error(data, element.data_key(), error);
                    }
                }
                Step::Group(range) => self.process_group(range.clone(), data),
            }
        }

        if !self.suppress_process_exceptions {
            // Collect the errors that should propagate. They stay on the flow
            // data as well, so a caller can read them from either place.
            let to_throw: Vec<FlowError> = data
                .errors()
                .iter()
                .filter(|e| e.should_throw)
                .map(|e| {
                    FlowError::with_should_throw(
                        e.element_data_key.clone(),
                        clone_error(&e.source),
                        e.should_throw,
                    )
                })
                .collect();
            if !to_throw.is_empty() {
                return Err(Error::Aggregate(to_throw));
            }
        }
        Ok(())
    }

    /// Record an element's error on the flow data, as .NET's pipeline does.
    /// The flow data logs it at error level when the error is returned to the
    /// caller, and this logs it at debug level when it is suppressed, because
    /// suppressing says the caller carries on past failures.
    fn record_error(&self, data: &mut FlowData, data_key: &str, error: Error) {
        if self.suppress_process_exceptions {
            log::debug!("Suppressed an error in element '{data_key}': {error}");
        }
        data.add_error(
            FlowError::new(data_key, error),
            !self.suppress_process_exceptions,
        );
    }

    /// Run a parallel group's elements at the same time, each on a flow data
    /// of its own that reads what `data` held before the group, then add what
    /// each one added and record each one's errors, in the order given. An
    /// element's recorded errors come before its returned error, as they do
    /// in sequence. Evidence an element added stays in its own flow data and
    /// is dropped with it, because the group adds nothing on its members'
    /// behalf.
    ///
    /// A panic in an element is raised again here once every element has
    /// finished and `data` holds its evidence and earlier results again.
    fn process_group(&self, range: Range<usize>, data: &mut FlowData) {
        let elements = &self.elements[range.clone()];
        let before = data.begin_group();
        let outcomes: Vec<_> = run_at_once(elements, range.start, &before)
            .into_iter()
            // Dropping each member's flow data releases its share of `before`.
            .map(|outcome| outcome.map(|(member, result)| (member.into_added(), result)))
            .collect();
        data.end_group(before);

        let mut first_panic = None;
        for (element, outcome) in elements.iter().zip(outcomes) {
            match outcome {
                Ok((added, result)) => {
                    // `add_error` logged these when the element recorded them.
                    for error in added.errors {
                        data.add_error(error, false);
                    }
                    if let Err(error) = result {
                        self.record_error(data, element.data_key(), error);
                    }
                    data.add_group_member_warnings(added.warnings);
                    for key in data.add_group_member_data(added.data, added.order) {
                        let error = Error::configuration(format!(
                            "Element data under key '{key}' was added by more \
                             than one element of a parallel group, so only \
                             the first is kept."
                        ));
                        self.record_error(data, element.data_key(), error);
                    }
                }
                Err(payload) => {
                    first_panic.get_or_insert(payload);
                }
            }
        }
        if let Some(payload) = first_panic {
            panic::resume_unwind(payload);
        }
    }
}

/// One step of processing, as positions in the pipeline's elements.
enum Step {
    /// One element on its own.
    Element(usize),
    /// A parallel group, whose elements run at the same time.
    Group(Range<usize>),
}

/// What one element of a parallel group gave, being its flow data and its
/// result, or what it panicked with.
type Outcome = thread::Result<(FlowData, Result<()>)>;

/// Run each element on a group member flow data, all at the same time, and
/// return the outcomes in element order. `first_index` is the position of the
/// first of `elements` in the pipeline.
///
/// Every element but the first is offered to the group threads, and the first
/// runs on this thread. This thread then runs any element no group thread has
/// started, so the group finishes even when no group thread is free or the
/// platform cannot start threads.
fn run_at_once(
    elements: &[Arc<dyn FlowElement>],
    first_index: usize,
    before: &Arc<BeforeGroup>,
) -> Vec<Outcome> {
    let Some((first, others)) = elements.split_first() else {
        return Vec::new();
    };
    let jobs: Vec<_> = others
        .iter()
        .zip(first_index + 1..)
        .map(|(element, index)| {
            let element = Arc::clone(element);
            let mut member = FlowData::group_member(before);
            member.begin_element(index);
            Job::offer(move || {
                let result = element.process(&mut member);
                (member, result)
            })
        })
        .collect();
    let mut member = FlowData::group_member(before);
    member.begin_element(first_index);
    let mut outcomes = Vec::with_capacity(elements.len());
    outcomes.push(panic::catch_unwind(AssertUnwindSafe(move || {
        let result = first.process(&mut member);
        (member, result)
    })));
    outcomes.extend(jobs.iter().map(Job::finish));
    outcomes
}

/// Produce a value-equivalent copy of an [`Error`] for aggregation.
///
/// [`Error`] is not [`Clone`] because some variants may carry non-clonable
/// sources in future. For the aggregate we only need to preserve the
/// user-visible message, so we rebuild a configuration-style error carrying the
/// original `Display` output. The dedicated variants that are clonable are
/// preserved as themselves.
fn clone_error(error: &Error) -> Error {
    match error {
        #[allow(deprecated)]
        Error::PropertyMissing {
            property,
            element_data_key,
            reason,
        } => Error::PropertyMissing {
            property: property.clone(),
            element_data_key: element_data_key.clone(),
            reason: reason.clone(),
        },
        Error::MissingProperty {
            property,
            element_data_key,
            reason,
            description,
        } => Error::MissingProperty {
            property: property.clone(),
            element_data_key: element_data_key.clone(),
            reason: reason.clone(),
            description: description.clone(),
        },
        Error::NoValue(no_value) => Error::NoValue(no_value.clone()),
        Error::PipelineConfiguration { message } => Error::PipelineConfiguration {
            message: message.clone(),
        },
        Error::NotProcessed { message } => Error::NotProcessed {
            message: message.clone(),
        },
        Error::CloudRequest {
            status_code,
            retry_after_seconds,
            message,
        } => Error::CloudRequest {
            status_code: *status_code,
            retry_after_seconds: *retry_after_seconds,
            message: message.clone(),
        },
        Error::Native { status, message } => Error::Native {
            status: status.clone(),
            message: message.clone(),
        },
        Error::Pipeline { message } => Error::Pipeline {
            message: message.clone(),
        },
        // Nested aggregates and any future non-clonable variants collapse to a
        // configuration error carrying the rendered message.
        other => Error::PipelineConfiguration {
            message: other.to_string(),
        },
    }
}

/// Builder for an immutable [`Pipeline`].
///
/// Add elements with [`PipelineBuilder::add_element`] in the order they should
/// execute, optionally toggle [`PipelineBuilder::suppress_process_exceptions`],
/// then [`PipelineBuilder::build`] to consume the builder into an
/// `Arc<Pipeline>`.
#[derive(Default)]
pub struct PipelineBuilder {
    elements: Vec<Arc<dyn FlowElement>>,
    steps: Vec<Step>,
    suppress_process_exceptions: bool,
    resources: Vec<Arc<dyn Any + Send + Sync>>,
}

impl PipelineBuilder {
    /// Create an empty builder. `suppress_process_exceptions` defaults to the
    /// specification default of `false`.
    pub fn new() -> Self {
        PipelineBuilder {
            elements: Vec::new(),
            steps: Vec::new(),
            suppress_process_exceptions: constants::DEFAULT_SUPPRESS_PROCESS_EXCEPTIONS,
            resources: Vec::new(),
        }
    }

    /// Add a flow element. Elements execute in the order they are added.
    /// Returns `self` for chaining.
    pub fn add_element(mut self, element: Arc<dyn FlowElement>) -> Self {
        self.steps.push(Step::Element(self.elements.len()));
        self.elements.push(element);
        self
    }

    /// Add elements that run at the same time, as a parallel group. The
    /// pipeline waits for all of them before it runs the next element, and
    /// records their errors as it does for any element, in the order given
    /// here. Returns `self` for chaining.
    ///
    /// Each element of the group reads the evidence, element data and errors
    /// from before the group, and none sees what another element of the group
    /// adds. One element is added on its own and no elements add nothing, as
    /// the 51Degrees .NET pipeline does. See the
    /// [parallel processing specification](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/advanced-features/parallel-processing.md).
    ///
    /// The elements of a group read the element data from before the group
    /// at the same time, from several threads, and the group takes no lock.
    /// [`FlowData::get`] and the other reads that need no `unsafe` give them
    /// that data only when its type is `Sync`, as
    /// [`crate::ElementData::as_sync`] shows. Data that is not `Sync`, such
    /// as cloud and on-premise Device Detection and IP Intelligence data,
    /// whose types can read from a results instance, is read only with
    /// [`FlowData::get_unchecked`] or [`FlowData::get_str_unchecked`], and
    /// the elements that read it are responsible for the thread safety of
    /// those reads, for example by sharing a lock of their own. An element
    /// that needs such data and does not take that on is added on its own,
    /// after the group.
    ///
    /// An element of a group must not add evidence with
    /// [`FlowData::add_evidence`], because the others read the evidence at the
    /// same time, as the
    /// [thread-safety specification](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/features/thread-safety.md#evidence)
    /// says. That is the element's responsibility, and nothing checks it.
    /// Evidence an element of a group adds all the same is dropped when the
    /// group finishes, because the group adds nothing on its members' behalf.
    ///
    /// So an element of a group cannot add data under a key that another
    /// element of the group adds or that was added before the group. It gets a
    /// configuration error on that flow data instead, and the data added first
    /// is kept. [`PipelineBuilder::build`] refuses the case it can see, being
    /// a group holding two elements with one data key, or an element with the
    /// data key of one that runs before the group, ignoring case as flow data
    /// does.
    ///
    /// A group pays for elements that wait, for example on a call to another
    /// service. It pays for elements that use the processor only when each
    /// takes much longer than waking another thread, and only while
    /// processors are idle. Under load every element still needs a processor
    /// and the group adds the hand over between threads, so a group of short
    /// elements that only use the processor lowers throughput. Add those with
    /// [`PipelineBuilder::add_element`] instead.
    ///
    /// The `group_load` bench in this crate measures groups of waiting
    /// elements, of elements that use the processor and of elements that do
    /// nothing, against the same elements added one at a time, from 1 to 48
    /// client threads. Run it with
    /// `cargo bench -p fiftyone-pipeline-core --bench group_load`.
    pub fn add_parallel_elements(
        mut self,
        elements: impl IntoIterator<Item = Arc<dyn FlowElement>>,
    ) -> Self {
        let start = self.elements.len();
        self.elements.extend(elements);
        match self.elements.len() - start {
            0 => {}
            1 => self.steps.push(Step::Element(start)),
            _ => self.steps.push(Step::Group(start..self.elements.len())),
        }
        self
    }

    /// Attach a resource the pipeline keeps alive for as long as it lives, such
    /// as the data update service that refreshes an engine's data file. The
    /// pipeline drops it with its elements, and [`Pipeline::resource`] finds it
    /// again by type. Returns `self` for chaining.
    pub fn add_resource(mut self, resource: Arc<dyn Any + Send + Sync>) -> Self {
        self.resources.push(resource);
        self
    }

    /// Discard the elements added so far and take the resources, for
    /// [`PipelineBuilder::build_from_configuration`], which makes the
    /// elements from a configuration.
    pub(crate) fn reset_for_configuration(&mut self) -> Vec<Arc<dyn Any + Send + Sync>> {
        self.elements.clear();
        self.steps.clear();
        std::mem::take(&mut self.resources)
    }

    /// Set whether processing exceptions are suppressed. See
    /// [`Pipeline::is_suppress_process_exceptions`]. Returns `self` for
    /// chaining.
    pub fn suppress_process_exceptions(mut self, suppress: bool) -> Self {
        self.suppress_process_exceptions = suppress;
        self
    }

    /// Consume the builder and produce the shared, immutable pipeline.
    ///
    /// Each element's [`FlowElement::add_pipeline`] is called with the new
    /// pipeline, in order. Returns an error if no elements were added, since an
    /// empty pipeline cannot do useful work and almost always indicates a
    /// misconfiguration, if a parallel group holds an element with the data
    /// key of another element of the group or of one before the group (see
    /// [`PipelineBuilder::add_parallel_elements`]), if an element that must run
    /// last, being the usage sharing element, is anywhere but last on its own
    /// (see [`FlowElement::must_run_last`]), or the first error an element
    /// returns from `add_pipeline`. It writes one warning for each element that
    /// shares data an element running after it provides (see
    /// [`FlowElement::shared_data_keys`]), because that element then replaces
    /// the values set, and one for each such element in a parallel group,
    /// because a member of a group writes only its own element data, so it
    /// sets none there.
    pub fn build(self) -> Result<Arc<Pipeline>> {
        if self.elements.is_empty() {
            return Err(Error::configuration(
                "A pipeline must contain at least one flow element.",
            ));
        }
        check_group_data_keys(&self.elements, &self.steps)?;
        warn_of_shared_data_added_later(&self.elements, &self.steps);

        // Build the pipeline-wide evidence filter by ORing each element's
        // filter. Each element's filter is wrapped so the aggregator can query
        // it through the trait object.
        let mut aggregator = EvidenceKeyFilterAggregator::new();
        for element in &self.elements {
            aggregator.add_filter(Box::new(ElementEvidenceFilter {
                element: Arc::clone(element),
            }));
        }

        let concurrent = self.elements.iter().any(|e| e.is_concurrent())
            || self.steps.iter().any(|step| matches!(step, Step::Group(_)));

        let mut listed = Vec::with_capacity(self.elements.len());
        let mut grouped = Vec::new();
        for step in &self.steps {
            match step {
                Step::Element(index) => listed.push(Arc::clone(&self.elements[*index])),
                Step::Group(range) => grouped.extend(self.elements[range.clone()].iter().cloned()),
            }
        }
        listed.append(&mut grouped);

        let stored_data_keys = self
            .elements
            .iter()
            .map(|element| element.data_key().to_lowercase())
            .collect();
        let stored_shared_keys = self
            .elements
            .iter()
            .map(|element| {
                element
                    .shared_data_keys()
                    .iter()
                    .map(|key| key.to_lowercase())
                    .collect()
            })
            .collect();
        let pipeline = Arc::new(Pipeline {
            elements: self.elements,
            stored_data_keys,
            stored_shared_keys,
            steps: self.steps,
            listed,
            evidence_key_filter: aggregator,
            suppress_process_exceptions: self.suppress_process_exceptions,
            concurrent,
            resources: self.resources,
        });
        for element in &pipeline.elements {
            element.add_pipeline(&pipeline)?;
        }
        // Checked after add_pipeline, so an element's own refusal, such as
        // usage sharing added twice, is the one given.
        check_runs_last(&pipeline.elements, &pipeline.steps)?;
        Ok(pipeline)
    }
}

/// Refuse a parallel group holding an element whose data key, ignoring case,
/// is another element's of the group or that of an element that runs before
/// the group, because that element could not add its data once the other had.
fn check_group_data_keys(elements: &[Arc<dyn FlowElement>], steps: &[Step]) -> Result<()> {
    let mut before = HashSet::new();
    for step in steps {
        match step {
            Step::Element(index) => {
                before.insert(elements[*index].data_key().to_lowercase());
            }
            Step::Group(range) => {
                let mut group = HashSet::new();
                for element in &elements[range.clone()] {
                    let key = element.data_key();
                    let stored = key.to_lowercase();
                    if before.contains(&stored) {
                        return Err(Error::configuration(format!(
                            "An element of a parallel group has the data key \
                             '{key}' of an element that runs before the group, \
                             so it could not add its data once that element \
                             had. Add it on its own."
                        )));
                    }
                    if !group.insert(stored) {
                        return Err(Error::configuration(format!(
                            "Two elements of a parallel group have the data key \
                             '{key}', so only one of them could keep its data. \
                             Add one of them on its own."
                        )));
                    }
                }
                before.extend(group);
            }
        }
    }
    Ok(())
}

/// Write one warning for each element that sets values in element data an
/// element running after it provides, because that element then replaces the
/// values set, and one for each such element that is a member of a parallel
/// group, because a member writes only its own element data, so it sets
/// none in data another element provides. The steps run in order and a
/// group's elements run at its place, so the order is read from the steps,
/// with or without a group. The pipeline is still built.
fn warn_of_shared_data_added_later(elements: &[Arc<dyn FlowElement>], steps: &[Step]) {
    // The step each element runs in, and whether that step is a group.
    let mut step_of = vec![0; elements.len()];
    let mut in_group = vec![false; elements.len()];
    for (position, step) in steps.iter().enumerate() {
        let (range, group) = match step {
            Step::Element(index) => (*index..*index + 1, false),
            Step::Group(range) => (range.clone(), true),
        };
        for index in range {
            step_of[index] = position;
            in_group[index] = group;
        }
    }
    for (index, element) in elements.iter().enumerate() {
        for key in element.shared_data_keys() {
            let providers: Vec<usize> = elements
                .iter()
                .enumerate()
                .filter(|(other, provider)| {
                    *other != index && provider.data_key().eq_ignore_ascii_case(key)
                })
                .map(|(other, _)| step_of[other])
                .collect();
            if providers.iter().any(|step| *step > step_of[index]) {
                // An element in a group has to leave it as well as move.
                let outside = if in_group[index] {
                    ", outside any parallel group"
                } else {
                    ""
                };
                log::warn!(
                    "The element with the data key '{}' sets values in the '{key}' \
                     element data, but the element that provides that data comes \
                     after it and replaces them. Add it after the element with the \
                     data key '{key}'{outside}.",
                    element.data_key()
                );
            } else if in_group[index] && !providers.is_empty() {
                log::warn!(
                    "The element with the data key '{}' sets values in the '{key}' \
                     element data, but it is a member of a parallel group, and a \
                     member writes only its own element data, so it sets none there. \
                     Add it after the element with the data key '{key}', outside \
                     any parallel group.",
                    element.data_key()
                );
            }
        }
    }
}

/// Refuse a pipeline that puts an element that must run last, being the usage
/// sharing element, anywhere but last on its own.
fn check_runs_last(elements: &[Arc<dyn FlowElement>], steps: &[Step]) -> Result<()> {
    let last = steps.len().saturating_sub(1);
    for (position, step) in steps.iter().enumerate() {
        let (range, alone) = match step {
            Step::Element(index) => (*index..*index + 1, true),
            Step::Group(range) => (range.clone(), false),
        };
        if let Some(element) = elements[range].iter().find(|e| e.must_run_last()) {
            if !alone || position != last {
                return Err(Error::configuration(format!(
                    "The usage sharing element, with the data key '{}', must be \
                     the last flow element in a pipeline and outside any \
                     parallel group.",
                    element.data_key()
                )));
            }
        }
    }
    Ok(())
}

/// Adapts an element's borrowed evidence filter into an owned
/// [`EvidenceKeyFilter`] that the aggregator can hold.
///
/// The element exposes its filter as `&dyn EvidenceKeyFilter` tied to the
/// element's lifetime. To store it in the pipeline-wide aggregator we keep an
/// `Arc` to the element and forward filter queries to it.
struct ElementEvidenceFilter {
    element: Arc<dyn FlowElement>,
}

impl EvidenceKeyFilter for ElementEvidenceFilter {
    fn include(&self, key: &str) -> bool {
        self.element.evidence_key_filter().include(key)
    }

    fn order(&self, key: &str) -> Option<i32> {
        self.element.evidence_key_filter().order(key)
    }

    fn named_keys(&self) -> Option<Vec<String>> {
        self.element.evidence_key_filter().named_keys()
    }
}
