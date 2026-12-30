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

//! What the pipeline logs about an error of any element, with the cloud
//! request engine in it. Kept in its own test binary because a logger is
//! installed once for the whole process.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use fiftyone_cloud_request_engine::{
    CloudHttpClient, CloudHttpRequest, CloudHttpResponse, CloudRequestEngine, DerivedCloudEngine,
    PAGE_EVIDENCE, SEALED_RESULT_EVIDENCE,
};
use fiftyone_pipeline_core::redact::mask;
use fiftyone_pipeline_core::{
    Error, Evidence, EvidenceKeyFilter, EvidenceKeyFilterWhitelist, FlowData, FlowElement,
    FlowError, Pipeline, PropertyMetaData, Result,
};

const RESOURCE_KEY: &str = "AQ-NOT-A-REAL-KEY-000000";
const LICENSE_KEY: &str = "Lk9+xV2mTz7Rw4PdQ8sB";
const SEALED: &str = "sealed/result+0123456789";
const SEALED_ENCODED: &str = "sealed%2Fresult%2B0123456789";

/// Every record, as "LEVEL message".
static LOGGED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Held by each test for its whole run, so the records are its own.
static SERIAL: Mutex<()> = Mutex::new(());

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

fn start() -> MutexGuard<'static, ()> {
    let _ = log::set_logger(&LOGGER);
    log::set_max_level(log::LevelFilter::Trace);
    let guard = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
    LOGGED.lock().unwrap().clear();
    guard
}

fn take_logged() -> String {
    std::mem::take(&mut *LOGGED.lock().unwrap()).join("\n")
}

/// A client whose data request fails with a message.
struct Failing;

impl CloudHttpClient for Failing {
    fn send(&self, request: &CloudHttpRequest) -> std::result::Result<CloudHttpResponse, String> {
        if request.url.contains("evidencekeys") || request.url.contains("accessibleproperties") {
            let body = if request.url.contains("evidencekeys") {
                r#"["query.humanconfidence"]"#
            } else {
                r#"{"Products":{}}"#
            };
            return Ok(CloudHttpResponse {
                status: 200,
                body: body.to_owned(),
                retry_after: None,
            });
        }
        Err(format!("no route for {:?}", request.form))
    }
}

/// How the other element tells the pipeline about its failure.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Told {
    Returned,
    Added,
    Warned,
}

/// An element with a failure of its own.
struct Other {
    text: String,
    told: Told,
    filter: EvidenceKeyFilterWhitelist,
}

impl FlowElement for Other {
    fn process(&self, data: &mut FlowData) -> Result<()> {
        let error = Error::Pipeline {
            message: self.text.clone(),
        };
        match self.told {
            Told::Returned => return Err(error),
            Told::Added => data.add_error(FlowError::with_should_throw("own", error, false), true),
            Told::Warned => data.add_warning(self.text.clone(), Some(self)),
        }
        Ok(())
    }
    fn data_key(&self) -> &str {
        "own"
    }
    fn evidence_key_filter(&self) -> &dyn EvidenceKeyFilter {
        &self.filter
    }
    fn properties(&self) -> &[PropertyMetaData] {
        &[]
    }
}

fn engine() -> Arc<CloudRequestEngine> {
    let engine = CloudRequestEngine::builder()
        .resource_key(RESOURCE_KEY)
        .license_key(LICENSE_KEY)
        .endpoint("https://cloud.example.test/api/v4/")
        .http_client(Arc::new(Failing))
        .build()
        .expect("the engine builds");
    Arc::new(engine)
}

/// The page id and the transaction the engine keeps for it, of the first page
/// whose transaction starts as a Resource Key does.
fn page(engine: &CloudRequestEngine) -> (String, String) {
    // One in 4,096 does, so this many always have one.
    (0..200_000)
        .find_map(|_| {
            let page = engine.human_confidence_page().unwrap();
            let url = page.script_url("https://cloud.example.test/api/v4/", RESOURCE_KEY);
            let transaction = url.split("transaction=").nth(1).unwrap();
            transaction
                .starts_with("AQ")
                .then(|| (page.id().to_owned(), transaction.to_owned()))
        })
        .expect("a transaction that starts AQ")
}

