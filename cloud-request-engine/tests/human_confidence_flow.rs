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

//! The sealed Human Confidence result in a flow data's json call, as the
//! specification's required tests list them, against an in-process client.

use std::sync::{Arc, Mutex};

use std::future::Future;

use fiftyone_cloud_request_engine::{
    human_confidence, AsyncCloudHttpClient, Cache, CloudEngineState, CloudHttpClient,
    CloudHttpRequest, CloudHttpResponse, CloudRequestEngine, CloudRequestEngineBuilder,
    EvidenceKeyEntry, HumanConfidence, HumanConfidenceSource, HumanConfidenceTransactions,
    LicensedProducts, LocalBoxFuture, LruCache, PAGE_EVIDENCE, SEALED_RESULT_EVIDENCE,
};
use fiftyone_pipeline_core::{
    Evidence, EvidenceKeyFilter, EvidenceKeyFilterWhitelist, FlowData, FlowElement, Pipeline,
    PropertyMetaData,
};
use fiftyone_pipeline_engines::AspectPropertyValue;

const ENDPOINT: &str = "https://cloud.example.test/api/v4/";
const RESOURCE_KEY: &str = "test-resource-key";
const LICENSE_KEY: &str = "LK-0123456789-WXYZ";
const SEALED: &str = "c2VhbGVkLXJlc3VsdC1mb3ItdGhpcy1wYWdl";

/// A client that answers the json call with a scripted answer and keeps
/// what it was sent.
struct Cloud {
    answer: Mutex<Result<(u16, String), String>>,
    requests: Mutex<Vec<CloudHttpRequest>>,
}

impl Cloud {
    fn answering(status: u16, body: &str) -> Arc<Self> {
        Arc::new(Self {
            answer: Mutex::new(Ok((status, body.to_owned()))),
            requests: Mutex::new(Vec::new()),
        })
    }

    fn failing() -> Arc<Self> {
        Arc::new(Self {
            answer: Mutex::new(Err("timed out".to_owned())),
            requests: Mutex::new(Vec::new()),
        })
    }

    fn requests(&self) -> Vec<CloudHttpRequest> {
        self.requests.lock().unwrap().clone()
    }
}

impl CloudHttpClient for Cloud {
    fn send(&self, request: &CloudHttpRequest) -> Result<CloudHttpResponse, String> {
        self.requests.lock().unwrap().push(request.clone());
        self.answer
            .lock()
            .unwrap()
            .clone()
            .map(|(status, body)| CloudHttpResponse {
                status,
                body,
                retry_after: None,
            })
    }
}

/// An element that is not a cloud request engine.
struct Other(EvidenceKeyFilterWhitelist);

impl FlowElement for Other {
    fn process(&self, _: &mut FlowData) -> fiftyone_pipeline_core::Result<()> {
        Ok(())
    }

    fn data_key(&self) -> &str {
        "other"
    }

    fn evidence_key_filter(&self) -> &dyn EvidenceKeyFilter {
        &self.0
    }

    fn properties(&self) -> &[PropertyMetaData] {
        &[]
    }
}

fn state() -> CloudEngineState {
    CloudEngineState {
        evidence_keys: [
            "header.user-agent",
            SEALED_RESULT_EVIDENCE,
            "query.transaction",
        ]
        .into_iter()
        .map(|key| EvidenceKeyEntry {
            key: key.to_owned(),
            order: 0,
        })
        .collect(),
        accessible_properties: LicensedProducts::default(),
    }
}

fn builder(cloud: &Arc<Cloud>) -> CloudRequestEngineBuilder {
    CloudRequestEngine::builder()
        .resource_key(RESOURCE_KEY)
        .endpoint(ENDPOINT)
        .http_client(cloud.clone())
        .set_state(state())
}

fn licensed(cloud: &Arc<Cloud>) -> Arc<CloudRequestEngine> {
    Arc::new(builder(cloud).license_key(LICENSE_KEY).build().unwrap())
}

fn pipeline(engine: &Arc<CloudRequestEngine>) -> Arc<Pipeline> {
    Pipeline::builder()
        .add_element(engine.clone())
        .suppress_process_exceptions(true)
        .build()
        .unwrap()
}

/// Process a flow data with this evidence through the engine.
fn process(engine: &Arc<CloudRequestEngine>, evidence: &[(&str, &str)]) -> FlowData {
    let mut builder = Evidence::builder();
    for (key, value) in evidence {
        builder = builder.add(*key, *value);
    }
    let mut data = pipeline(engine).create_flow_data_with(builder.build());
    let _ = data.process();
    data
}

fn field<'a>(request: &'a CloudHttpRequest, name: &str) -> Vec<&'a str> {
    request
        .form
        .iter()
        .filter(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
        .collect()
}

fn derived(value: &str) -> String {
    derived_from(value, "Active")
}

fn derived_from(value: &str, source: &str) -> String {
    format!(
        r#"{{"derived":{{"humanconfidence":{value},"humanconfidencesource":"{source}"}},"device":{{"ismobile":true}}}}"#
    )
}

// The package's message for each case where a sealed result is not
// redeemed, as the specification words it.
const NOTHING_REDEEMS: &str = "No value: nothing in the Pipeline redeems the sealed result. Add a Cloud Request Engine with a License Key valid for Human Confidence, as the package documentation shows.";
const NO_LICENSE_KEY: &str = "No value: the Cloud Request Engine has no License Key. Give it a License Key valid for Human Confidence.";
const NO_TRANSACTION: &str = "No value: no transaction is kept for this page. Send the sealed result once, with its page id, to the server that served the page.";
const NO_REQUEST: &str = "No value: the Cloud Request Engine made no request, because it is in a recovery period. Try again later.";
const REQUEST_FAILED: &str = "No value: the request to the remote server failed or timed out. Check the connection to the remote server and try again.";
const NOT_COVERED: &str = "No value: the License Key does not cover HumanConfidence. Use a License Key valid for Human Confidence.";
const NO_HUMAN_CONFIDENCE: &str = "No value: the remote server returned no HumanConfidence. Check that the cloud endpoint supports Human Confidence.";
const UNKNOWN_HUMAN_CONFIDENCE: &str = "No value: the remote server returned a HumanConfidence this package does not know. Update the package.";
const NO_SOURCE: &str = "No value: the remote server returned a HumanConfidenceSource this package does not know. Update the package.";

/// The remote server's null reason for a sealed result that expired, as a
/// recorded answer gives it.
const EXPIRED: &str =
    "No value: the sealed result expired. Redeem it within 10 seconds of it being made.";

