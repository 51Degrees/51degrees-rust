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

//! A request that carries a Web Bot Auth signature is a crawler's, whether or
//! not the signature verifies, so the element sets device detection's
//! IsCrawler True and Human Confidence gives Low. A request carrying none is
//! left as device detection found it.

use fiftyone_agent_signature_test_helpers as common;

use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use fiftyone_agent_signature::constants::*;
use fiftyone_agent_signature::{AgentSignatureElement, AgentSignatureElementBuilder};
use fiftyone_derived_properties::{
    BuiltInScript, DerivedPropertyElement, DERIVED_DEFAULT_ELEMENT_DATA_KEY,
};
use fiftyone_device_detection_shared::{DeviceDataBase, DEVICE_DATA_KEY};
use fiftyone_pipeline_core::{
    ElementData, Evidence, EvidenceKeyFilter, EvidenceKeyFilterWhitelist, FlowData, FlowElement,
    MapElementData, Pipeline, PropertyMetaData, PropertyValue, PropertyValueType, Result, TypedKey,
};

use common::*;

/// A desktop Chrome on Windows user agent, which device detection gives as
/// no crawler.
const DESKTOP_CHROME: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
     (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36";

/// The request line the signatures in these tests are checked against.
const REQUEST_LINE: [(&str, &str); 3] = [
    ("server.request-method", "GET"),
    ("server.request-path", "/articles/rust"),
    ("server.request-query", ""),
];

/// The properties Human Confidence reads from device detection, with the
/// values device detection gives a desktop Chrome whose page has run the
/// 51Degrees JavaScript, in view and with no web driver, so Human
/// Confidence gives High when nothing says it is a crawler.
fn desktop_chrome() -> DeviceDataBase {
    DeviceDataBase::new()
        .set("IsCrawler", false)
        .set("IsHeadless", false)
        .set("HasWebDriver", "False")
        .set("IsVisible", "True")
        .set("BrowserReleaseYear", 2026i64)
        .set("BrowserReleaseAge", 1i64)
        .set("BrowserPreviewYear", 2026i64)
        .set("BrowserPreviewAge", 2i64)
}

/// The properties Human Confidence reads from IP intelligence, for an
/// address a person is likely to use.
fn broadband() -> MapElementData {
    MapElementData::new()
        .set("HumanProbability", 9i64)
        .set("ConnectionType", "Broadband")
}

/// An element that adds the data `make` gives, standing in for device
/// detection or IP intelligence. It holds the function rather than the data,
/// because an element is shared between threads and device data is not.
struct Supplies<T: ElementData> {
    key: TypedKey<T>,
    make: fn() -> T,
    filter: EvidenceKeyFilterWhitelist,
    properties: Vec<PropertyMetaData>,
}

impl<T: ElementData> Supplies<T> {
    fn new(key: TypedKey<T>, make: fn() -> T) -> Self {
        let properties = make()
            .keys()
            .iter()
            .map(|name| PropertyMetaData::new(name, key.name(), PropertyValueType::String))
            .collect();
        Supplies {
            key,
            make,
            filter: EvidenceKeyFilterWhitelist::new(["header.user-agent"]),
            properties,
        }
    }
}

impl<T: ElementData> FlowElement for Supplies<T> {
    fn process(&self, data: &mut FlowData) -> Result<()> {
        data.get_or_add(self.key, self.make)?;
        Ok(())
    }

    fn data_key(&self) -> &str {
        self.key.name()
    }

    fn evidence_key_filter(&self) -> &dyn EvidenceKeyFilter {
        &self.filter
    }

    fn properties(&self) -> &[PropertyMetaData] {
        &self.properties
    }
}

/// Device detection, then the agent signature element with `client`, then
/// IP intelligence and Human Confidence.
fn pipeline(
    client: FakeClient,
    configure: impl FnOnce(AgentSignatureElementBuilder) -> AgentSignatureElementBuilder,
) -> Arc<Pipeline> {
    let element = configure(AgentSignatureElement::builder().set_http_client(Arc::new(client)))
        .build()
        .expect("the element");
    let human_confidence = DerivedPropertyElement::builder()
        .add_built_in(BuiltInScript::HumanConfidence)
        .build()
        .expect("the shipped script is sound");
    Pipeline::builder()
        .add_element(Arc::new(Supplies::new(DEVICE_DATA_KEY, desktop_chrome)))
        .add_element(Arc::new(element))
        .add_element(Arc::new(Supplies::new(
            TypedKey::<MapElementData>::new("ip"),
            broadband,
        )))
        .add_element(Arc::new(human_confidence))
        .build()
        .expect("the pipeline")
}

/// The pipeline with a client that serves the test key's directory.
fn with_test_key() -> Arc<Pipeline> {
    pipeline(
        FakeClient::default().with(
            DIRECTORY_URL,
            FakeResponse::directory(test_key_directory(None)),
        ),
        |builder| builder,
    )
}

/// What a request from a desktop Chrome with `evidence` gives: the agent
/// signature status and reason, device detection's IsCrawler, and
/// HumanConfidence.
struct Result4 {
    status: String,
    reason: String,
    is_crawler: PropertyValue,
    human_confidence: PropertyValue,
}

fn run(pipeline: &Arc<Pipeline>, evidence: &[(&str, &str)]) -> Result4 {
    let mut builder = Evidence::builder().add("header.user-agent", DESKTOP_CHROME);
    for (key, value) in evidence {
        builder = builder.add(key, *value);
    }
    let mut data = pipeline.create_flow_data_with(builder.build());
    data.process().expect("processing");
    let signature = data
        .get(AgentSignatureElement::KEY)
        .expect("the agent signature data");
    let (status, reason) = outcome(signature);
    let is_crawler = data
        .get_str("device")
        .expect("the device data")
        .get("IsCrawler")
        .expect("IsCrawler has a value");
    let human_confidence = data
        .get_str(DERIVED_DEFAULT_ELEMENT_DATA_KEY)
        .expect("the derived data")
        .get("HumanConfidence")
        .expect("HumanConfidence has a value");
    Result4 {
        status,
        reason,
        is_crawler,
        human_confidence,
    }
}

fn signed(signed: &Signed, extra: &[(&str, &str)]) -> Vec<(String, String)> {
    signed_evidence(signed)
        .into_iter()
        .chain(extra.iter().copied())
        .map(|(key, value)| (key.to_owned(), value.to_owned()))
        .collect()
}

fn borrowed(evidence: &[(String, String)]) -> Vec<(&str, &str)> {
    evidence
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect()
}

/// Assert the request was found to carry a Web Bot Auth signature with
/// `status`, so it is a crawler's and Human Confidence gives Low.
fn assert_crawler(result: &Result4, status: &str) {
    assert_eq!(
        result.status, status,
        "the outcome, reason {}",
        result.reason
    );
    assert_eq!(
        result.is_crawler,
        PropertyValue::Bool(true),
        "a request carrying a Web Bot Auth signature is a crawler's whatever its outcome"
    );
    assert_eq!(
        result.human_confidence,
        PropertyValue::String("Low".to_owned()),
        "a crawler gets HumanConfidence Low"
    );
}

/// Assert the request was left as device detection found it.
fn assert_unchanged(result: &Result4) {
    assert_eq!(
        result.is_crawler,
        PropertyValue::Bool(false),
        "device detection's value is kept when no Web Bot Auth signature is carried"
    );
    assert_eq!(
        result.human_confidence,
        PropertyValue::String("High".to_owned()),
        "Human Confidence is as it was without the element"
    );
}

#[test]
fn a_desktop_chrome_with_no_signature_is_unchanged() {
    let result = run(&with_test_key(), &REQUEST_LINE);
    assert_eq!(result.status, STATUS_ABSENT);
    assert_unchanged(&result);
}

#[test]
fn a_verified_signature_makes_a_desktop_chrome_a_crawler() {
    let evidence = signed(&Signer::default().sign(), &REQUEST_LINE);
    assert_crawler(
        &run(&with_test_key(), &borrowed(&evidence)),
        STATUS_VERIFIED,
    );
}

#[test]
fn an_invalid_signature_makes_a_desktop_chrome_a_crawler() {
    // A signature over another path doesn't check out against this request.
    let signer = Signer {
        extra: vec![("\"@path\"".to_owned(), "/articles/other".to_owned())],
        ..Signer::default()
    };
    let evidence = signed(&signer.sign(), &REQUEST_LINE);
    let result = run(&with_test_key(), &borrowed(&evidence));
    assert_eq!(result.reason, REASON_SIGNATURE_MISMATCH);
    assert_crawler(&result, STATUS_INVALID);
}

#[test]
fn an_unverified_signature_makes_a_desktop_chrome_a_crawler() {
    // The agent header is sent, but the signature doesn't cover it, so there
    // is no agent to fetch a key from.
    let signer = Signer {
        agent: None,
        ..Signer::default()
    };
    let evidence = signed(
        &signer.sign(),
        &[(
            "header.signature-agent",
            "agent1=\"https://signature-agent.test\"",
        )],
    );
    let result = run(&with_test_key(), &borrowed(&evidence));
    assert_eq!(result.reason, REASON_NO_AGENT);
    assert_crawler(&result, STATUS_UNVERIFIED);
}

#[test]
fn a_signature_whose_directory_times_out_makes_a_desktop_chrome_a_crawler() {
    let agent = "https://slow-agent.test";
    let directory = "https://slow-agent.test/.well-known/http-message-signatures-directory";
    let mut response = FakeResponse::directory(test_key_directory(None));
    response.delay = Duration::from_millis(1500);
    let pipeline = pipeline(FakeClient::default().with(directory, response), |builder| {
        builder.set_wait_budget(Duration::from_millis(100))
    });
    let signer = Signer {
        agent: Some(agent.to_owned()),
        ..Signer::default()
    };
    let evidence = signed(&signer.sign(), &[]);
    assert_crawler(&run(&pipeline, &borrowed(&evidence)), STATUS_TIMEOUT);
}

#[test]
fn a_signature_with_another_tag_is_not_web_bot_auth() {
    let signer = Signer {
        tag: Some("other".to_owned()),
        ..Signer::default()
    };
    let evidence = signed(&signer.sign(), &[]);
    let result = run(&with_test_key(), &borrowed(&evidence));
    assert_eq!(result.reason, REASON_TAG_MISMATCH);
    assert_unchanged(&result);
}

#[test]
fn a_signature_tagged_with_a_token_is_not_web_bot_auth() {
    let signer = Signer {
        tag_as_token: true,
        ..Signer::default()
    };
    let evidence = signed(&signer.sign(), &[]);
    let result = run(&with_test_key(), &borrowed(&evidence));
    assert_eq!(result.reason, REASON_TAG_MISMATCH);
    assert_unchanged(&result);
}

/// One tagged pair counts whatever other members the two headers hold. The
/// headers here also hold a member that isn't a signature, so the outcome
/// is Invalid Malformed, and the request is still a crawler's.
#[test]
fn a_tagged_pair_counts_whatever_the_other_members_hold() {
    let good = Signer::default().sign();
    for (signature, input) in [
        (
            good.signature.clone(),
            format!("{}, sig2=?1", good.signature_input),
        ),
        (
            format!("{}, sig2=:AAAA:", good.signature),
            good.signature_input.clone(),
        ),
        (
            format!("{}, sig2=?1", good.signature),
            format!("{}, sig2=(\"@authority\")", good.signature_input),
        ),
    ] {
        let request = Signed {
            signature,
            signature_input: input,
            signature_agent: good.signature_agent.clone(),
        };
        let evidence = signed(&request, &[]);
        let result = run(&with_test_key(), &borrowed(&evidence));
        assert_eq!(result.reason, REASON_MALFORMED);
        assert_crawler(&result, STATUS_INVALID);
    }
}

/// Only a `Signature-Input` member that is an Inner List is a signature
/// input, so `sig1=?1;tag="web-bot-auth"`, a bare item, isn't tagged. An
/// Inner List with the tag counts, and one without it doesn't.
#[test]
fn only_an_inner_list_tagged_web_bot_auth_counts() {
    let good = Signer::default().sign();
    let with_input = |input: &str| Signed {
        signature: good.signature.clone(),
        signature_input: input.to_owned(),
        signature_agent: good.signature_agent.clone(),
    };
    let bare = signed(&with_input("sig1=?1;tag=\"web-bot-auth\""), &[]);
    assert_unchanged(&run(&with_test_key(), &borrowed(&bare)));
    let tagged = signed(
        &with_input("sig1=(\"@authority\");tag=\"web-bot-auth\""),
        &[],
    );
    let result = run(&with_test_key(), &borrowed(&tagged));
    assert_eq!(result.reason, REASON_MISSING_PARAMETER);
    assert_crawler(&result, STATUS_INVALID);
    let untagged = signed(&with_input("sig1=(\"@authority\")"), &[]);
    assert_unchanged(&run(&with_test_key(), &borrowed(&untagged)));
}

/// A tagged signature input counts only with a `Signature` member of the
/// same label that is a Byte Sequence, so `sig1=?1` and `sig1=abc` don't.
#[test]
fn a_signature_member_that_is_not_a_byte_sequence_does_not_count() {
    let good = Signer::default().sign();
    for signature in ["sig1=?1", "sig1=abc"] {
        let request = Signed {
            signature: signature.to_owned(),
            signature_input: good.signature_input.clone(),
            signature_agent: good.signature_agent.clone(),
        };
        let evidence = signed(&request, &[]);
        assert_unchanged(&run(&with_test_key(), &borrowed(&evidence)));
    }
}

/// A repeated covered component identifier is Invalid Malformed, and the
/// request still carries a Web Bot Auth signature.
#[test]
fn a_repeated_component_identifier_still_makes_a_crawler() {
    let signer = Signer {
        extra: vec![("\"@authority\"".to_owned(), "example.com".to_owned())],
        ..Signer::default()
    };
    let evidence = signed(&signer.sign(), &[]);
    let result = run(&with_test_key(), &borrowed(&evidence));
    assert_eq!(result.reason, REASON_MALFORMED);
    assert_crawler(&result, STATUS_INVALID);
}

/// A signature base over 64 KB is Unverified BaseTooLarge, and the request
/// still carries a Web Bot Auth signature.
#[test]
fn a_signature_base_over_64_kb_still_makes_a_crawler() {
    let signer = Signer {
        extra: (1..=3000)
            .map(|index| (format!("\"host\";x={index}"), "example.com".to_owned()))
            .collect(),
        ..Signer::default()
    };
    let evidence = signed(&signer.sign(), &[]);
    let result = run(&with_test_key(), &borrowed(&evidence));
    assert_eq!(result.reason, REASON_BASE_TOO_LARGE);
    assert_crawler(&result, STATUS_UNVERIFIED);
}

/// A `Signature-Agent` header that can't be read doesn't matter, so the
/// request still carries a Web Bot Auth signature.
#[test]
fn an_unreadable_signature_agent_still_makes_a_crawler() {
    let good = Signer::default().sign();
    let request = Signed {
        signature_agent: Some("(".to_owned()),
        ..good
    };
    let evidence = signed(&request, &[]);
    let result = run(&with_test_key(), &borrowed(&evidence));
    assert_eq!(result.reason, REASON_MALFORMED);
    assert_crawler(&result, STATUS_INVALID);
}

/// Where forwarded evidence is trusted, a signature under the `query.` keys
/// counts.
#[test]
fn a_trusted_forwarded_signature_makes_a_crawler() {
    let pipeline = pipeline(
        FakeClient::default().with(
            DIRECTORY_URL,
            FakeResponse::directory(test_key_directory(None)),
        ),
        |builder| builder.set_trust_forwarded_evidence(true),
    );
    let signed = Signer::default().sign();
    let mut evidence = vec![
        ("query.signature", signed.signature.as_str()),
        ("query.signature-input", signed.signature_input.as_str()),
        ("query.host", "example.com"),
        ("query.protocol", "https"),
    ];
    if let Some(agent) = &signed.signature_agent {
        evidence.push(("query.signature-agent", agent.as_str()));
    }
    let result = run(&pipeline, &evidence);
    assert_crawler(&result, STATUS_VERIFIED);
}

/// A signature another server passed on is not checked, and says nothing about
/// who sent the request.
#[test]
fn a_signature_that_was_passed_on_is_not_web_bot_auth() {
    let one = Signer::default().sign();
    let evidence = [
        ("query.signature", one.signature.as_str()),
        ("query.signature-input", one.signature_input.as_str()),
        ("header.host", "example.com"),
    ];
    let result = run(&with_test_key(), &evidence);
    assert_eq!(result.status, STATUS_UNVERIFIED);
    assert_eq!(result.reason, REASON_FORWARDED_NOT_TRUSTED);
    assert_unchanged(&result);
}

#[test]
fn one_signature_header_without_the_other_is_not_web_bot_auth() {
    let signed = Signer::default().sign();
    let result = run(
        &with_test_key(),
        &[("header.signature", signed.signature.as_str())],
    );
    assert_eq!(result.reason, REASON_MALFORMED);
    assert_unchanged(&result);
}

/// A signature header with nothing in it but spaces and tabs is read as if
/// it weren't sent (RFC 9651 section 3.2). Two empty lines are joined with a
/// comma, so that value isn't empty and can't be read. No other white space
/// makes a header empty.
#[test]
fn an_empty_signature_header_is_not_web_bot_auth() {
    let good = Signer::default().sign();
    let signature = Some(good.signature.as_str());
    let input = Some(good.signature_input.as_str());
    let absent = (STATUS_ABSENT, REASON_NO_SIGNATURE);
    let malformed = (STATUS_INVALID, REASON_MALFORMED);
    let pipeline = with_test_key();
    let mut outcomes = Vec::new();
    let mut expected = Vec::new();
    for (signature, input, answer) in [
        (Some(""), Some(""), absent),
        (Some(" \t"), Some("\t "), absent),
        (Some(""), None, absent),
        (Some("\t"), None, absent),
        (None, Some(""), absent),
        (None, Some("\t"), absent),
        // The rows from here on hold with or without that rule.
        (Some("\n"), Some("\n"), malformed),
        (Some("\u{b}"), Some("\u{b}"), malformed),
        (Some("\u{a0}"), Some("\u{a0}"), malformed),
        (Some("\u{a0}"), None, malformed),
        (None, Some("\u{a0}"), malformed),
        (Some(""), input, malformed),
        (Some("\t"), input, malformed),
        (signature, Some(""), malformed),
        (signature, Some("\t"), malformed),
        (Some(", "), Some(", "), malformed),
        (Some(", "), Some(""), malformed),
        (Some(", "), None, malformed),
        (Some(", "), input, malformed),
        (Some(""), Some(", "), malformed),
        (None, Some(", "), malformed),
        (signature, Some(", "), malformed),
    ] {
        let mut evidence = Vec::new();
        evidence.extend(signature.map(|value| ("header.signature", value)));
        evidence.extend(input.map(|value| ("header.signature-input", value)));
        let result = run(&pipeline, &evidence);
        assert_unchanged(&result);
        outcomes.push((signature, input, result.status, result.reason));
        expected.push((signature, input, answer.0.to_owned(), answer.1.to_owned()));
    }
    assert_eq!(outcomes, expected);
}

#[test]
fn a_signature_agent_header_alone_is_not_web_bot_auth() {
    let result = run(
        &with_test_key(),
        &[(
            "header.signature-agent",
            "agent1=\"https://signature-agent.test\"",
        )],
    );
    assert_eq!(result.status, STATUS_ABSENT);
    assert_unchanged(&result);
}

#[test]
fn a_pipeline_with_no_device_detection_still_runs_the_element() {
    let element = AgentSignatureElement::builder()
        .set_http_client(Arc::new(FakeClient::default().with(
            DIRECTORY_URL,
            FakeResponse::directory(test_key_directory(None)),
        )))
        .build()
        .expect("the element");
    let pipeline = Pipeline::builder()
        .add_element(Arc::new(element))
        .build()
        .expect("the pipeline");
    let evidence = signed(&Signer::default().sign(), &REQUEST_LINE);
    let mut builder = Evidence::builder();
    for (key, value) in borrowed(&evidence) {
        builder = builder.add(key, value);
    }
    let mut data = pipeline.create_flow_data_with(builder.build());
    data.process()
        .expect("processing with nothing to set IsCrawler in");
    assert!(data.get_str("device").is_none());
    assert_eq!(
        outcome(data.get(AgentSignatureElement::KEY).expect("the data")).0,
        STATUS_VERIFIED
    );
}

/// Keeps the messages written about the device data while the tests run.
struct Recorder;

fn messages() -> &'static Mutex<Vec<(log::Level, String)>> {
    static MESSAGES: OnceLock<Mutex<Vec<(log::Level, String)>>> = OnceLock::new();
    MESSAGES.get_or_init(|| Mutex::new(Vec::new()))
}