/// The message of `error` as its element gave it, with nothing masked.
fn own_message(error: &FlowError) -> &str {
    match &error.source {
        Error::Pipeline { message } | Error::CloudRequest { message, .. } => message,
        other => panic!("unexpected error {other:?}"),
    }
}

fn sealed_request(pipeline: &Arc<Pipeline>, page: &str) -> FlowData {
    let evidence = Evidence::builder()
        .add(SEALED_RESULT_EVIDENCE, SEALED)
        .add(PAGE_EVIDENCE, page)
        .build();
    pipeline.create_flow_data_with(evidence)
}

fn text_of_all(transaction: &str) -> String {
    format!(
        "mine {LICENSE_KEY}, {}, {SEALED}, {SEALED_ENCODED}, {transaction} and {}",
        LICENSE_KEY.to_lowercase(),
        mask(RESOURCE_KEY)
    )
}

fn assert_leaves_out(what: &str, text: &str, transaction: &str) {
    let lower = text.to_lowercase();
    for value in [LICENSE_KEY, SEALED, SEALED_ENCODED, transaction] {
        assert!(!lower.contains(&value.to_lowercase()), "{what}: {text}");
    }
}

/// The error and the warning an element gives are logged with the License
/// Key, the sealed result and the transaction left out, wherever the element
/// is in the pipeline, and stay its own in the flow data. The Resource Key it
/// masked stays masked.
#[test]
fn what_is_logged_about_any_element_leaves_out_what_the_engine_sends() {
    let _serial = start();
    for layout in ["after", "before", "beside", "beside, first"] {
        for told in [Told::Returned, Told::Added, Told::Warned] {
            for suppress in [true, false] {
                let case = format!("{layout}, {told:?}, suppress {suppress}");
                let engine = engine();
                let (id, transaction) = page(&engine);
                let given = text_of_all(&transaction);
                let other = Arc::new(Other {
                    text: given.clone(),
                    told,
                    filter: EvidenceKeyFilterWhitelist::default(),
                });
                let builder = Pipeline::builder().suppress_process_exceptions(suppress);
                let pipeline = match layout {
                    "after" => builder.add_element(engine).add_element(other),
                    "before" => builder.add_element(other).add_element(engine),
                    "beside" => builder
                        .add_parallel_elements([engine as Arc<dyn FlowElement>, other.clone()]),
                    _ => builder
                        .add_parallel_elements([other as Arc<dyn FlowElement>, engine.clone()]),
                }
                .build()
                .unwrap();
                let mut data = sealed_request(&pipeline, &id);
                take_logged();
                let result = data.process();
                assert_eq!(result.is_ok(), suppress, "{case}");

                let logged = take_logged();
                let shown = logged.lines().find(|line| line.contains("mine "));
                match shown {
                    Some(line) => assert!(
                        line.contains(&format!(
                            "mine (hidden), (hidden), (hidden), (hidden), (hidden) and {}",
                            mask(RESOURCE_KEY)
                        )),
                        "{case}: {line}"
                    ),
                    None => panic!("{case}: not logged: {logged}"),
                }
                assert_leaves_out(&case, &logged, &transaction);

                let own = match told {
                    Told::Warned => data.warnings()[0].message.clone(),
                    _ => data
                        .errors()
                        .iter()
                        .map(own_message)
                        .find(|message| message.contains("mine "))
                        .unwrap()
                        .to_owned(),
                };
                assert_eq!(own, given, "{case}");

                // The engine's own error, for the data request that failed.
                let engine_key = "cloud-response";
                let mut found = false;
                for error in data.errors() {
                    if error.element_data_key == engine_key {
                        found = true;
                        for text in [error.source.to_string(), format!("{:?}", error.source)] {
                            assert!(text.contains("no route for"), "{case}: {text}");
                            assert_leaves_out(&case, &text, &transaction);
                        }
                    }
                }
                assert!(found, "{case}: {:?}", data.errors());

                // The error returned is a message of the pipeline's own, and
                // is read once the flow data is gone.
                drop(data);
                if let Err(error) = result {
                    for text in [error.to_string(), format!("{error:?}")] {
                        assert_eq!(text.contains("mine (hidden)"), told == Told::Returned);
                        assert_leaves_out(&case, &text, &transaction);
                    }
                }
            }
        }
    }
}