/// A page the engine issued: its id, and the transaction its script URL
/// carries to the remote server.
fn page(engine: &CloudRequestEngine) -> (String, String) {
    let page = engine.human_confidence_page().unwrap();
    let url = page.script_url(ENDPOINT, RESOURCE_KEY);
    let transaction = url.split("transaction=").nth(1).unwrap().to_owned();
    (page.id().to_owned(), transaction)
}

/// Process the page's sealed result, with any other evidence given.
fn redeem(engine: &Arc<CloudRequestEngine>, page_id: &str, other: &[(&str, &str)]) -> FlowData {
    let mut evidence = vec![(SEALED_RESULT_EVIDENCE, SEALED), (PAGE_EVIDENCE, page_id)];
    evidence.extend_from_slice(other);
    process(engine, &evidence)
}

/// Assert the Properties of a sealed result that was not redeemed: Medium,
/// and no source, with exactly `message`.
fn assert_not_redeemed(data: &FlowData, case: &str, message: &str) {
    let properties = human_confidence(data).expect("the request carries a sealed result");
    assert_eq!(
        properties.human_confidence(),
        HumanConfidence::Medium,
        "{case}"
    );
    assert_eq!(
        properties.human_confidence_source(),
        &AspectPropertyValue::no_value(message),
        "{case}"
    );
}

#[test]
fn a_sealed_result_that_redeems_gives_the_value_and_the_source_the_response_gives() {
    for (word, value) in [
        ("High", HumanConfidence::High),
        ("Medium", HumanConfidence::Medium),
        ("Low", HumanConfidence::Low),
    ] {
        for (name, source) in [
            ("Passive", HumanConfidenceSource::Passive),
            ("Active", HumanConfidenceSource::Active),
        ] {
            let cloud = Cloud::answering(200, &derived_from(&format!("\"{word}\""), name));
            let engine = licensed(&cloud);
            let (id, transaction) = page(&engine);
            let data = redeem(&engine, &id, &[]);
            let properties = human_confidence(&data).unwrap();
            assert_eq!(properties.human_confidence(), value, "{word}");
            assert_eq!(
                properties.human_confidence_source(),
                &AspectPropertyValue::new(source),
                "{word} {name}"
            );
            assert!(data.errors().is_empty());
            let request = &cloud.requests()[0];
            assert_eq!(field(request, "humanconfidence"), [SEALED]);
            assert_eq!(field(request, "transaction"), [transaction.as_str()]);
            assert_eq!(field(request, "license"), [LICENSE_KEY]);
            assert!(
                field(request, "humanconfidencepage").is_empty(),
                "the page id is never sent"
            );
        }
    }
}

#[test]
fn a_null_source_gives_the_remote_servers_reason_and_no_status_property() {
    let cloud = Cloud::answering(
        200,
        &format!(
            r#"{{"derived":{{"humanconfidence":"Medium","humanconfidencesource":null,
            "humanconfidencesourcenullreason":"{EXPIRED}"}}}}"#
        ),
    );
    let engine = licensed(&cloud);
    let (id, _) = page(&engine);
    let data = redeem(&engine, &id, &[]);
    assert_not_redeemed(&data, "expired", EXPIRED);
    assert!(data.errors().is_empty(), "{:?}", data.errors());
    let cloud_data = data.get(CloudRequestEngine::DATA_KEY).unwrap();
    for key in fiftyone_pipeline_core::ElementData::keys(cloud_data) {
        assert!(
            !key.to_ascii_lowercase().contains("redeem")
                && !key.to_ascii_lowercase().contains("status"),
            "no status Property: {key}"
        );
    }
}

#[test]
fn a_request_with_no_sealed_result_is_unchanged() {
    let cloud = Cloud::answering(200, &derived("\"High\""));
    let engine = licensed(&cloud);
    let (id, _) = page(&engine);
    let data = process(
        &engine,
        &[
            ("header.user-agent", "agent"),
            ("query.transaction", "the-page-sent-this"),
            (PAGE_EVIDENCE, &id),
        ],
    );
    assert_eq!(human_confidence(&data), None);
    let request = &cloud.requests()[0];
    assert!(field(request, "values").is_empty(), "nothing is added");
    assert_eq!(field(request, "transaction"), ["the-page-sent-this"]);
    assert!(field(request, "humanconfidencepage").is_empty());
}

#[test]
fn a_sealed_result_under_any_other_key_is_not_sent_nor_is_a_transaction() {
    for other in [
        "header.humanconfidence",
        "cookie.HumanConfidence",
        "server.humanconfidence",
        "humanconfidence",
    ] {
        let cloud = Cloud::answering(200, &derived("\"High\""));
        let engine = licensed(&cloud);
        let (id, _) = page(&engine);
        let data = process(
            &engine,
            &[
                (other, SEALED),
                (PAGE_EVIDENCE, &id),
                ("query.transaction", "from-the-page"),
                ("header.transaction", "from-a-header"),
                ("cookie.challenge", "from-a-cookie"),
            ],
        );
        assert_eq!(human_confidence(&data), None, "{other}");
        assert!(data.errors().is_empty(), "{other}");
        let request = &cloud.requests()[0];
        for name in ["humanconfidence", "transaction", "challenge"] {
            assert!(field(request, name).is_empty(), "{other}: {request:?}");
        }
    }
}

#[test]
fn a_sealed_result_no_element_accepts_is_left_out_and_its_transaction_kept() {
    let cloud = Cloud::answering(200, &derived("\"High\""));
    let transactions = Arc::new(HumanConfidenceTransactions::default());
    let mut listing_none = state();
    listing_none.evidence_keys.truncate(1);
    let engine = |state: CloudEngineState| {
        Arc::new(
            builder(&cloud)
                .set_state(state)
                .license_key(LICENSE_KEY)
                .human_confidence_transactions(transactions.clone())
                .build()
                .unwrap(),
        )
    };
    let refusing = engine(listing_none);
    let (id, transaction) = page(&refusing);
    let data = redeem(&refusing, &id, &[("header.transaction", "from-a-header")]);
    assert_not_redeemed(&data, "not accepted", NOTHING_REDEEMS);
    for name in ["humanconfidence", "transaction", "challenge"] {
        assert!(field(&cloud.requests()[0], name).is_empty(), "{name}");
    }

    redeem(&engine(state()), &id, &[]);
    assert_eq!(field(&cloud.requests()[1], "transaction"), [transaction]);
}

