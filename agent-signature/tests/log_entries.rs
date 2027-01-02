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

//! The log entries about a request's agent, its directory, and its key id, with
//! a cloud request engine in the pipeline. Kept in its own test binary because
//! a logger is installed once for the process.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use fiftyone_agent_signature::constants::*;
use fiftyone_agent_signature::{AgentSignatureElement, HttpClient, HttpRequest, HttpResponse};
use fiftyone_cloud_request_engine::{
    CloudHttpClient, CloudHttpRequest, CloudHttpResponse, CloudRequestEngine, PAGE_EVIDENCE,
    SEALED_RESULT_EVIDENCE,
};
use fiftyone_pipeline_core::{
    Evidence, EvidenceKeyFilter, EvidenceKeyFilterWhitelist, FlowData, FlowElement, Pipeline,
    PropertyMetaData, Result,
};

const LICENSE_KEY: &str = "Lk9+xV2mTz7Rw4PdQ8sB";
const SEALED: &str = "sealed/result+0123456789";
const TRANSACTION: &str = "a-transaction-1234";
/// The most characters of a text that an entry holds.
const LOGGED_CHARACTERS: usize = 200;
const HIDDEN_VALUES: &str = "x=(hidden),(hidden),(hidden),(hidden)";

/// Every record of any thread, as "LEVEL message".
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

/// The records that hold `text`, waiting for as many as `count`.
fn logged(text: &str, count: usize) -> Vec<String> {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let found: Vec<String> = LOGGED
            .lock()
            .unwrap()
            .iter()
            .filter(|record| record.contains(text))
            .cloned()
            .collect();
        if found.len() >= count || Instant::now() > deadline {
            return found;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Answers every request, the data request with nothing in it, and keeps the
/// transactions it was sent.
#[derive(Default)]
struct Cloud(Mutex<Vec<String>>);

impl CloudHttpClient for Cloud {
    fn send(&self, request: &CloudHttpRequest) -> std::result::Result<CloudHttpResponse, String> {
        let sent = request.form.iter().filter(|field| field.0 == "transaction");
        self.0
            .lock()
            .unwrap()
            .extend(sent.map(|field| field.1.clone()));
        let body = if request.url.contains("evidencekeys") {
            r#"["query.humanconfidence"]"#
        } else if request.url.contains("accessibleproperties") {
            r#"{"Products":{}}"#
        } else {
            r#"{"device":{}}"#
        };
        Ok(CloudHttpResponse {
            status: 200,
            body: body.to_owned(),
            retry_after: None,
        })
    }
}

/// How many fetches a site runs at once.
const PLACES: usize = 4;

type Answer = Box<dyn Fn(&str) -> std::result::Result<HttpResponse, String> + Send + Sync>;

/// Answers each address with `answer` once it is released, and keeps the
/// addresses.
struct Agent {
    answer: Answer,
    released: AtomicBool,
    asked: Mutex<Vec<String>>,
}

impl HttpClient for Agent {
    fn get(&self, request: &HttpRequest<'_>) -> std::result::Result<HttpResponse, String> {
        self.asked.lock().unwrap().push(request.url.to_owned());
        while !self.released.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(2));
        }
        (self.answer)(request.url)
    }
}

fn answered(
    url: &str,
    media_type: &str,
    body: String,
) -> std::result::Result<HttpResponse, String> {
    Ok(HttpResponse {
        status: 200,
        url: url.to_owned(),
        headers: vec![("Content-Type".to_owned(), media_type.to_owned())],
        body: body.into_bytes(),
    })
}

/// A pipeline with an agent signature element and a cloud request engine, and
/// a page of the engine.
struct Site {
    pipeline: Arc<Pipeline>,
    cloud: Arc<Cloud>,
    agent: Arc<Agent>,
    page: String,
    /// The License Key, the sealed result, the transaction of the request and
    /// the one kept for its page, as a query string.
    values: String,
}

/// Where the engine is in the pipeline, beside the agent signature element.
#[derive(Clone, Copy, Debug)]
enum Engine {
    Before,
    After,
    /// In a parallel group with an element that does nothing.
    GroupBefore,
    GroupAfter,
    /// In one parallel group with the agent signature element.
    SameGroup,
}

/// An element that does nothing.
#[derive(Default)]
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

impl Site {
    fn new(engine_first: bool, budget: Duration, answer: Answer) -> Self {
        let place = match engine_first {
            true => Engine::Before,
            false => Engine::After,
        };
        Site::placed(place, budget, answer)
    }