/// What a write after processing says is the same.
#[test]
fn a_write_after_processing_leaves_out_what_the_engine_sends() {
    let _serial = start();
    let engine = engine();
    let pipeline = Pipeline::builder()
        .add_element(engine.clone())
        .suppress_process_exceptions(true)
        .build()
        .unwrap();
    for warns in [false, true] {
        let (id, transaction) = page(&engine);
        let given = text_of_all(&transaction);
        let mut data = sealed_request(&pipeline, &id);
        data.process().unwrap();
        let payload = catch_unwind(AssertUnwindSafe(|| {
            if warns {
                data.add_warning(given, None);
            } else {
                data.add_error(
                    FlowError::new("own", Error::Pipeline { message: given }),
                    true,
                );
            }
        }))
        .unwrap_err();
        let said = payload.downcast_ref::<String>().unwrap();
        assert!(said.contains("mine (hidden)"), "{said}");
        assert_leaves_out("the panic", said, &transaction);
    }
    assert_leaves_out("the log", &take_logged(), SEALED);
}

/// With no cloud request engine, the derived engine leaves out each sealed
/// result and transaction in the evidence, wherever it is in the pipeline.
#[test]
fn a_log_entry_with_no_request_engine_leaves_out_what_the_evidence_holds() {
    let _serial = start();
    for layout in ["after", "before", "beside"] {
        let other = Arc::new(Other {
            text: format!("mine {SEALED}, {SEALED_ENCODED}, a-transaction-1234, a-challenge-1234"),
            told: Told::Returned,
            filter: EvidenceKeyFilterWhitelist::default(),
        });
        let derived = Arc::new(DerivedCloudEngine::builder().build().unwrap());
        let builder = Pipeline::builder().suppress_process_exceptions(true);
        let pipeline = match layout {
            "after" => builder.add_element(derived).add_element(other),
            "before" => builder.add_element(other).add_element(derived),
            _ => builder.add_parallel_elements([derived as Arc<dyn FlowElement>, other]),
        }
        .build()
        .unwrap();
        let evidence = Evidence::builder()
            .add(SEALED_RESULT_EVIDENCE, SEALED)
            .add("query.Transaction", "a-transaction-1234")
            .add("header.challenge", "a-challenge-1234")
            .build();
        take_logged();
        pipeline.create_flow_data_with(evidence).process().unwrap();
        let logged = take_logged();
        assert!(
            logged.contains("mine (hidden), (hidden), (hidden), (hidden)"),
            "{layout}: {logged}"
        );
    }
}

/// The places of the License Key are found first, so a sealed result that
/// overlaps it changes nothing, with a derived engine before the request
/// engine too.
#[test]
fn a_log_entry_is_the_same_for_every_sealed_result_that_overlaps_the_license_key() {
    let _serial = start();
    let other = Arc::new(Other {
        text: format!("mine {LICENSE_KEY} here"),
        told: Told::Returned,
        filter: EvidenceKeyFilterWhitelist::default(),
    });
    let pipeline = Pipeline::builder()
        .add_element(other)
        .add_element(Arc::new(DerivedCloudEngine::builder().build().unwrap()))
        .add_element(engine())
        .suppress_process_exceptions(true)
        .build()
        .unwrap();
    for count in 1..=LICENSE_KEY.len() {
        let evidence = Evidence::builder()
            .add(
                SEALED_RESULT_EVIDENCE,
                format!("mine {}", &LICENSE_KEY[..count]),
            )
            .build();
        take_logged();
        pipeline.create_flow_data_with(evidence).process().unwrap();
        let logged = take_logged();
        assert!(logged.contains("mine (hidden) here"), "{logged}");
    }
}

