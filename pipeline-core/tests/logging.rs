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

//! What processing logs. Kept in its own test binary because a logger is
//! installed once for the whole process.

use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use fiftyone_pipeline_core::{
    ElementData, Error, EvidenceKeyFilter, EvidenceKeyFilterWhitelist, FlowData, FlowElement,
    FlowError, NoValueError, Pipeline, PropertyMetaData, PropertyValue, Result, TypedKey,
};

/// Log records from every test in this binary, as "LEVEL message".
static LOGGED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Keeps every log record in [`LOGGED`].
struct TestLogger;

impl log::Log for TestLogger {
    fn enabled(&self, _metadata: &log::Metadata) -> bool {
        true
    }

    fn log(&self, record: &log::Record) {
        LOGGED
            .lock()
            .unwrap()
            .push(format!("{} {}", record.level(), record.args()));
    }

    fn flush(&self) {}
}

static LOGGER: TestLogger = TestLogger;

/// Send log records to [`LOGGED`]. Safe to call from every test.
fn capture_logs() {
    let _ = log::set_logger(&LOGGER);
    log::set_max_level(log::LevelFilter::Trace);
}

/// The records that mention `text`, so tests running at once do not see each
/// other's.
fn logged_about(text: &str) -> Vec<String> {
    LOGGED
        .lock()
        .unwrap()
        .iter()
        .filter(|record| record.contains(text))
        .cloned()
        .collect()
}

/// An element that always fails with the error `make` builds.
struct FailingElement {
    key: &'static str,
    make: fn() -> Error,
    filter: EvidenceKeyFilterWhitelist,
}

impl FailingElement {
    fn new(key: &'static str, make: fn() -> Error) -> Self {
        FailingElement {
            key,
            make,
            filter: EvidenceKeyFilterWhitelist::default(),
        }
    }
}

impl FlowElement for FailingElement {
    fn process(&self, _data: &mut FlowData) -> Result<()> {
        Err((self.make)())
    }
    fn data_key(&self) -> &str {
        self.key
    }
    fn evidence_key_filter(&self) -> &dyn EvidenceKeyFilter {
        &self.filter
    }
    fn properties(&self) -> &[PropertyMetaData] {
        &[]
    }
}

fn process(element: FailingElement, suppress: bool) -> Result<()> {
    Pipeline::builder()
        .add_element(Arc::new(element))
        .suppress_process_exceptions(suppress)
        .build()
        .unwrap()
        .create_flow_data()
        .process()
}

#[test]
fn a_suppressed_error_is_logged() {
    capture_logs();
    process(
        FailingElement::new("suppressed-failure", || {
            Error::configuration("deliberate failure")
        }),
        true,
    )
    .unwrap();

    assert_eq!(
        logged_about("'suppressed-failure'"),
        vec![
            "DEBUG Suppressed an error in element 'suppressed-failure': pipeline \
             configuration error: deliberate failure"
        ]
    );
}

#[test]
fn a_suppressed_error_is_logged_without_credentials() {
    const NOT_A_KEY: &str = "AQ-NOT-A-REAL-KEY-000000";
    capture_logs();
    process(
        FailingElement::new("suppressed-cloud", || Error::CloudRequest {
            status_code: 400,
            retry_after_seconds: None,
            message: format!("'{NOT_A_KEY}' could not be read as a valid resource key."),
        }),
        true,
    )
    .unwrap();

    let records = logged_about("'suppressed-cloud'");
    assert_eq!(records.len(), 1, "{records:?}");
    assert!(!records[0].contains(NOT_A_KEY), "{records:?}");
    assert!(records[0].contains("status 400"), "{records:?}");
}

#[test]
fn a_suppressed_error_in_a_parallel_group_is_logged() {
    capture_logs();
    let group: [Arc<dyn FlowElement>; 2] = [
        Arc::new(FailingElement::new("grouped-failure", || {
            Error::configuration("deliberate failure")
        })),
        Arc::new(FailingElement::new("grouped-beside", || {
            Error::configuration("deliberate failure")
        })),
    ];
    Pipeline::builder()
        .add_parallel_elements(group)
        .suppress_process_exceptions(true)
        .build()
        .unwrap()
        .create_flow_data()
        .process()
        .unwrap();

    assert_eq!(
        logged_about("'grouped-failure'"),
        vec![
            "DEBUG Suppressed an error in element 'grouped-failure': pipeline \
             configuration error: deliberate failure"
        ]
    );
    assert_eq!(logged_about("'grouped-beside'").len(), 1);
}