    fn placed(place: Engine, budget: Duration, answer: Answer) -> Self {
        let cloud = Arc::new(Cloud::default());
        let engine = Arc::new(
            CloudRequestEngine::builder()
                .resource_key("AQ-NOT-A-REAL-KEY-000000")
                .license_key(LICENSE_KEY)
                .endpoint("https://cloud.example.test/api/v4/")
                .http_client(cloud.clone())
                .build()
                .unwrap(),
        );
        // The first page whose transaction starts as a Resource Key does.
        // One in 4,096 does, so this many always have one.
        let (page, kept) = (0..200_000)
            .find_map(|_| {
                let page = engine.human_confidence_page().unwrap();
                let url = page.script_url("https://cloud.example.test/api/v4/", "key");
                let transaction = url.split("transaction=").nth(1).unwrap();
                transaction
                    .starts_with("AQ")
                    .then(|| (page.id().to_owned(), transaction.to_owned()))
            })
            .expect("a transaction that starts AQ");
        let agent = Arc::new(Agent {
            answer,
            released: AtomicBool::new(true),
            asked: Mutex::default(),
        });
        let element = Arc::new(
            AgentSignatureElement::builder()
                .set_http_client(agent.clone())
                .set_wait_budget(budget)
                // So a request after a failed fetch tries it again.
                .set_negative_cache_lifetime(Duration::ZERO)
                .set_allow_inline_directory(true)
                .set_maximum_fetches(PLACES)
                .set_maximum_fetches_per_second(MOST_FETCHES)
                .build()
                .unwrap(),
        );
        let builder = Pipeline::builder();
        let idle = Arc::new(Idle::default());
        let pipeline = match place {
            Engine::Before => builder.add_element(engine).add_element(element),
            Engine::After => builder.add_element(element).add_element(engine),
            Engine::GroupBefore => builder
                .add_parallel_elements([engine as Arc<dyn FlowElement>, idle])
                .add_element(element),
            Engine::GroupAfter => builder
                .add_element(element)
                .add_parallel_elements([engine as Arc<dyn FlowElement>, idle]),
            Engine::SameGroup => {
                builder.add_parallel_elements([engine as Arc<dyn FlowElement>, element])
            }
        }
        .build()
        .unwrap();
        Site {
            pipeline,
            cloud,
            agent,
            page,
            values: format!("x={LICENSE_KEY},{SEALED},{TRANSACTION},{kept}"),
        }
    }

    /// A site for each place of the engine, whose requests wait for a fetch.
    fn both(answer: fn(&str) -> std::result::Result<HttpResponse, String>) -> [Site; 2] {
        [true, false].map(|first| Site::new(first, Duration::from_secs(20), Box::new(answer)))
    }

    /// Process a request whose signature names `agent`, a `Signature-Agent`
    /// member, and `key_id`, and which comes with a transaction.
    fn request(&self, agent: &str, key_id: &str) {
        self.request_with(agent, key_id, &[("query.transaction", TRANSACTION)]);
    }

    /// As [`Site::request`], with `other` evidence in place of the
    /// transaction.
    fn request_with(&self, agent: &str, key_id: &str, other: &[(&str, &str)]) {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let input = format!(
            "sig1=(\"@authority\" \"signature-agent\";key=\"agent1\");created={};expires={};\
             keyid=\"{key_id}\";tag=\"web-bot-auth\"",
            now.as_secs() - 10,
            now.as_secs() + 3600
        );
        let evidence = Evidence::builder()
            .add("header.signature", "sig1=:AAAA:")
            .add("header.signature-input", input)
            .add("header.signature-agent", format!("agent1={agent}"))
            .add("header.host", "example.com")
            .add(SEALED_RESULT_EVIDENCE, SEALED)
            .add(PAGE_EVIDENCE, self.page.as_str())
            .add_all(other.iter().copied())
            // The first two characters of the License Key.
            .add("cookie.challenge", "Lk")
            .build();
        let mut data = self.pipeline.create_flow_data_with(evidence);
        data.process().unwrap();
    }

    /// Assert that each value is left out of every record, in any letter case.
    fn assert_none_logged(&self) {
        let records = LOGGED.lock().unwrap().join("\n").to_lowercase();
        for value in self.values["x=".len()..].split(',') {
            assert!(!records.contains(&value.to_lowercase()), "{records}");
        }
    }
}