/// A sealed result an element replaced is left out as the one in its place
/// is, under any prefix.
#[test]
fn a_log_entry_leaves_out_each_sealed_result_the_flow_data_was_given() {
    /// Puts another value in place of the sealed result, and fails.
    struct Replaces(EvidenceKeyFilterWhitelist);
    impl FlowElement for Replaces {
        fn process(&self, data: &mut FlowData) -> Result<()> {
            data.add_evidence(SEALED_RESULT_EVIDENCE, "another-sealed-result");
            Err(Error::Pipeline {
                message: format!("mine {SEALED}, another-sealed-result, from-a-cookie"),
            })
        }
        fn data_key(&self) -> &str {
            "own"
        }
        fn evidence_key_filter(&self) -> &dyn EvidenceKeyFilter {
            &self.0
        }
        fn properties(&self) -> &[PropertyMetaData] {
            &[]
        }
    }
    let _serial = start();
    let pipeline = Pipeline::builder()
        .add_element(Arc::new(Replaces(EvidenceKeyFilterWhitelist::default())))
        .add_element(engine())
        .suppress_process_exceptions(true)
        .build()
        .unwrap();
    let evidence = Evidence::builder()
        .add(SEALED_RESULT_EVIDENCE, SEALED)
        .add("cookie.humanconfidence", "from-a-cookie")
        .build();
    pipeline.create_flow_data_with(evidence).process().unwrap();
    let logged = take_logged();
    assert!(
        logged.contains("mine (hidden), (hidden), (hidden)"),
        "{logged}"
    );
}

/// Why the transaction kept for a page is not sent.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Unsent {
    NoLicenseKey,
    Recovering,
    NoDiscovery,
}

/// A client no request of which completes.
struct Unreachable;

impl CloudHttpClient for Unreachable {
    fn send(&self, _request: &CloudHttpRequest) -> std::result::Result<CloudHttpResponse, String> {
        Err("no route".to_owned())
    }
}

/// The transaction kept for the page is left out whether or not the engine
/// sends it, and wherever the element is.
#[test]
fn a_log_entry_leaves_out_a_transaction_that_is_not_sent() {
    let _serial = start();
    for unsent in [
        Unsent::NoLicenseKey,
        Unsent::Recovering,
        Unsent::NoDiscovery,
    ] {
        for engine_first in [false, true] {
            let case = format!("{unsent:?}, engine first {engine_first}");
            let builder = CloudRequestEngine::builder()
                .resource_key(RESOURCE_KEY)
                .endpoint("https://cloud.example.test/api/v4/")
                .failures_to_enter_recovery(1);
            let engine = Arc::new(
                match unsent {
                    Unsent::NoLicenseKey => builder.http_client(Arc::new(Failing)),
                    Unsent::Recovering => builder
                        .license_key(LICENSE_KEY)
                        .http_client(Arc::new(Failing)),
                    Unsent::NoDiscovery => builder
                        .license_key(LICENSE_KEY)
                        .failures_to_enter_recovery(100)
                        .http_client(Arc::new(Unreachable)),
                }
                .build()
                .unwrap(),
            );
            if unsent == Unsent::Recovering {
                // Its one request fails, which starts the recovery period.
                let alone = Pipeline::builder()
                    .add_element(engine.clone())
                    .suppress_process_exceptions(true)
                    .build()
                    .unwrap();
                alone.create_flow_data().process().unwrap();
            }
            let (id, transaction) = page(&engine);
            let other = Arc::new(Other {
                text: format!("mine {SEALED} and {transaction}"),
                told: Told::Returned,
                filter: EvidenceKeyFilterWhitelist::default(),
            });
            let builder = Pipeline::builder().suppress_process_exceptions(true);
            let pipeline = if engine_first {
                builder.add_element(engine).add_element(other)
            } else {
                builder.add_element(other).add_element(engine)
            }
            .build()
            .unwrap();
            take_logged();
            let mut data = sealed_request(&pipeline, &id);
            data.process().unwrap();
            let logged = take_logged();
            assert!(
                logged.contains("mine (hidden) and (hidden)"),
                "{case}: {logged}"
            );
            assert_leaves_out(&case, &logged, &transaction);
        }
    }
}