impl log::Log for Recorder {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &log::Record<'_>) {
        messages()
            .lock()
            .unwrap()
            .push((record.level(), record.args().to_string()));
    }

    fn flush(&self) {}
}

/// The number of messages written so far at `level` that hold `text`.
fn written(level: log::Level, text: &str) -> usize {
    messages()
        .lock()
        .unwrap()
        .iter()
        .filter(|(at, message)| *at == level && message.contains(text))
        .count()
}

/// A signed request through each layout that puts the element or device
/// detection in a parallel group. Processing gives no error, the element
/// still gives its own properties, and IsCrawler is true only where device
/// detection's data was added before the element and the element is in no
/// group. The build warns of every other layout, and processing writes the
/// one debug message, where the data was added before the element's group.
/// No other test here builds a pipeline with a group, so none writes these
/// messages.
#[test]
fn a_signed_request_in_each_group_layout_gives_no_error() {
    fn device() -> Arc<dyn FlowElement> {
        Arc::new(Supplies::new(DEVICE_DATA_KEY, desktop_chrome))
    }
    fn other() -> Arc<dyn FlowElement> {
        Arc::new(Supplies::new(
            TypedKey::<MapElementData>::new("ip"),
            broadband,
        ))
    }
    fn element() -> Arc<dyn FlowElement> {
        let client = FakeClient::default().with(
            DIRECTORY_URL,
            FakeResponse::directory(test_key_directory(None)),
        );
        Arc::new(
            AgentSignatureElement::builder()
                .set_http_client(Arc::new(client))
                .build()
                .expect("the element"),
        )
    }
    static RECORDER: Recorder = Recorder;
    let _ = log::set_logger(&RECORDER);
    log::set_max_level(log::LevelFilter::Debug);
    let layouts: [(&str, Arc<Pipeline>, bool); 5] = [
        (
            "device detection, then the element in a group",
            Pipeline::builder()
                .add_element(device())
                .add_parallel_elements([element(), other()])
                .build()
                .expect("the pipeline"),
            false,
        ),
        (
            "the two in one group",
            Pipeline::builder()
                .add_parallel_elements([element(), device()])
                .build()
                .expect("the pipeline"),
            false,
        ),
        (
            "the element in a group, then device detection",
            Pipeline::builder()
                .add_parallel_elements([element(), other()])
                .add_element(device())
                .build()
                .expect("the pipeline"),
            false,
        ),
        (
            "the element, then device detection in a group",
            Pipeline::builder()
                .add_element(element())
                .add_parallel_elements([device(), other()])
                .build()
                .expect("the pipeline"),
            false,
        ),
        (
            "device detection in a group, then the element",
            Pipeline::builder()
                .add_parallel_elements([device(), other()])
                .add_element(element())
                .build()
                .expect("the pipeline"),
            true,
        ),
    ];
    assert_eq!(
        written(log::Level::Warn, "member of a parallel group"),
        2,
        "the first two layouts"
    );
    assert_eq!(
        written(log::Level::Warn, "comes after it"),
        2,
        "the next two layouts"
    );
    let evidence = signed(&Signer::default().sign(), &REQUEST_LINE);
    for (layout, pipeline, set) in layouts {
        let mut builder = Evidence::builder().add("header.user-agent", DESKTOP_CHROME);
        for (key, value) in borrowed(&evidence) {
            builder = builder.add(key, value);
        }
        let mut data = pipeline.create_flow_data_with(builder.build());
        data.process()
            .unwrap_or_else(|error| panic!("{layout}: processing gave {error}"));
        assert_eq!(
            outcome(data.get(AgentSignatureElement::KEY).expect("the data")).0,
            STATUS_VERIFIED,
            "{layout}: the element's own properties"
        );
        assert_eq!(
            data.get_str("device")
                .expect("the device data")
                .get("IsCrawler")
                .expect("IsCrawler has a value"),
            PropertyValue::Bool(set),
            "{layout}: IsCrawler"
        );
        // The first layout writes the message, and no later one adds to it.
        assert_eq!(
            written(log::Level::Debug, "IsCrawler was not set"),
            1,
            "{layout}: the debug messages so far"
        );
    }
}