/// Assert that one record holds `text`, with [`HIDDEN_VALUES`] in it `times`
/// times.
#[track_caller]
fn assert_logged(site: &Site, text: &str, times: usize) {
    let records = logged(text, 1);
    assert_eq!(records.len(), 1, "{records:?}");
    let found = records[0].matches(HIDDEN_VALUES).count();
    assert_eq!(found, times, "{records:?}");
    site.assert_none_logged();
    LOGGED.lock().unwrap().clear();
}

/// The address, and the reason the client gives for it, in the entry for a
/// directory that could not be read. The address asked for is as it was sent.
#[test]
fn a_failed_fetch_is_logged_without_the_values_of_the_request() {
    let _serial = start();
    for site in Site::both(|url| Err(format!("no route to {url}"))) {
        let url = format!("https://agent.test/keys?{}", site.values);
        // A warning the first time, and at debug level when it fails again.
        for level in ["WARN", "DEBUG"] {
            site.request(&format!("\"{url}\";type=jwks_uri"), "k");
            assert_logged(&site, &format!("{level} The key directory at"), 2);
        }
        assert_eq!(*site.agent.asked.lock().unwrap(), [url.clone(), url]);
    }
}

/// The media type an address answers with.
#[test]
fn a_media_type_is_logged_without_the_values_of_the_request() {
    let _serial = start();
    for site in Site::both(|url| {
        let query = url.split_once('?').unwrap().1;
        answered(url, &format!("text/{query}"), String::new())
    }) {
        let url = format!("https://agent.test/keys?{}", site.values);
        site.request(&format!("\"{url}\";type=jwks_uri"), "k");
        assert_logged(&site, "because the media type was text/", 2);
    }
}