/// A transaction the request came with is left out too, under either name, in
/// any letter case and with any prefix.
#[test]
fn a_log_entry_leaves_out_a_transaction_the_request_came_with() {
    let _serial = start();
    let other = Arc::new(Other {
        text: "mine from-the-request here".to_owned(),
        told: Told::Returned,
        filter: EvidenceKeyFilterWhitelist::default(),
    });
    let pipeline = Pipeline::builder()
        .add_element(other)
        .add_element(engine())
        .suppress_process_exceptions(true)
        .build()
        .unwrap();
    for key in [
        "query.transaction",
        "query.Transaction",
        "cookie.TRANSACTION",
        "header.challenge",
        "Query.Challenge",
        "transaction",
    ] {
        take_logged();
        let evidence = Evidence::builder().add(key, "from-the-request").build();
        pipeline.create_flow_data_with(evidence).process().unwrap();
        let logged = take_logged();
        assert!(logged.contains("mine (hidden) here"), "{key}: {logged}");
    }
}

/// The engine's step has each message as its element gave it, so a value is
/// found whole where part of it has the shape of a key, or where it follows
/// the name of a key.
#[test]
fn a_log_entry_leaves_out_a_value_with_the_shape_of_a_key_in_it() {
    const HOLDS_A_KEY_SHAPE: &str = "sealed/AQabcdefghijklmnop+end";
    const SHORT_KEY: &str = "Ab1";
    let _serial = start();
    let cases = [
        (
            None,
            HOLDS_A_KEY_SHAPE,
            format!("mine {HOLDS_A_KEY_SHAPE} here"),
            "mine (hidden) here",
        ),
        (
            Some(SHORT_KEY),
            SEALED,
            format!("mine license={SHORT_KEY}&b=1 here"),
            "mine license=(hidden)&b=1 here",
        ),
    ];
    for (license_key, sealed, text, expected) in cases {
        for suppress in [false, true] {
            let mut builder = CloudRequestEngine::builder()
                .resource_key(RESOURCE_KEY)
                .endpoint("https://cloud.example.test/api/v4/")
                .http_client(Arc::new(Failing));
            if let Some(key) = license_key {
                builder = builder.license_key(key);
            }
            let pipeline = Pipeline::builder()
                .add_element(Arc::new(Other {
                    text: text.clone(),
                    told: Told::Returned,
                    filter: EvidenceKeyFilterWhitelist::default(),
                }))
                .add_element(Arc::new(builder.build().unwrap()))
                .suppress_process_exceptions(suppress)
                .build()
                .unwrap();
            let evidence = Evidence::builder()
                .add(SEALED_RESULT_EVIDENCE, sealed)
                .build();
            let mut data = pipeline.create_flow_data_with(evidence);
            take_logged();
            let result = data.process();
            let logged = take_logged();
            assert!(logged.contains(expected), "{logged}");
            if let Err(error) = result {
                assert!(error.to_string().contains(expected), "{error}");
            }

            let message = text.clone();
            let payload = catch_unwind(AssertUnwindSafe(|| {
                data.add_error(FlowError::new("own", Error::Pipeline { message }), true);
            }))
            .unwrap_err();
            let said = payload.downcast_ref::<String>().unwrap();
            assert!(said.contains(expected), "{said}");
        }
    }
}

/// Two engines with keys of their own leave out the License Key, and the
/// page's transaction, of both before the values of the request, and keep both
/// Resource Keys masked, whichever is first.
#[test]
fn a_log_entry_leaves_out_the_values_of_every_engine_in_either_order() {
    const SECOND_LICENSE_KEY: &str = "Hq5wRt6JnZ";
    const SECOND_RESOURCE_KEY: &str = "AQ-ALSO-NOT-A-KEY-1111";
    let _serial = start();
    for second_first in [false, true] {
        let second = Arc::new(
            CloudRequestEngine::builder()
                .resource_key(SECOND_RESOURCE_KEY)
                .license_key(SECOND_LICENSE_KEY)
                .endpoint("https://cloud.example.test/api/v4/")
                .http_client(Arc::new(Failing))
                .build()
                .unwrap(),
        );
        let (id, transaction) = page(&second);
        let (one, two) = if second_first {
            (second, engine())
        } else {
            (engine(), second)
        };
        let resource_keys = format!("{} {}", mask(RESOURCE_KEY), mask(SECOND_RESOURCE_KEY));
        let pipeline = Pipeline::builder()
            .add_element(Arc::new(Other {
                text: format!(
                    "mine {LICENSE_KEY}, {SECOND_LICENSE_KEY}, {transaction}, {resource_keys}"
                ),
                told: Told::Returned,
                filter: EvidenceKeyFilterWhitelist::default(),
            }))
            .add_element(one)
            .add_element(two)
            .suppress_process_exceptions(true)
            .build()
            .unwrap();
        // One character of the second License Key, and of the transaction.
        let evidence = Evidence::builder()
            .add(PAGE_EVIDENCE, id)
            .add("query.transaction", "q")
            .build();
        take_logged();
        pipeline.create_flow_data_with(evidence).process().unwrap();
        let logged = take_logged();
        assert!(
            logged.contains(&format!(
                "mine (hidden), (hidden), (hidden), {resource_keys}"
            )),
            "second first {second_first}: {logged}"
        );
    }
}