/// How long the first of two failing group members waits before it fails,
/// so that the second finishes first.
const FIRST_MEMBER_WAIT_MILLISECONDS: u64 = 100;

/// With errors returned, two failing members of a group are logged at error
/// level and returned in the order they were given, even when the first
/// finishes last.
#[test]
fn failing_group_members_are_logged_in_order_when_errors_are_returned() {
    capture_logs();
    let group: [Arc<dyn FlowElement>; 2] = [
        Arc::new(FailingElement::new("ordered-first", || {
            thread::sleep(Duration::from_millis(FIRST_MEMBER_WAIT_MILLISECONDS));
            Error::configuration("first failure")
        })),
        Arc::new(FailingElement::new("ordered-second", || {
            Error::configuration("second failure")
        })),
    ];
    let result = Pipeline::builder()
        .add_parallel_elements(group)
        .build()
        .unwrap()
        .create_flow_data()
        .process();

    assert_eq!(
        logged_about("'ordered-"),
        vec![
            "ERROR An error occurred in element 'ordered-first': pipeline \
             configuration error: first failure",
            "ERROR An error occurred in element 'ordered-second': pipeline \
             configuration error: second failure",
        ]
    );
    let errors = match result {
        Err(Error::Aggregate(errors)) => errors,
        other => panic!("expected the aggregate error, got {other:?}"),
    };
    let keys: Vec<&str> = errors
        .iter()
        .map(|error| error.element_data_key.as_str())
        .collect();
    assert_eq!(keys, ["ordered-first", "ordered-second"]);
}

/// Filling every thread parallel groups share, which needs threads, so
/// WebAssembly leaves it out.
#[cfg(not(target_family = "wasm"))]
mod shared_thread_limit {
    use std::sync::Condvar;

    use super::*;

    /// More elements than there are threads shared by parallel groups.
    const GROUP_SIZE: usize = 80;

    /// A gate the elements of a group wait at until the first opens it.
    #[derive(Default)]
    struct Gate {
        open: Mutex<bool>,
        opened: Condvar,
    }

    /// An element that opens its gate, or waits until the gate is open.
    struct GateElement {
        key: String,
        gate: Arc<Gate>,
        opens: bool,
        filter: EvidenceKeyFilterWhitelist,
    }

    impl FlowElement for GateElement {
        fn process(&self, _data: &mut FlowData) -> Result<()> {
            let mut open = self.gate.open.lock().unwrap();
            if self.opens {
                *open = true;
                self.gate.opened.notify_all();
            }
            while !*open {
                open = self.gate.opened.wait(open).unwrap();
            }
            Ok(())
        }
        fn data_key(&self) -> &str {
            &self.key
        }
        fn evidence_key_filter(&self) -> &dyn EvidenceKeyFilter {
            &self.filter
        }
        fn properties(&self) -> &[PropertyMetaData] {
            &[]
        }
    }

    /// Process a group whose first element opens a gate every other element
    /// waits at. The first runs only after every other element has been
    /// offered to the shared threads, and none of those can finish before
    /// it, so a group larger than the shared threads finds them all in use.
    fn process_a_group_larger_than_the_shared_threads() {
        let gate = Arc::new(Gate::default());
        let group = (0..GROUP_SIZE).map(|index| {
            Arc::new(GateElement {
                key: format!("gate-{index}"),
                gate: Arc::clone(&gate),
                opens: index == 0,
                filter: EvidenceKeyFilterWhitelist::default(),
            }) as Arc<dyn FlowElement>
        });
        Pipeline::builder()
            .add_parallel_elements(group)
            .build()
            .unwrap()
            .create_flow_data()
            .process()
            .unwrap();
    }

    /// The first time every shared thread is in use, one warning names the
    /// limit, and filling them again logs nothing more.
    #[test]
    fn reaching_the_shared_thread_limit_is_logged_once() {
        capture_logs();
        process_a_group_larger_than_the_shared_threads();
        process_a_group_larger_than_the_shared_threads();

        let records = logged_about("threads shared by parallel groups");
        assert_eq!(records.len(), 1, "{records:?}");
        assert!(
            records[0].starts_with("WARN All 64 threads shared by parallel groups"),
            "{records:?}"
        );
    }
}