/// The address of the keys that an agent card names, which only the thread
/// that fetches the card knows.
#[test]
fn the_address_a_card_names_is_logged_without_the_values_of_the_request() {
    let _serial = start();
    for site in Site::both(|url| match url.strip_prefix("https://card.test/?") {
        Some(query) => answered(
            url,
            JSON_MEDIA_TYPE,
            format!(r#"{{"client_id":"{url}","jwks_uri":"https://keys.test/?{query}"}}"#),
        ),
        None => Err("no route".to_owned()),
    }) {
        let url = format!("https://card.test/?{}", site.values);
        site.request(&format!("\"{url}\";type=cimd"), "k");
        assert_logged(&site, "at 'https://keys.test/?", 1);
        let keys = format!("https://keys.test/?{}", site.values);
        assert_eq!(*site.agent.asked.lock().unwrap(), [url, keys]);
    }
}

/// The transaction the engine keeps for the page, which the request doesn't
/// have, is left out of an entry written once the request is over and the
/// engine has sent it, wherever the engine is.
#[test]
fn a_page_transaction_is_left_out_of_an_entry_after_the_request() {
    const CARD: &str = "https://agent.test/card";
    let _serial = start();
    let cases = [
        ("jwks_uri", "because the media type was text/(hidden)."),
        ("directory", "because no route to (hidden)."),
        ("cimd", "at 'https://keys.test/(hidden)'"),
    ];
    for place in [
        Engine::Before,
        Engine::After,
        Engine::GroupBefore,
        Engine::GroupAfter,
        Engine::SameGroup,
    ] {
        for (agent_type, expected) in cases {
            let kept = Arc::new(Mutex::new(String::new()));
            let given = Arc::clone(&kept);
            let answer = move |url: &str| {
                let kept = given.lock().unwrap();
                match agent_type {
                    "jwks_uri" => answered(url, &format!("text/{kept}"), String::new()),
                    "cimd" if url == CARD => {
                        let keys = format!("https://keys.test/{kept}");
                        let card = format!(r#"{{"client_id":"{url}","jwks_uri":"{keys}"}}"#);
                        answered(url, JSON_MEDIA_TYPE, card)
                    }
                    _ => Err(format!("no route to {kept}")),
                }
            };
            let site = Site::placed(place, Duration::from_millis(1), Box::new(answer));
            let transaction = site.values.rsplit(',').next().unwrap();
            transaction.clone_into(&mut kept.lock().unwrap());
            site.agent.released.store(false, Ordering::SeqCst);
            let url = match agent_type {
                "directory" => "https://agent.test",
                _ => CARD,
            };
            site.request_with(&format!("\"{url}\";type={agent_type}"), "k", &[]);
            assert_eq!(*site.cloud.0.lock().unwrap(), [transaction]);

            LOGGED.lock().unwrap().clear();
            site.agent.released.store(true, Ordering::SeqCst);
            let records = logged("could not be read", 1);
            assert!(
                records.len() == 1 && records[0].contains(expected),
                "{agent_type}, {place:?}: {records:?}"
            );
            site.assert_none_logged();
            LOGGED.lock().unwrap().clear();
        }
    }
}

/// The entry about key times in milliseconds.
#[test]
fn key_times_in_milliseconds_are_logged_without_the_values_of_the_request() {
    let _serial = start();
    for site in Site::both(|url| {
        let keys = r#"{"keys":[{"kty":"OKP","crv":"Ed25519","x":"AA","nbf":1735689600000}]}"#;
        answered(url, JSON_MEDIA_TYPE, keys.to_owned())
    }) {
        let url = format!("https://agent.test/keys?{}", site.values);
        site.request(&format!("\"{url}\";type=jwks_uri"), "k");
        assert_logged(&site, "carried key times in milliseconds", 1);
    }
}

/// The entry for a fetch whose client panicked.
#[test]
fn a_fetch_that_does_not_complete_is_logged_without_the_values_of_the_request() {
    let _serial = start();
    for site in Site::both(|_| panic!("the client panicked, as intended")) {
        let url = format!("https://agent.test/keys?{}", site.values);
        site.request(&format!("\"{url}\";type=jwks_uri"), "k");
        assert_logged(&site, "because the fetch did not complete", 1);
    }
}

/// A directory carried in the header, which cannot be read.
#[test]
fn an_inline_directory_is_logged_without_the_values_of_the_request() {
    let _serial = start();
    for site in Site::both(|_| Err("no route".to_owned())) {
        let uri = format!("data:{DIRECTORY_MEDIA_TYPE},{}", site.values);
        site.request(&format!("\"{uri}\""), "k");
        assert_logged(&site, "because the directory could not be read", 1);
        assert!(site.agent.asked.lock().unwrap().is_empty());
    }
}

/// The key id of a shared secret. The key is found by the id as it was sent.
#[test]
fn a_key_id_is_logged_without_the_values_of_the_request() {
    let _serial = start();
    for engine_first in [true, false] {
        let key_id = Arc::new(Mutex::new(String::new()));
        let listed = Arc::clone(&key_id);
        let answer = move |url: &str| {
            let id = listed.lock().unwrap();
            let keys = format!(r#"{{"keys":[{{"kty":"oct","kid":"{id}","k":"c2VjcmV0"}}]}}"#);
            answered(url, DIRECTORY_MEDIA_TYPE, keys)
        };
        let site = Site::new(engine_first, Duration::from_secs(20), Box::new(answer));
        key_id.lock().unwrap().clone_from(&site.values);
        for level in ["WARN", "DEBUG"] {
            site.request("\"https://agent.test\"", &site.values);
            assert_logged(&site, &format!("{level} A request was signed with"), 1);
        }
    }
}

/// The entries for a directory still being fetched and for one refused, and the
/// entry of the fetch once the request is over.
#[test]
fn entries_about_a_running_fetch_are_without_the_values_of_the_request() {
    let _serial = start();
    for engine_first in [true, false] {
        let answer = |_: &str| Err("no route".to_owned());
        let site = Site::new(engine_first, Duration::from_millis(1), Box::new(answer));
        site.agent.released.store(false, Ordering::SeqCst);
        let slow = format!("\"https://agent.test/keys?{}\";type=jwks_uri", site.values);
        for level in ["WARN", "DEBUG"] {
            site.request(&slow, "k");
            assert_logged(&site, &format!("{level} The key directory at"), 1);
        }
        // The client has at most twice as many as may run.
        let held = 2 * PLACES;
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut i = 0;
        while site.agent.asked.lock().unwrap().len() < held {
            assert!(Instant::now() < deadline, "the fetches never started");
            site.request(&format!("\"https://a{i}.test\""), "k");
            i += 1;
            std::thread::sleep(Duration::from_millis(5));
        }
        LOGGED.lock().unwrap().clear();
        let refused = format!("\"https://refused.test/?{}\";type=jwks_uri", site.values);
        site.request(&refused, "k");
        assert_logged(&site, "too many fetches have started", 1);

        site.agent.released.store(true, Ordering::SeqCst);
        let ended = logged("could not be read", held);
        assert_eq!(ended.len(), held);
        assert_logged(&site, "at 'https://agent.test/keys?", 1);
    }
}

/// A fetch does not keep the pipeline. Once it is gone, the entry has `(hidden)`
/// for the address and for the reason.
#[test]
fn an_entry_after_the_pipeline_is_gone_has_the_placeholder() {
    let _serial = start();
    let answer = |url: &str| Err(format!("no route to {url}"));
    let mut site = Site::new(true, Duration::from_millis(1), Box::new(answer));
    site.agent.released.store(false, Ordering::SeqCst);
    let url = format!("\"https://agent.test/keys?{}\";type=jwks_uri", site.values);
    site.request(&url, "k");
    let pipeline = Arc::downgrade(&site.pipeline);
    site.pipeline = Site::new(true, Duration::ZERO, Box::new(answer)).pipeline;
    assert!(pipeline.upgrade().is_none());
    LOGGED.lock().unwrap().clear();
    site.agent.released.store(true, Ordering::SeqCst);
    let records = logged("could not be read", 1);
    assert!(
        records[0].contains("at '(hidden)' could not be read because (hidden)."),
        "{records:?}"
    );
}

/// The values are left out, and then the text is cut to its logged length.
#[test]
fn a_value_where_the_text_is_cut_is_left_out_whole() {
    let _serial = start();
    for site in Site::both(|url| match url.contains("//agent") {
        true => answered(
            url,
            DIRECTORY_MEDIA_TYPE,
            format!(
                r#"{{"keys":[{{"kty":"oct","kid":"{}","k":"AA"}}]}}"#,
                across_the_cut("")
            ),
        ),
        false => Err("no route".to_owned()),
    }) {
        let url = across_the_cut("https://cut.test/");
        site.request(&format!("\"{url}\";type=jwks_uri"), "k");
        site.request("\"https://agent.test\"", &across_the_cut(""));
        for text in ["at 'https://cut.test/", "key id 'p"] {
            let records = logged(text, 1);
            assert!(records[0].contains("pp(hidden)'"), "{records:?}");
        }
        assert!(logged(&SEALED[..6], 0).is_empty());
        LOGGED.lock().unwrap().clear();
    }

    /// `start` and a sealed result, half of which is past the cut.
    fn across_the_cut(start: &str) -> String {
        let before = LOGGED_CHARACTERS - SEALED.len() / 2 - start.len();
        format!("{start}{}{SEALED}", "p".repeat(before))
    }
}

/// Puts another value in place of the one the request has under a key.
struct Replaces(&'static str, EvidenceKeyFilterWhitelist);

impl FlowElement for Replaces {
    fn process(&self, data: &mut FlowData) -> Result<()> {
        data.add_evidence(self.0, "another-value");
        Ok(())
    }

    fn data_key(&self) -> &str {
        "replaces"
    }

    fn evidence_key_filter(&self) -> &dyn EvidenceKeyFilter {
        &self.1
    }

    fn properties(&self) -> &[PropertyMetaData] {
        &[]
    }
}

/// An entry of the fetch's thread has the address, with `(hidden)` for each
/// value, where the evidence the request came with and the evidence it has now
/// give the same text. Where an element has replaced a value in the address, or
/// the page, the entry has `(hidden)` for the whole address.
#[test]
fn a_replaced_value_is_left_out_of_an_entry_about_a_fetch() {
    let _serial = start();
    for (key, same) in [
        ("query.unrelated", true),
        (SEALED_RESULT_EVIDENCE, false),
        (PAGE_EVIDENCE, false),
    ] {
        let answer = |_: &str| Err("no route".to_owned());
        let mut site = Site::new(true, Duration::from_secs(20), Box::new(answer));
        let replaces = Replaces(key, EvidenceKeyFilterWhitelist::default());
        let mut builder = Pipeline::builder().add_element(Arc::new(replaces));
        for element in site.pipeline.flow_elements() {
            builder = builder.add_element(Arc::clone(element));
        }
        site.pipeline = builder.build().unwrap();
        let url = format!("https://agent.test/?{}", site.values);
        site.request(&format!("\"{url}\";type=jwks_uri"), "k");
        let records = logged("because no route", 1);
        let expected = match same {
            true => format!("at 'https://agent.test/?{HIDDEN_VALUES}'"),
            false => "at '(hidden)'".to_owned(),
        };
        assert!(records[0].contains(&expected), "{key}: {records:?}");
        site.assert_none_logged();
        LOGGED.lock().unwrap().clear();
    }
}