/// The warning about evidence that clashes gives the keys alone, and leaves a
/// value the engine sends out of a key too.
#[test]
fn a_conflict_warning_gives_the_keys_with_no_value_in_them() {
    let _serial = start();
    let pipeline = Pipeline::builder()
        .add_element(engine())
        .suppress_process_exceptions(true)
        .build()
        .unwrap();
    let evidence = Evidence::builder()
        .add(SEALED_RESULT_EVIDENCE, SEALED)
        .add("query.transaction", "a-transaction-1234")
        .add("header.51d_other", format!("a {SEALED}"))
        .add("cookie.51d_other", "b a-transaction-1234")
        .add("header.51d_a-transaction-1234", "first")
        .add("cookie.51d_a-transaction-1234", "second")
        .build();
    pipeline.create_flow_data_with(evidence).process().unwrap();
    let logged = take_logged();
    for expected in [
        "'header.51d_other' evidence conflicts with 'cookie.51d_other'",
        "'header.51d_(hidden)' evidence conflicts with 'cookie.51d_(hidden)'",
    ] {
        assert!(logged.contains(expected), "{logged}");
    }
    assert_leaves_out("the log", &logged, "a-transaction-1234");
}

/// The warning about evidence that clashes leaves out the values of the whole
/// evidence, and the transaction kept for the page, where the engine sends
/// none of them.
#[test]
fn a_conflict_warning_leaves_out_the_values_the_engine_does_not_send() {
    let _serial = start();
    let engine = Arc::new(
        CloudRequestEngine::builder()
            .resource_key(RESOURCE_KEY)
            .endpoint("https://cloud.example.test/api/v4/")
            .http_client(Arc::new(Failing))
            .build()
            .unwrap(),
    );
    let (id, kept) = page(&engine);
    let pipeline = Pipeline::builder()
        .add_element(engine)
        .suppress_process_exceptions(true)
        .build()
        .unwrap();
    for value in [SEALED, "a-transaction-1234", kept.as_str()] {
        let evidence = Evidence::builder()
            .add(SEALED_RESULT_EVIDENCE, SEALED)
            .add(PAGE_EVIDENCE, id.as_str())
            .add("query.transaction", "a-transaction-1234")
            .add("header.51d_x", value)
            .add("cookie.51d_x", value)
            .build();
        take_logged();
        pipeline.create_flow_data_with(evidence).process().unwrap();
        let logged = take_logged();
        let warning = logged
            .lines()
            .find(|line| line.contains("evidence conflicts with"))
            .unwrap_or_else(|| panic!("no warning: {logged}"));
        assert!(warning.contains("'header.51d_x'"), "{warning}");
        assert!(warning.contains("'cookie.51d_x'"), "{warning}");
        assert!(!warning.contains(value), "{warning}");
    }
}