/// The reason is the same where the request is not answered, being one that
/// failed and then one a recovery period held back.
#[test]
fn a_sealed_result_no_element_accepts_gives_the_same_reason_unanswered() {
    let cloud = Cloud::failing();
    let mut listing_none = state();
    listing_none.evidence_keys.truncate(1);
    let engine = Arc::new(
        builder(&cloud)
            .set_state(listing_none)
            .license_key(LICENSE_KEY)
            .failures_to_enter_recovery(1)
            .build()
            .unwrap(),
    );
    for case in ["a failed request", "a recovery period"] {
        let (id, _) = page(&engine);
        let data = redeem(&engine, &id, &[]);
        assert_not_redeemed(&data, case, NOTHING_REDEEMS);
        assert_eq!(cloud.requests().len(), 1, "{case}");
    }
}

#[test]
fn a_request_with_a_sealed_result_under_another_key_is_never_cached() {
    let cloud = Cloud::answering(200, r#"{"device":{"ismobile":true}}"#);
    let cache: Arc<LruCache<String, String>> = Arc::new(LruCache::new(10, 1));
    // A service that lists the header among the evidence it accepts.
    let mut accepting = state();
    accepting.evidence_keys.push(EvidenceKeyEntry {
        key: "header.humanconfidence".to_owned(),
        order: 1,
    });
    let engine = Arc::new(
        builder(&cloud)
            .set_state(accepting)
            .license_key(LICENSE_KEY)
            .cache(cache.clone())
            .build()
            .unwrap(),
    );
    let stray = [
        ("header.user-agent", "agent"),
        ("header.humanconfidence", SEALED),
    ];
    process(&engine, &stray);
    process(&engine, &stray[..1]);
    assert_eq!(cloud.requests().len(), 2, "the first is not stored");
    process(&engine, &stray);
    assert_eq!(cloud.requests().len(), 3, "nor is another served");
    process(&engine, &stray[..1]);
    assert_eq!(cloud.requests().len(), 3, "the second is stored");
}

#[test]
fn an_empty_human_confidence_changes_nothing() {
    let cloud = Cloud::answering(200, &derived("\"High\""));
    let engine = licensed(&cloud);
    let data = process(
        &engine,
        &[
            (SEALED_RESULT_EVIDENCE, ""),
            ("header.humanconfidence", ""),
            ("query.transaction", "from-the-page"),
        ],
    );
    assert_eq!(human_confidence(&data), None);
    assert_eq!(
        field(&cloud.requests()[0], "transaction"),
        ["from-the-page"]
    );
}

#[test]
fn a_blank_human_confidence_is_not_a_sealed_result() {
    for blank in [" ", "\t "] {
        let cloud = Cloud::answering(200, &derived("\"Low\""));
        let engine = licensed(&cloud);
        let (id, transaction) = page(&engine);

        // The same request with no sealed result, to compare against.
        let none = process(
            &engine,
            &[("header.user-agent", "agent"), (PAGE_EVIDENCE, &id)],
        );
        let data = process(
            &engine,
            &[
                ("header.user-agent", "agent"),
                (SEALED_RESULT_EVIDENCE, blank),
                (PAGE_EVIDENCE, &id),
            ],
        );
        assert_eq!(human_confidence(&none), None, "{blank:?}");
        assert_eq!(human_confidence(&data), None, "{blank:?}");
        let requests = cloud.requests();
        assert_eq!(
            requests[1].form, requests[0].form,
            "{blank:?}: the call is the one a request with no sealed result makes"
        );
        assert!(
            field(&requests[1], "humanconfidence").is_empty(),
            "{blank:?}: not sent"
        );
        assert!(field(&requests[1], "transaction").is_empty(), "{blank:?}");

        // The page's transaction is still kept, so its real sealed result
        // redeems with it.
        let data = redeem(&engine, &id, &[("header.user-agent", "agent")]);
        let request = &cloud.requests()[2];
        assert_eq!(field(request, "humanconfidence"), [SEALED], "{blank:?}");
        assert_eq!(
            field(request, "transaction"),
            [transaction.as_str()],
            "{blank:?}"
        );
        let properties = human_confidence(&data).expect("a sealed result");
        assert_eq!(properties.human_confidence(), HumanConfidence::Low);
        assert_eq!(
            properties.human_confidence_source(),
            &AspectPropertyValue::new(HumanConfidenceSource::Active)
        );
    }
}

#[test]
fn each_case_where_the_sealed_result_is_not_redeemed_gives_medium_and_no_source() {
    let answers: Vec<(&str, Arc<Cloud>, &str)> = vec![
        (
            "the request fails or times out",
            Cloud::failing(),
            REQUEST_FAILED,
        ),
        (
            "a 500",
            Cloud::answering(500, r#"{"errors":["down"]}"#),
            REQUEST_FAILED,
        ),
        (
            "errors say the credential does not cover it",
            Cloud::answering(
                200,
                r#"{"errors":["HumanConfidence is not covered by this License Key."]}"#,
            ),
            NOT_COVERED,
        ),
        (
            "no derived member",
            Cloud::answering(200, r#"{"device":{}}"#),
            NO_HUMAN_CONFIDENCE,
        ),
        (
            "no humanconfidence",
            Cloud::answering(200, r#"{"derived":{}}"#),
            NO_HUMAN_CONFIDENCE,
        ),
        (
            "a null value",
            Cloud::answering(200, &derived("null")),
            UNKNOWN_HUMAN_CONFIDENCE,
        ),
        (
            "Unknown",
            Cloud::answering(200, &derived("\"Unknown\"")),
            UNKNOWN_HUMAN_CONFIDENCE,
        ),
        (
            "another word",
            Cloud::answering(200, &derived("\"high\"")),
            UNKNOWN_HUMAN_CONFIDENCE,
        ),
        (
            "a value that is not a string",
            Cloud::answering(200, &derived("3")),
            UNKNOWN_HUMAN_CONFIDENCE,
        ),
        (
            "a value not High, Medium or Low and a source not Passive or Active",
            Cloud::answering(200, &derived_from("\"Unknown\"", "Unknown")),
            UNKNOWN_HUMAN_CONFIDENCE,
        ),
        (
            "a source other than Passive or Active",
            Cloud::answering(200, &derived_from("\"High\"", "passive")),
            NO_SOURCE,
        ),
        (
            "no source and no null reason",
            Cloud::answering(200, r#"{"derived":{"humanconfidence":"High"}}"#),
            NO_SOURCE,
        ),
    ];
    for (case, cloud, reason) in answers {
        let engine = licensed(&cloud);
        let (id, _) = page(&engine);
        let data = redeem(&engine, &id, &[]);
        let errors = data.errors().len();
        assert_not_redeemed(&data, case, reason);
        human_confidence(&data);
        assert_eq!(
            data.errors().len(),
            errors,
            "{case}: the read adds no error"
        );
        assert!(errors <= 1, "{case}: a failure is recorded once at most");
    }

    // No cloud request engine in the Pipeline.
    let other = Pipeline::builder()
        .add_element(Arc::new(Other(EvidenceKeyFilterWhitelist::new(Vec::<
            String,
        >::new(
        )))))
        .build()
        .unwrap();
    let mut data = other.create_flow_data_with(
        Evidence::builder()
            .add(SEALED_RESULT_EVIDENCE, SEALED)
            .build(),
    );
    data.process().unwrap();
    assert_not_redeemed(&data, "no cloud request engine", NOTHING_REDEEMS);

    // A Cloud Request Engine in the Pipeline whose answer the flow data
    // doesn't hold yet, as an element before the engine reads it.
    let cloud = Cloud::answering(200, &derived("\"High\""));
    let engine = licensed(&cloud);
    let (id, _) = page(&engine);
    let unprocessed = pipeline(&engine).create_flow_data_with(
        Evidence::builder()
            .add(SEALED_RESULT_EVIDENCE, SEALED)
            .add(PAGE_EVIDENCE, id.as_str())
            .build(),
    );
    assert_not_redeemed(
        &unprocessed,
        "no answer from the engine yet",
        NOTHING_REDEEMS,
    );
    assert!(cloud.requests().is_empty(), "the read makes no request");

    // An engine with no License Key, which leaves the sealed result out.
    let cloud = Cloud::answering(200, &derived("\"High\""));
    let engine = Arc::new(builder(&cloud).build().unwrap());
    let (id, _) = page(&engine);
    let data = redeem(&engine, &id, &[]);
    assert_not_redeemed(&data, "no License Key", NO_LICENSE_KEY);
    assert!(field(&cloud.requests()[0], "humanconfidence").is_empty());

    // No transaction kept for the page: none issued, an id the engine never
    // gave, or one used already. The sealed result is not sent.
    let cloud = Cloud::answering(200, &derived("\"High\""));
    let engine = licensed(&cloud);
    let (used, _) = page(&engine);
    redeem(&engine, &used, &[]);
    for (case, data) in [
        (
            "no page named",
            process(&engine, &[(SEALED_RESULT_EVIDENCE, SEALED)]),
        ),
        ("an unknown page", redeem(&engine, "not-a-page", &[])),
        ("a page already redeemed", redeem(&engine, &used, &[])),
        (
            "a transaction from the request only",
            process(
                &engine,
                &[
                    (SEALED_RESULT_EVIDENCE, SEALED),
                    ("query.transaction", "from-the-page"),
                ],
            ),
        ),
    ] {
        assert_not_redeemed(&data, case, NO_TRANSACTION);
    }
    for request in &cloud.requests()[1..] {
        assert!(field(request, "humanconfidence").is_empty(), "{request:?}");
        assert!(field(request, "transaction").is_empty(), "{request:?}");
    }

    // No request for the flow data, as in a recovery period.
    let cloud = Cloud::failing();
    let engine = Arc::new(
        builder(&cloud)
            .license_key(LICENSE_KEY)
            .failures_to_enter_recovery(1)
            .build()
            .unwrap(),
    );
    process(&engine, &[("header.user-agent", "agent")]);
    *cloud.answer.lock().unwrap() = Ok((200, derived("\"High\"")));
    let (id, _) = page(&engine);
    let data = redeem(&engine, &id, &[]);
    assert_eq!(
        cloud.requests().len(),
        1,
        "the recovery period holds it back"
    );
    assert_not_redeemed(&data, "recovery period", NO_REQUEST);

    // Where more than one case is true, the first in the list gives the
    // message: no transaction kept comes before no request made.
    let data = redeem(&engine, "not-a-page", &[]);
    assert_eq!(cloud.requests().len(), 1, "still held back");
    assert_not_redeemed(&data, "no transaction in a recovery period", NO_TRANSACTION);

    // And no License Key comes before no request made.
    let cloud = Cloud::failing();
    let engine = Arc::new(
        builder(&cloud)
            .failures_to_enter_recovery(1)
            .build()
            .unwrap(),
    );
    process(&engine, &[("header.user-agent", "agent")]);
    let (id, _) = page(&engine);
    let data = redeem(&engine, &id, &[]);
    assert_eq!(
        cloud.requests().len(),
        1,
        "the recovery period holds it back"
    );
    assert_not_redeemed(&data, "no License Key in a recovery period", NO_LICENSE_KEY);
}

#[test]
fn a_failed_discovery_request_before_the_json_call_is_a_failed_request() {
    // Built with no saved state and no recovery period, so each process
    // retries discovery, which fails.
    let cloud = Cloud::failing();
    let engine = Arc::new(
        CloudRequestEngine::builder()
            .resource_key(RESOURCE_KEY)
            .license_key(LICENSE_KEY)
            .endpoint(ENDPOINT)
            .http_client(cloud.clone())
            .recovery_seconds(0.0)
            .build()
            .unwrap(),
    );
    let (id, _) = page(&engine);
    let before = cloud.requests().len();
    let data = redeem(&engine, &id, &[]);
    assert!(cloud.requests().len() > before, "discovery was retried");
    assert_not_redeemed(&data, "a failed discovery request", REQUEST_FAILED);

    // No transaction kept still comes first.
    let data = redeem(&engine, "not-a-page", &[]);
    assert_not_redeemed(
        &data,
        "no transaction and a failed discovery",
        NO_TRANSACTION,
    );
}

#[test]
fn discovery_held_back_by_a_recovery_period_is_no_request_made() {
    // The two failed discovery requests at build open the recovery period.
    let cloud = Cloud::failing();
    let engine = Arc::new(
        CloudRequestEngine::builder()
            .resource_key(RESOURCE_KEY)
            .license_key(LICENSE_KEY)
            .endpoint(ENDPOINT)
            .http_client(cloud.clone())
            .failures_to_enter_recovery(1)
            .build()
            .unwrap(),
    );
    let (id, _) = page(&engine);
    let before = cloud.requests().len();
    let data = redeem(&engine, &id, &[]);
    assert_eq!(
        cloud.requests().len(),
        before,
        "the recovery period holds it back"
    );
    assert_not_redeemed(&data, "discovery in a recovery period", NO_REQUEST);
}

#[test]
fn two_reads_for_one_request_make_one_request() {
    let cloud = Cloud::answering(200, &derived("\"Low\""));
    let engine = licensed(&cloud);
    let (id, _) = page(&engine);
    let data = redeem(&engine, &id, &[]);
    let first = human_confidence(&data);
    let second = human_confidence(&data);
    assert_eq!(first, second);
    assert_eq!(first.unwrap().human_confidence(), HumanConfidence::Low);
    assert_eq!(cloud.requests().len(), 1);
}

#[test]
fn a_request_with_a_sealed_result_is_neither_stored_in_nor_served_from_the_cache() {
    let cloud = Cloud::answering(200, &derived("\"High\""));
    let cache: Arc<LruCache<String, String>> = Arc::new(LruCache::new(10, 1));
    let engine = Arc::new(
        builder(&cloud)
            .license_key(LICENSE_KEY)
            .cache(cache.clone())
            .build()
            .unwrap(),
    );
    let (id, _) = page(&engine);
    redeem(&engine, &id, &[("header.user-agent", "agent")]);
    assert_eq!(cache.len(), 0, "nothing is stored");

    // A stored answer for the same accepted evidence is not served either.
    process(&engine, &[("header.user-agent", "agent")]);
    assert_eq!(cache.len(), 1);
    let (id, _) = page(&engine);
    redeem(&engine, &id, &[("header.user-agent", "agent")]);
    assert_eq!(
        cloud.requests().len(),
        3,
        "every sealed result goes to the cloud"
    );
}

#[test]
fn the_call_holds_one_transaction_being_the_one_kept_for_the_page() {
    let cloud = Cloud::answering(200, &derived("\"High\""));
    let engine = licensed(&cloud);
    let (id, transaction) = page(&engine);
    redeem(
        &engine,
        &id,
        &[
            ("query.transaction", "forged"),
            ("header.Transaction", "forged"),
            ("cookie.challenge", "forged"),
            ("query.CHALLENGE", "forged"),
        ],
    );
    let request = &cloud.requests()[0];
    assert_eq!(field(request, "transaction"), [transaction.as_str()]);
    assert!(field(request, "challenge").is_empty());
}

#[test]
fn each_page_keeps_its_own_transaction() {
    // Two tabs: the older page still redeems after the newer one is served.
    let cloud = Cloud::answering(200, &derived("\"High\""));
    let engine = licensed(&cloud);
    let (older, older_transaction) = page(&engine);
    let (newer, newer_transaction) = page(&engine);
    assert_ne!(older, newer);
    assert_ne!(older_transaction, newer_transaction);
    redeem(&engine, &older, &[]);
    redeem(&engine, &newer, &[]);
    let sent: Vec<String> = cloud
        .requests()
        .iter()
        .map(|request| field(request, "transaction")[0].to_owned())
        .collect();
    assert_eq!(sent, [older_transaction, newer_transaction]);
}

#[test]
fn a_store_shared_with_the_server_issues_the_pages_the_engine_redeems() {
    let cloud = Cloud::answering(200, &derived("\"High\""));
    let transactions = Arc::new(HumanConfidenceTransactions::default());
    let engine = Arc::new(
        builder(&cloud)
            .license_key(LICENSE_KEY)
            .human_confidence_transactions(transactions.clone())
            .build()
            .unwrap(),
    );
    let page = transactions.issue().unwrap();
    let data = redeem(&engine, page.id(), &[]);
    assert_eq!(
        human_confidence(&data).unwrap().human_confidence(),
        HumanConfidence::High
    );
    let url = page.script_url(ENDPOINT, RESOURCE_KEY);
    assert!(url.ends_with(field(&cloud.requests()[0], "transaction")[0]));
}

/// The same client, awaited, as on a host that can only await.
struct AsyncCloud(Arc<Cloud>);

impl AsyncCloudHttpClient for AsyncCloud {
    fn send<'a>(
        &'a self,
        request: &'a CloudHttpRequest,
    ) -> LocalBoxFuture<'a, Result<CloudHttpResponse, String>> {
        Box::pin(async move { self.0.send(request) })
    }
}

#[test]
fn a_sealed_result_redeems_through_fetch_on_an_asynchronous_client() {
    let cloud = Cloud::answering(200, &derived("\"Low\""));
    let engine = Arc::new(
        CloudRequestEngine::builder()
            .resource_key(RESOURCE_KEY)
            .license_key(LICENSE_KEY)
            .endpoint(ENDPOINT)
            .async_http_client(Arc::new(AsyncCloud(cloud.clone())))
            .set_state(state())
            .build()
            .unwrap(),
    );
    let (id, transaction) = page(&engine);
    let mut data = pipeline(&engine).create_flow_data_with(
        Evidence::builder()
            .add(SEALED_RESULT_EVIDENCE, SEALED)
            .add(PAGE_EVIDENCE, id.as_str())
            .build(),
    );
    {
        let mut fetch = std::pin::pin!(engine.fetch(&mut data));
        let waker = std::task::Waker::noop();
        while fetch
            .as_mut()
            .poll(&mut std::task::Context::from_waker(waker))
            .is_pending()
        {}
    }
    data.process().unwrap();
    assert_eq!(
        human_confidence(&data).unwrap().human_confidence(),
        HumanConfidence::Low
    );
    assert_eq!(
        field(&cloud.requests()[0], "transaction"),
        [transaction.as_str()]
    );
}

#[test]
fn an_asynchronous_client_processed_without_fetch_is_a_failed_request() {
    // No recovery period: processing alone can't make the request.
    let cloud = Cloud::answering(200, &derived("\"Low\""));
    let engine = Arc::new(
        CloudRequestEngine::builder()
            .resource_key(RESOURCE_KEY)
            .license_key(LICENSE_KEY)
            .endpoint(ENDPOINT)
            .async_http_client(Arc::new(AsyncCloud(cloud.clone())))
            .set_state(state())
            .build()
            .unwrap(),
    );
    let (id, _) = page(&engine);
    let data = redeem(&engine, &id, &[]);
    assert!(cloud.requests().is_empty(), "no request was made");
    assert!(!data.errors().is_empty(), "the engine records why");
    assert_not_redeemed(&data, "processed without fetch", REQUEST_FAILED);
}

/// The reason is also the same where the call is never made.
#[test]
fn a_sealed_result_no_element_accepts_gives_the_same_reason_without_fetch() {
    let cloud = Cloud::answering(200, &derived("\"Low\""));
    let mut listing_none = state();
    listing_none.evidence_keys.truncate(1);
    let engine = Arc::new(
        CloudRequestEngine::builder()
            .resource_key(RESOURCE_KEY)
            .license_key(LICENSE_KEY)
            .endpoint(ENDPOINT)
            .async_http_client(Arc::new(AsyncCloud(cloud.clone())))
            .set_state(listing_none)
            .build()
            .unwrap(),
    );
    let (id, _) = page(&engine);
    let data = redeem(&engine, &id, &[]);
    assert!(cloud.requests().is_empty(), "no request was made");
    assert_not_redeemed(&data, "processed without fetch", NOTHING_REDEEMS);
}

#[test]
fn the_license_key_is_never_taken_from_evidence() {
    let cloud = Cloud::answering(200, &derived("\"High\""));
    let engine = licensed(&cloud);
    let (id, _) = page(&engine);
    redeem(
        &engine,
        &id,
        &[
            ("query.license", "from-the-page"),
            ("query.licence", "from-the-page"),
        ],
    );
    let request = &cloud.requests()[0];
    assert_eq!(field(request, "license"), [LICENSE_KEY]);
    assert!(field(request, "licence").is_empty());
}

#[test]
fn derived_human_confidence_is_added_but_not_reported_missing() {
    let cloud = Cloud::answering(200, r#"{"device":{"ismobile":true}}"#);
    let engine = Arc::new(
        builder(&cloud)
            .license_key(LICENSE_KEY)
            .values(["device.ismobile"])
            .build()
            .unwrap(),
    );
    let (id, _) = page(&engine);
    let data = redeem(&engine, &id, &[]);
    assert_eq!(
        field(&cloud.requests()[0], "values"),
        ["device.ismobile,derived.HumanConfidence,derived.HumanConfidenceSource"]
    );
    let warnings = data
        .get(CloudRequestEngine::DATA_KEY)
        .unwrap()
        .warnings()
        .join(" ");
    assert!(
        !warnings.to_ascii_lowercase().contains("humanconfidence"),
        "the added name is not reported: {warnings}"
    );

    // A name the list already holds is not added again.
    let cloud = Cloud::answering(200, &derived("\"High\""));
    let engine = Arc::new(
        builder(&cloud)
            .license_key(LICENSE_KEY)
            .values(["Derived.HumanConfidence"])
            .build()
            .unwrap(),
    );
    let (id, _) = page(&engine);
    redeem(&engine, &id, &[]);
    assert_eq!(
        field(&cloud.requests()[0], "values"),
        ["Derived.HumanConfidence,derived.HumanConfidenceSource"]
    );
    let cloud = Cloud::answering(200, &derived("\"High\""));
    let engine = Arc::new(
        builder(&cloud)
            .license_key(LICENSE_KEY)
            .values(["derived.humanconfidencesource", "derived.humanconfidence"])
            .build()
            .unwrap(),
    );
    let (id, _) = page(&engine);
    redeem(&engine, &id, &[]);
    assert_eq!(
        field(&cloud.requests()[0], "values"),
        ["derived.humanconfidencesource,derived.humanconfidence"]
    );
}

#[test]
fn the_added_source_is_not_reported_missing() {
    // The response leaves out HumanConfidenceSource, which the configured
    // list does not name, so nothing is reported.
    let cloud = Cloud::answering(
        200,
        r#"{"device":{"ismobile":true},"derived":{"humanconfidence":"High"}}"#,
    );
    let engine = Arc::new(
        builder(&cloud)
            .license_key(LICENSE_KEY)
            .values(["device.ismobile", "derived.HumanConfidence"])
            .build()
            .unwrap(),
    );
    let (id, _) = page(&engine);
    let data = redeem(&engine, &id, &[]);
    let warnings = data
        .get(CloudRequestEngine::DATA_KEY)
        .unwrap()
        .warnings()
        .join(" ");
    assert!(
        !warnings
            .to_ascii_lowercase()
            .contains("humanconfidencesource"),
        "the added name is not reported: {warnings}"
    );
}

/// Fail where `text` holds any run of four characters of `secret`, so a
/// value kept in part fails as well as one kept whole.
fn assert_no_part(text: &str, secret: &str) {
    assert_no_run(text, secret, 4);
}

/// As [`assert_no_part`] for a random value, with runs of 10, and without its
/// last 4 characters after a `*`, as a masked value is written.
fn assert_no_part_of_random(text: &str, value: &str) {
    assert_no_run(text, value, 10);
    let masked = format!("*{}", &value[value.len() - 4..]);
    assert!(!text.contains(&masked), "'{masked}' is in: {text}");
}

fn assert_no_run(text: &str, secret: &str, length: usize) {
    let characters: Vec<char> = secret.chars().collect();
    for part in characters.windows(length) {
        let part: String = part.iter().collect();
        assert!(!text.contains(&part), "'{part}' of a secret is in: {text}");
    }
}

/// Every record logged at any level, from any crate.
static LOGGED: Mutex<Vec<String>> = Mutex::new(Vec::new());

struct Recorder;

impl log::Log for Recorder {
    fn enabled(&self, _: &log::Metadata) -> bool {
        true
    }

    fn log(&self, record: &log::Record) {
        LOGGED.lock().unwrap().push(record.args().to_string());
    }

    fn flush(&self) {}
}

static RECORDER: Recorder = Recorder;

#[test]
fn no_log_entry_or_warning_holds_the_sealed_result_the_license_key_or_the_transaction() {
    let _ = log::set_logger(&RECORDER);
    log::set_max_level(log::LevelFilter::Trace);
    // The service repeats everything it was sent in its warnings.
    let cloud = Cloud::answering(200, "");
    let engine = licensed(&cloud);
    let (id, transaction) = page(&engine);
    *cloud.answer.lock().unwrap() = Ok((
        200,
        format!(
            r#"{{"derived":{{"humanconfidence":"High"}},"warnings":["saw {SEALED} {LICENSE_KEY} {transaction}"]}}"#
        ),
    ));
    let data = redeem(&engine, &id, &[]);
    let warnings = data
        .get(CloudRequestEngine::DATA_KEY)
        .unwrap()
        .warnings()
        .join(" ");
    let expected = "saw (hidden) (hidden) (hidden)";
    assert_eq!(warnings, expected);
    let logged = logged_with("saw");
    assert!(!logged.is_empty(), "the warning is logged");
    for record in logged {
        assert!(record.ends_with(expected), "{record}");
    }
    let everything = LOGGED.lock().unwrap().join("\n");
    for text in [&everything, &warnings] {
        assert_no_part(text, SEALED);
        assert_no_part(text, LICENSE_KEY);
        assert_no_part_of_random(text, &transaction);
    }
}

#[test]
fn no_error_message_holds_the_sealed_result_the_license_key_or_the_transaction() {
    let cloud = Cloud::answering(200, "");
    let engine = licensed(&cloud);
    let (id, transaction) = page(&engine);
    // The service repeats everything it was sent in its errors.
    *cloud.answer.lock().unwrap() = Ok((
        400,
        format!(r#"{{"errors":["bad {SEALED} {LICENSE_KEY} {transaction}"]}}"#),
    ));
    let data = redeem(&engine, &id, &[]);
    assert!(!data.errors().is_empty(), "the failure is recorded");
    for error in data.errors() {
        let message = format!("{error:?}");
        assert!(
            message.contains("bad (hidden) (hidden) (hidden)\""),
            "{message}"
        );
        assert_no_part(&message, SEALED);
        assert_no_part(&message, LICENSE_KEY);
        assert_no_part_of_random(&message, &transaction);
    }
}

/// A null reason is given without the sealed result and the transaction the
/// request sent. The Properties, and a reason that holds neither, stay as
/// they came.
#[test]
fn a_null_reason_leaves_out_the_sealed_result_and_the_transaction() {
    let cloud = Cloud::answering(200, "");
    let engine = licensed(&cloud);
    let (id, transaction) = page(&engine);
    let answer = |hidden: bool| {
        let (sealed, transaction) = match hidden {
            true => ("(hidden)", "(hidden)"),
            false => (SEALED, transaction.as_str()),
        };
        let escaped = if hidden {
            sealed.to_owned()
        } else {
            percent_encoded(sealed)
        };
        format!(
            r#"{{"derived":{{"humanconfidence":"High","humanconfidencesource":null,
            "humanconfidencesourcenullreason":"Not with {sealed} or {transaction}."}},
            "device":{{"a":null,"aNullReason":"Not with {escaped}.","number":1.50,
            "b":null,"bnullreason":"{EXPIRED}","name":"Is {SEALED}",
            "nullreasons":"Is {SEALED}",
            "nullvaluereasons":{{"c":"Not with {sealed}.","d":["{transaction}",null]}},
            "e":{{"f":"Is {SEALED}"}},"list":[{{"gnullreason":"{sealed}"}},"Is {SEALED}"]}},
            "ip":[{{"NullValueReasons":{{}}}},[{{"h":"Is {SEALED}"}}]],
            "other":{{"nullValueReasons":"Is {SEALED}","i":{{"j":"Is {SEALED}"}}}}}}"#
        )
    };
    *cloud.answer.lock().unwrap() = Ok((200, answer(false)));
    let data = redeem(&engine, &id, &[]);
    let cloud = data.get(CloudRequestEngine::DATA_KEY).unwrap();
    assert_eq!(cloud.json_response(), Some(answer(true).as_str()));
}

/// A null reason leaves out what a log entry about the request does, with no
/// sealed result redeemed too. A request that carries such a value is neither
/// served from the cache nor stored in it, whichever request is first, and one
/// that carries none is.
#[test]
fn a_request_with_a_value_left_out_of_its_reasons_is_never_cached() {
    let transactions = Arc::new(HumanConfidenceTransactions::default());
    for value_first in [true, false] {
        for case in [
            "query.transaction",
            "header.challenge",
            "header.humanconfidence",
            PAGE_EVIDENCE,
        ] {
            let page = transactions.issue().unwrap();
            let url = page.script_url(ENDPOINT, RESOURCE_KEY);
            let (given, held) = match case {
                PAGE_EVIDENCE => (page.id(), url.split("transaction=").nth(1).unwrap()),
                _ => ("a-value-1234", "a-value-1234"),
            };
            let answer = |shown: &str| {
                format!(
                    r#"{{"device":{{"a":null,"anullreason":"Not with {shown}.","b":"{held}"}}}}"#
                )
            };
            let cloud = Cloud::answering(200, &answer(held));
            let cache: Arc<LruCache<String, String>> = Arc::new(LruCache::new(10, 1));
            let engine = builder(&cloud)
                .cache(cache)
                .human_confidence_transactions(transactions.clone())
                .build();
            let engine = Arc::new(engine.unwrap());
            let mut asked = 0;
            for with_value in [value_first, !value_first, value_first, !value_first] {
                let evidence: &[(&str, &str)] = match with_value {
                    true => &[(case, given)],
                    false => &[],
                };
                let stored = !with_value && asked > usize::from(value_first);
                let data = process(&engine, evidence);
                let json = data.get(CloudRequestEngine::DATA_KEY).unwrap();
                let shown = if with_value { "(hidden)" } else { held };
                assert_eq!(json.json_response(), Some(answer(shown).as_str()), "{case}");
                asked += usize::from(!stored);
                assert_eq!(cloud.requests().len(), asked, "{case}, {value_first}");
            }
            assert_eq!(asked, 3, "{case}");
        }
    }
}

/// A null reason leaves out the License Key of every engine in the pipeline,
/// found whole beside a request value that is a piece of it.
#[test]
fn a_null_reason_leaves_out_the_license_key_of_every_engine() {
    const SECOND_KEY: &str = "Hq5wRt6JnZ";
    let answer = format!(
        r#"{{"device":{{"a":null,"anullreason":"Not with {LICENSE_KEY} or {SECOND_KEY}."}}}}"#
    );
    let first = licensed(&Cloud::answering(200, &answer));
    let mut second = builder(&Cloud::answering(200, &answer)).license_key(SECOND_KEY);
    let pipeline = Pipeline::builder()
        .add_element(first)
        .add_element(Arc::new(second.build().unwrap()))
        .build()
        .unwrap();
    let evidence = Evidence::builder().add("query.transaction", "Z").build();
    let mut data = pipeline.create_flow_data_with(evidence);
    data.process().unwrap();
    let cloud = data.get(CloudRequestEngine::DATA_KEY).unwrap();
    assert_eq!(
        cloud.json_response(),
        Some(r#"{"device":{"a":null,"anullreason":"Not with (hidden) or (hidden)."}}"#)
    );
}

/// A null reason served from the cache leaves out the License Key of every
/// engine in the pipeline.
#[test]
fn a_stored_null_reason_leaves_out_the_license_key_of_every_engine() {
    const SECOND_KEY: &str = "Hq5wRt6JnZ";
    let answer =
        |shown: &str| format!(r#"{{"device":{{"a":null,"anullreason":"Not with {shown}."}}}}"#);
    let cloud = Cloud::answering(200, &answer(SECOND_KEY));
    let cache: Arc<LruCache<String, String>> = Arc::new(LruCache::new(10, 1));
    let engine = Arc::new(builder(&cloud).cache(cache).build().unwrap());
    process(&engine, &[]);

    let mut second = builder(&Cloud::answering(503, "")).license_key(SECOND_KEY);
    let pipeline = Pipeline::builder()
        .add_element(engine)
        .add_element(Arc::new(second.build().unwrap()))
        .suppress_process_exceptions(true)
        .build()
        .unwrap();
    let mut data = pipeline.create_flow_data();
    data.process().unwrap();
    assert_eq!(cloud.requests().len(), 1, "served from the cache");
    let cloud = data.get(CloudRequestEngine::DATA_KEY).unwrap();
    assert_eq!(cloud.json_response(), Some(answer("(hidden)").as_str()));
}

#[test]
fn a_long_error_body_cut_short_keeps_no_part_of_a_secret() {
    for which in 0..3 {
        for at in [990, 995, 999] {
            let cloud = Cloud::answering(200, "");
            let engine = licensed(&cloud);
            let (id, transaction) = page(&engine);
            let secret = [SEALED, LICENSE_KEY, transaction.as_str()][which].to_owned();
            // JSON with data and no errors list, under a failing status, long
            // enough to be cut, with the value across the point it is cut.
            let body = format!(r#"{{"a":"{}{secret}"}}"#, "x".repeat(at - 6));
            *cloud.answer.lock().unwrap() = Ok((502, body));
            let data = redeem(&engine, &id, &[]);
            assert!(!data.errors().is_empty(), "the failure is recorded");
            for error in data.errors() {
                let message = format!("{error:?}");
                assert!(message.contains("xxxx"), "the body is quoted: {message}");
                // The placeholder can be cut too, and starts as no value does.
                assert!(message.contains("x("), "{message}");
                match which {
                    2 => assert_no_part_of_random(&message, &secret),
                    _ => assert_no_part(&message, &secret),
                }
            }
        }
    }
}

/// A sealed result with the shape of a key, which the shape rules find, and
/// with characters a URL encodes.
const KEY_SHAPED_SEALED: &str = "AQsealed+result/0123456789==";

/// `value` percent-encoded, as a URL carries it.
fn percent_encoded(value: &str) -> String {
    value
        .bytes()
        .map(|byte| {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
                (byte as char).to_string()
            } else {
                format!("%{byte:02X}")
            }
        })
        .collect()
}

/// `word`, then each secret as it is, as the value of a credential
/// parameter, and percent-encoded as a parameter's value and a route's key,
/// being forms the shape rules mask to their last four characters.
fn repeating(word: &str, secrets: &[&str]) -> String {
    let mut text = word.to_owned();
    for secret in secrets {
        let encoded = percent_encoded(secret);
        text.push_str(&format!(
            " {secret} license={secret} resource={encoded} /key/{encoded}"
        ));
    }
    text
}

/// Each logged record that holds `word`.
fn logged_with(word: &str) -> Vec<String> {
    LOGGED
        .lock()
        .unwrap()
        .iter()
        .filter(|record| record.contains(word))
        .cloned()
        .collect()
}

#[test]
fn a_success_answer_s_warning_and_error_keep_no_part_of_a_secret() {
    let _ = log::set_logger(&RECORDER);
    log::set_max_level(log::LevelFilter::Trace);
    let cloud = Cloud::answering(200, "");
    let engine = licensed(&cloud);
    let (id, transaction) = page(&engine);
    let secrets = [KEY_SHAPED_SEALED, LICENSE_KEY, transaction.as_str()];
    // The service repeats everything it was sent, in a warning and in an
    // error inside a 200 answer.
    *cloud.answer.lock().unwrap() = Ok((
        200,
        serde_json::json!({
            "derived": {"humanconfidence": "High"},
            "warnings": [repeating("noticed", &secrets)],
            "errors": [repeating("refused", &secrets)],
        })
        .to_string(),
    ));
    let data = process(
        &engine,
        &[
            (SEALED_RESULT_EVIDENCE, KEY_SHAPED_SEALED),
            (PAGE_EVIDENCE, &id),
        ],
    );
    let request = &cloud.requests()[0];
    assert_eq!(field(request, "humanconfidence"), [KEY_SHAPED_SEALED]);
    assert_eq!(field(request, "transaction"), [transaction.as_str()]);

    let warnings = logged_with("noticed").join("\n");
    assert!(!warnings.is_empty(), "the warning is logged");
    let errors: Vec<String> = data.errors().iter().map(|e| format!("{e:?}")).collect();
    let errors = errors.join("\n");
    assert!(
        errors.contains("refused"),
        "the error is recorded: {errors}"
    );
    for (word, text) in [("noticed", &warnings), ("refused", &errors)] {
        let hidden = " (hidden) license=(hidden) resource=(hidden) /key/(hidden)";
        let expected = format!("{word}{}", hidden.repeat(secrets.len()));
        assert!(text.contains(&expected), "{text}");
        for secret in [KEY_SHAPED_SEALED, LICENSE_KEY] {
            assert_no_part(text, secret);
            assert_no_part(text, &percent_encoded(secret));
        }
        assert_no_part_of_random(text, &transaction);
    }
}

#[test]
fn a_cached_answer_s_warning_keeps_no_part_of_the_license_key() {
    let _ = log::set_logger(&RECORDER);
    log::set_max_level(log::LevelFilter::Trace);
    let cloud = Cloud::answering(
        200,
        &serde_json::json!({
            "device": {"ismobile": true},
            "warnings": [repeating("remembered", &[LICENSE_KEY])],
        })
        .to_string(),
    );
    let cache: Arc<LruCache<String, String>> = Arc::new(LruCache::new(10, 1));
    let engine = Arc::new(
        builder(&cloud)
            .license_key(LICENSE_KEY)
            .cache(cache)
            .build()
            .unwrap(),
    );
    process(&engine, &[("header.user-agent", "remembered")]);
    process(&engine, &[("header.user-agent", "remembered")]);
    assert_eq!(cloud.requests().len(), 1, "the second is from the cache");
    let warnings = logged_with("remembered");
    assert_eq!(warnings.len(), 2, "logged live and from the cache");
    for form in [LICENSE_KEY.to_owned(), percent_encoded(LICENSE_KEY)] {
        assert_no_part(&warnings.join("\n"), &form);
    }
}

#[test]
fn a_conflict_warning_holds_no_part_of_a_sealed_result_or_a_transaction() {
    let _ = log::set_logger(&RECORDER);
    log::set_max_level(log::LevelFilter::Trace);
    const FORGED: &str = "QQ-FORGED-0001";
    let cloud = Cloud::answering(200, &derived("\"High\""));
    let engine = licensed(&cloud);
    let (id, _) = page(&engine);
    redeem(
        &engine,
        &id,
        &[
            ("header.humanconfidence", "from-a-header"),
            ("cookie.humanconfidence", "from-a-cookie"),
            ("header.e", "first"),
            ("server.e", "second"),
            ("query.transaction", FORGED),
            ("header.transaction", "from-a-header"),
            ("cookie.transaction", "from-a-cookie"),
        ],
    );
    let logged = LOGGED.lock().unwrap().join("\n");
    assert!(logged.contains("conflicts with"), "{logged}");
    assert_no_part(&logged, SEALED);
    assert_no_part(&logged, FORGED);
}