/// .NET's pipeline logs one error-level record for an element that fails
/// while errors are not suppressed, and still throws.
#[test]
fn a_returned_error_is_logged_at_error_level() {
    capture_logs();
    let result = process(
        FailingElement::new("returned-failure", || {
            Error::configuration("deliberate failure")
        }),
        false,
    );

    assert!(matches!(result, Err(Error::Aggregate(_))));
    assert_eq!(
        logged_about("'returned-failure'"),
        vec![
            "ERROR An error occurred in element 'returned-failure': pipeline \
             configuration error: deliberate failure"
        ]
    );
}

#[test]
fn a_returned_error_is_logged_without_credentials() {
    const NOT_A_KEY: &str = "AQ-NOT-A-REAL-KEY-000001";
    capture_logs();
    let result = process(
        FailingElement::new("returned-cloud", || Error::CloudRequest {
            status_code: 400,
            retry_after_seconds: None,
            message: format!("'{NOT_A_KEY}' could not be read as a valid resource key."),
        }),
        false,
    );

    assert!(matches!(result, Err(Error::Aggregate(_))));
    let records = logged_about("'returned-cloud'");
    assert_eq!(records.len(), 1, "{records:?}");
    assert!(records[0].starts_with("ERROR "), "{records:?}");
    assert!(!records[0].contains(NOT_A_KEY), "{records:?}");
    assert!(records[0].contains("status 400"), "{records:?}");
}

/// Adding evidence logs the key at debug level and never the value, because
/// evidence can carry credentials.
#[test]
fn added_evidence_is_logged_by_key_without_its_value() {
    const KEY: &str = "query.logged-added-key";
    const VALUE: &str = "value-that-stays-out-of-logs";
    capture_logs();
    let mut data = Pipeline::builder()
        .add_element(Arc::new(FailingElement::new("added-evidence", || {
            Error::configuration("never processed")
        })))
        .build()
        .unwrap()
        .create_flow_data();
    data.add_evidence(KEY, VALUE);

    assert_eq!(data.evidence().get(KEY), Some(VALUE));
    assert_eq!(
        logged_about(KEY),
        vec![format!("DEBUG Evidence '{KEY}' was added to a flow data.")]
    );
    assert!(logged_about(VALUE).is_empty());
}

/// Element data that counts its reads in a `Cell`, so it is not `Sync`, as
/// data that reads a results instance is not.
struct NotSync(std::cell::Cell<usize>);