/// The value of a `license` parameter is found before any value of the
/// request is left out, whether or not an engine is configured with it.
#[test]
fn a_license_parameter_value_is_left_out_whole_for_every_transaction() {
    let _serial = start();
    for derived_alone in [false, true] {
        for suppress in [false, true] {
            let answering: Arc<dyn FlowElement> = if derived_alone {
                Arc::new(DerivedCloudEngine::builder().build().unwrap())
            } else {
                engine()
            };
            let pipeline = Pipeline::builder()
                .add_element(Arc::new(Other {
                    text: "mine license=TESTKEY1234 here".to_owned(),
                    told: Told::Returned,
                    filter: EvidenceKeyFilterWhitelist::default(),
                }))
                .add_element(answering)
                .suppress_process_exceptions(suppress)
                .build()
                .unwrap();
            for transaction in ["e", "license", "=", "T"] {
                let case = format!("derived alone {derived_alone}, {transaction}");
                let expected = format!(
                    "{}(hidden){}",
                    "mine license=".replace(transaction, "(hidden)"),
                    " here".replace(transaction, "(hidden)")
                );
                let evidence = Evidence::builder()
                    .add("query.transaction", transaction)
                    .build();
                take_logged();
                let result = pipeline.create_flow_data_with(evidence).process();
                let logged = take_logged();
                assert!(logged.contains(&expected), "{case}: {logged}");
                assert_eq!(result.is_ok(), suppress, "{case}");
                if let Err(error) = result {
                    assert!(error.to_string().contains(&expected), "{case}: {error}");
                }
            }
        }
    }
}

/// The transaction any engine keeps for the page the request names is left
/// out whole, whichever engine is first and whatever the request came with.
/// The page needs no sealed result for it, and the transaction stays kept.
#[test]
fn a_log_entry_leaves_out_the_transaction_any_engine_keeps_for_the_page() {
    /// Keeps the transactions of the data requests, and answers as
    /// [`Failing`] does.
    #[derive(Default)]
    struct Recording(Mutex<Vec<String>>);
    impl CloudHttpClient for Recording {
        fn send(
            &self,
            request: &CloudHttpRequest,
        ) -> std::result::Result<CloudHttpResponse, String> {
            let sent = request
                .form
                .iter()
                .filter(|(name, _)| name == "transaction");
            self.0
                .lock()
                .unwrap()
                .extend(sent.map(|(_, value)| value.clone()));
            Failing.send(request)
        }
    }
    let _serial = start();
    for page_of_first in [true, false] {
        let clients = [(); 2].map(|()| Arc::new(Recording::default()));
        let engines: Vec<Arc<CloudRequestEngine>> = [LICENSE_KEY, "Hq5wRt6JnZ"]
            .into_iter()
            .zip(&clients)
            .map(|(key, client)| {
                let mut builder = CloudRequestEngine::builder()
                    .resource_key(RESOURCE_KEY)
                    .license_key(key)
                    .endpoint("https://cloud.example.test/api/v4/")
                    .failures_to_enter_recovery(100)
                    .http_client(client.clone());
                Arc::new(builder.build().unwrap())
            })
            .collect();
        let of = usize::from(!page_of_first);
        let (id, transaction) = page(&engines[of]);
        let pipeline = Pipeline::builder()
            .add_element(Arc::new(Other {
                text: format!("mine {transaction} here"),
                told: Told::Returned,
                filter: EvidenceKeyFilterWhitelist::default(),
            }))
            .add_element(engines[0].clone())
            .add_element(engines[1].clone())
            .suppress_process_exceptions(true)
            .build()
            .unwrap();
        // The first two characters of the transaction.
        let evidence = Evidence::builder()
            .add(PAGE_EVIDENCE, id.as_str())
            .add("query.transaction", "AQ")
            .add("cookie.challenge", "AQ")
            .build();
        take_logged();
        pipeline.create_flow_data_with(evidence).process().unwrap();
        let logged = take_logged();
        assert!(
            logged.contains("mine (hidden) here"),
            "page of first {page_of_first}: {logged}"
        );
        let sent = std::mem::take(&mut *clients[of].0.lock().unwrap());
        assert!(!sent.contains(&transaction), "{sent:?}");

        // Still kept, so an engine sends it with the page's sealed result.
        let alone = Pipeline::builder()
            .add_element(engines[of].clone())
            .suppress_process_exceptions(true)
            .build()
            .unwrap();
        sealed_request(&alone, &id).process().unwrap();
        assert_eq!(*clients[of].0.lock().unwrap(), [transaction]);
    }
}