impl ElementData for NotSync {
    fn get(&self, _name: &str) -> std::result::Result<PropertyValue, NoValueError> {
        self.0.set(self.0.get() + 1);
        Ok(PropertyValue::Integer(1))
    }
    fn keys(&self) -> Vec<String> {
        vec!["value".to_owned()]
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

/// An element under `key` that does what `action` says.
struct Acting {
    key: &'static str,
    action: fn(&mut FlowData) -> Result<()>,
    filter: EvidenceKeyFilterWhitelist,
}

impl Acting {
    fn new(key: &'static str, action: fn(&mut FlowData) -> Result<()>) -> Arc<Self> {
        Arc::new(Acting {
            key,
            action,
            filter: EvidenceKeyFilterWhitelist::default(),
        })
    }
}

impl FlowElement for Acting {
    fn process(&self, data: &mut FlowData) -> Result<()> {
        (self.action)(data)
    }
    fn data_key(&self) -> &str {
        self.key
    }
    fn evidence_key_filter(&self) -> &dyn EvidenceKeyFilter {
        &self.filter
    }
    fn properties(&self) -> &[PropertyMetaData] {
        &[]
    }
}

/// An element of a parallel group that asks for element data from before
/// the group that is not `Sync` is not given it, and a warning saying so is
/// logged once for the process, however often it asks.
#[test]
fn asking_for_data_from_before_a_group_that_is_not_sync_is_logged_once() {
    const KEY: &str = "not-sync-before";
    capture_logs();
    let pipeline = Pipeline::builder()
        .add_element(Acting::new(KEY, |data| {
            data.get_or_add(TypedKey::<NotSync>::new(KEY), || {
                NotSync(std::cell::Cell::new(0))
            })?;
            Ok(())
        }))
        .add_parallel_elements([
            Acting::new("asker", |data| {
                assert!(data.get_str(KEY).is_none());
                assert!(data.get_str(KEY).is_none());
                Ok(())
            }) as Arc<dyn FlowElement>,
            Acting::new("beside", |_| Ok(())),
        ])
        .build()
        .unwrap();
    for _ in 0..2 {
        pipeline.create_flow_data().process().unwrap();
    }
    assert_eq!(
        logged_about(&format!("'{KEY}'")),
        vec![format!(
            "WARN An element of a parallel group asked for the element data \
             '{KEY}', which was added before the group and is not safe to read \
             from several threads at once, so it was not given it. Add the \
             element on its own, after the group, or read the data with \
             FlowData::get_unchecked or FlowData::get_str_unchecked and keep \
             those reads thread safe. This is logged once."
        )]
    );
}

/// An element that leaves a value of its own out of what is logged.
struct HidingElement(EvidenceKeyFilterWhitelist);

impl FlowElement for HidingElement {
    fn process(&self, _data: &mut FlowData) -> Result<()> {
        Ok(())
    }
    fn data_key(&self) -> &str {
        "hiding"
    }
    fn evidence_key_filter(&self) -> &dyn EvidenceKeyFilter {
        &self.0
    }
    fn properties(&self) -> &[PropertyMetaData] {
        &[]
    }
    fn error_log_text(&self, text: String, _data: &FlowData) -> String {
        text.replace("PRIVATE", "-")
    }
}

/// An element that panics when it is asked for the text of an entry.
#[cfg(panic = "unwind")]
struct PanickingElement(EvidenceKeyFilterWhitelist);

#[cfg(panic = "unwind")]
impl FlowElement for PanickingElement {
    fn process(&self, _data: &mut FlowData) -> Result<()> {
        Ok(())
    }
    fn data_key(&self) -> &str {
        "panicking"
    }
    fn evidence_key_filter(&self) -> &dyn EvidenceKeyFilter {
        &self.0
    }
    fn properties(&self) -> &[PropertyMetaData] {
        &[]
    }
    fn error_log_text(&self, _text: String, _data: &FlowData) -> String {
        panic!("no text")
    }
}

/// An element that panics when it is asked leaves the text as it was, and the
/// elements after it are still asked. Such a panic can only be passed over
/// where it unwinds.
#[cfg(panic = "unwind")]
#[test]
fn an_element_that_panics_leaves_the_text_as_it_was() {
    capture_logs();
    for suppress in [false, true] {
        let mut data = Pipeline::builder()
            .add_element(Arc::new(FailingElement::new(
                "asks-a-panicking-one",
                || Error::configuration("holds PRIVATE text"),
            )))
            .add_element(Arc::new(PanickingElement(
                EvidenceKeyFilterWhitelist::default(),
            )))
            .add_element(Arc::new(HidingElement(
                EvidenceKeyFilterWhitelist::default(),
            )))
            .suppress_process_exceptions(suppress)
            .build()
            .unwrap()
            .create_flow_data();
        assert_eq!(data.process().is_ok(), suppress);
        assert_eq!(data.errors().len(), 1);
    }
    let records = logged_about("'asks-a-panicking-one'");
    assert_eq!(records.len(), 2, "{records:?}");
    assert!(
        records.iter().all(|record| record.contains("holds - text")),
        "{records:?}"
    );
}

/// Every element says how an error of any other is logged, a member of a
/// group too, and the error in the flow data stays as it was.
#[test]
fn an_error_is_logged_as_the_elements_let_it_be() {
    capture_logs();
    for grouped in [false, true] {
        for suppress in [false, true] {
            let failing = Arc::new(FailingElement::new("asks-the-others", || {
                Error::configuration("holds PRIVATE text")
            }));
            let hiding = Arc::new(HidingElement(EvidenceKeyFilterWhitelist::default()));
            let builder = Pipeline::builder().suppress_process_exceptions(suppress);
            let builder = if grouped {
                builder.add_parallel_elements([failing as Arc<dyn FlowElement>, hiding])
            } else {
                builder.add_element(failing).add_element(hiding)
            };
            let mut data = builder.build().unwrap().create_flow_data();
            if let Err(returned) = data.process() {
                assert!(returned.to_string().contains("holds - text"), "{returned}");
            }
            assert!(data.errors()[0].source.to_string().contains("PRIVATE"));
        }
    }
    let records = logged_about("'asks-the-others'");
    assert_eq!(records.len(), 4, "{records:?}");
    assert!(
        records.iter().all(|record| record.contains("holds - text")),
        "{records:?}"
    );
}

/// The error processing returns holds a copy of each element's error, of the
/// same kind and with the same values, and each of its texts as the elements
/// let it be written.
#[test]
fn the_returned_error_keeps_what_each_error_holds() {
    let makes: [fn() -> Error; 8] = [
        || Error::configuration("holds PRIVATE text"),
        #[allow(deprecated)]
        || Error::PropertyMissing {
            property: "name PRIVATE".to_owned(),
            element_data_key: "element PRIVATE".to_owned(),
            reason: fiftyone_pipeline_core::MissingPropertyReason::Unknown,
        },
        || Error::CloudRequest {
            status_code: 429,
            retry_after_seconds: Some(7),
            message: "holds PRIVATE text".to_owned(),
        },
        || Error::Native {
            status: "BAD PRIVATE".to_owned(),
            message: "holds PRIVATE text".to_owned(),
        },
        || Error::Pipeline {
            message: "holds PRIVATE text".to_owned(),
        },
        || Error::NotProcessed {
            message: "holds PRIVATE text".to_owned(),
        },
        || NoValueError::new("holds PRIVATE text").into(),
        || Error::MissingProperty {
            property: "name PRIVATE".to_owned(),
            element_data_key: "element PRIVATE".to_owned(),
            reason: fiftyone_pipeline_core::MissingPropertyReason::Unknown,
            description: "holds PRIVATE text".to_owned(),
        },
    ];
    for make in makes {
        let returned = Pipeline::builder()
            .add_element(Arc::new(FailingElement::new("returned-copy", make)))
            .add_element(Arc::new(HidingElement(
                EvidenceKeyFilterWhitelist::default(),
            )))
            .build()
            .unwrap()
            .create_flow_data()
            .process();
        let Err(Error::Aggregate(errors)) = returned else {
            panic!("expected the aggregate error, got {returned:?}");
        };
        let own = format!("{:?}", make());
        assert_eq!(
            format!("{:?}", errors[0].source),
            own.replace("PRIVATE", "-")
        );
    }
}

/// An aggregate an element returns is logged and returned with the message of
/// each error in it as the elements let it be written.
#[test]
fn an_aggregate_is_written_as_the_elements_let_each_error_be() {
    capture_logs();
    for suppress in [false, true] {
        let result = Pipeline::builder()
            .add_element(Arc::new(FailingElement::new("returns-several", || {
                Error::Aggregate(vec![FlowError::new(
                    "inner",
                    Error::configuration("holds PRIVATE text"),
                )])
            })))
            .add_element(Arc::new(HidingElement(
                EvidenceKeyFilterWhitelist::default(),
            )))
            .suppress_process_exceptions(suppress)
            .build()
            .unwrap()
            .create_flow_data()
            .process();
        match result {
            Ok(()) => assert!(suppress, "the error is returned"),
            Err(Error::Aggregate(errors)) if !suppress => assert!(
                matches!(
                    &errors[0].source,
                    Error::PipelineConfiguration { message } if message.contains("holds - text")
                ),
                "{errors:?}"
            ),
            Err(error) => panic!("unexpected error {error:?}"),
        }
    }
    let records = logged_about("'returns-several'");
    assert_eq!(records.len(), 2, "{records:?}");
    for record in records {
        assert!(
            record.contains(
                "'returns-several': 1 error(s) occurred during pipeline processing \
                 (error in element 'inner': pipeline configuration error: holds - text)"
            ),
            "{record}"
        );
    }
}

/// An element is given each text as the error holds it, and what has the shape
/// of a key in the text it gives back is masked afterwards.
#[test]
fn an_element_is_given_the_text_before_anything_in_it_is_masked() {
    capture_logs();
    const TEXT: &str = "holds AQPRIVATE0000000000 and AQ-NOT-A-REAL-KEY-000000";
    let written = format!(
        "holds AQ-0000000000 and {}",
        fiftyone_pipeline_core::redact::mask("AQ-NOT-A-REAL-KEY-000000")
    );
    for suppress in [false, true] {
        let mut data = Pipeline::builder()
            .add_element(Arc::new(FailingElement::new("holds-a-shape", || {
                Error::configuration(TEXT)
            })))
            .add_element(Arc::new(HidingElement(
                EvidenceKeyFilterWhitelist::default(),
            )))
            .suppress_process_exceptions(suppress)
            .build()
            .unwrap()
            .create_flow_data();
        if let Err(returned) = data.process() {
            assert!(returned.to_string().contains(&written), "{returned}");
        }
        // A panic can only be caught where it unwinds.
        #[cfg(panic = "unwind")]
        {
            let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                data.add_error(FlowError::new("late", Error::configuration(TEXT)), true);
            }))
            .unwrap_err();
            let said = payload.downcast_ref::<String>().unwrap();
            assert!(said.contains(&written), "{said}");
        }
    }
    let records = logged_about("'holds-a-shape'");
    assert_eq!(records.len(), 2, "{records:?}");
    for record in records {
        assert!(record.contains(&written), "{record}");
    }
}
