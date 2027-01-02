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

//! Tests that need the crate's own parts: the worked examples of RFC 9421
//! Appendix B, and the behaviour that depends on the clock.

use std::collections::HashMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

use base64::Engine as _;
use chrono::{DateTime, TimeDelta, Utc};
use fiftyone_pipeline_core::{Evidence, FlowData, Pipeline};
use ring::signature::{Ed25519KeyPair, KeyPair as _};
use serde_json::Value;

use crate::cache::{CacheTimes, DirectoryCache, Lookup};
use crate::constants::*;
use crate::element::{remember_once, LoggedKeys, MAXIMUM_LOGGED_KEYS, WARNINGS_RESET_MINUTES};
use crate::fetcher::{loggable, Fetcher};
use crate::http::{HttpClient, HttpFailure, HttpRequest, HttpResponse};
use crate::keys::KeyDirectory;
use crate::registries::RegistrySet;
use crate::signature_agent::SignatureAgentEntry;
use crate::signature_base::{build_signature_base, ComponentResolver};
use crate::signature_input::SignatureCandidate;
use crate::sites::{FetchLimits, FAIR_FETCH_TIME};
use crate::structured_field::{parse_dictionary, serialize_item, Item};
use crate::verify::{resolve_algorithm, verify};
use crate::AgentSignatureElement;

/// The worked examples of RFC 9421 Appendix B.2, with the keys of
/// Appendix B.1.
const APPENDIX_B: &str = include_str!("../tests/fixtures/rfc9421_appendix_b.json");

/// The private part of the Ed25519 test key of RFC 9421 Appendix B.1.4.
const ED25519_SEED: [u8; 32] = [
    0x9f, 0x83, 0x62, 0xf8, 0x7a, 0x48, 0x4a, 0x95, 0x4e, 0x6e, 0x74, 0x0c, 0x5b, 0x4c, 0x0e, 0x84,
    0x22, 0x91, 0x39, 0xa2, 0x0a, 0xa8, 0xab, 0x56, 0xff, 0x66, 0x58, 0x6f, 0x6a, 0x7d, 0x29, 0xc5,
];

/// The thumbprint of that key.
const ED25519_THUMBPRINT: &str = "poqkLGiymh_W0uP6PZFw-dvez3QJT5SolqXBCW38r0U";

/// The origin the test agent publishes its keys at.
const AGENT: &str = "https://signature-agent.test";

/// Where the test agent's key directory is fetched from.
const DIRECTORY_URL: &str =
    "https://signature-agent.test/.well-known/http-message-signatures-directory";

/// A time the test signatures are made at, 1 January 2025.
const SIGNED_AT: i64 = 1_735_689_600;

/// Resolves components from the values Appendix B prints for them.
struct PrintedValues(HashMap<String, String>);

impl ComponentResolver for PrintedValues {
    fn resolve(&self, _name: &str, component: &Item) -> Option<String> {
        self.0.get(&serialize_item(component)).cloned()
    }
}

fn first_candidate(input: &str, signature: &str) -> SignatureCandidate {
    let input = parse_dictionary(input).unwrap();
    let signature = parse_dictionary(signature).unwrap();
    SignatureCandidate::build_all(&input, &signature)
        .unwrap()
        .remove(0)
}

#[test]
fn every_appendix_b_signature_base_is_rebuilt_and_checks_out() {
    let examples: Vec<Value> = serde_json::from_str(APPENDIX_B).unwrap();
    assert_eq!(examples.len(), 6);
    for example in &examples {
        let section = example["section"].as_str().unwrap();
        let candidate = first_candidate(
            example["signature_input_header"].as_str().unwrap(),
            example["signature_header"].as_str().unwrap(),
        );
        assert_eq!(
            candidate.signature_params,
            example["signature_params"].as_str().unwrap(),
            "{section}"
        );
        let printed = PrintedValues(
            example["components"]
                .as_array()
                .unwrap()
                .iter()
                .map(|component| {
                    (
                        component["identifier"].as_str().unwrap().to_owned(),
                        component["value"].as_str().unwrap().to_owned(),
                    )
                })
                .collect(),
        );
        let base = build_signature_base(
            &candidate.covered_components,
            &candidate.signature_params,
            &printed,
        )
        .unwrap();
        assert_eq!(
            base,
            example["signature_base"].as_str().unwrap(),
            "{section}"
        );

        let directory =
            KeyDirectory::parse_text(&format!("{{\"keys\":[{}]}}", example["key"])).unwrap();
        let key = &directory.keys[0];
        let algorithm = example["algorithm"].as_str().unwrap();
        let supported = example["supported"].as_bool().unwrap();
        assert_eq!(
            verify(algorithm, key, base.as_bytes(), &candidate.signature),
            supported,
            "{section}"
        );
        if supported {
            let mut changed = candidate.signature.clone();
            changed[0] ^= 1;
            assert!(
                !verify(algorithm, key, base.as_bytes(), &changed),
                "{section}"
            );
            let changed_base = base.replace("example.com", "example.org");
            let changed_base = if changed_base == base {
                format!("{base} ")
            } else {
                changed_base
            };
            assert!(
                !verify(
                    algorithm,
                    key,
                    changed_base.as_bytes(),
                    &candidate.signature
                ),
                "{section}"
            );
        }
    }
}

/// A key is used only where its `kty` and `crv` are the registered names, so
/// one with no `crv`, or with either name in another case, checks nothing.
#[test]
fn a_key_without_its_registered_names_is_not_used() {
    let examples: Vec<Value> = serde_json::from_str(APPENDIX_B).unwrap();
    let mut checked = 0;
    for example in examples
        .iter()
        .filter(|example| example["supported"] == true)
    {
        let section = example["section"].as_str().unwrap();
        let candidate = first_candidate(
            example["signature_input_header"].as_str().unwrap(),
            example["signature_header"].as_str().unwrap(),
        );
        let verifies = |key: &Value| {
            let directory = KeyDirectory::parse_text(&format!("{{\"keys\":[{key}]}}")).unwrap();
            verify(
                example["algorithm"].as_str().unwrap(),
                &directory.keys[0],
                example["signature_base"].as_str().unwrap().as_bytes(),
                &candidate.signature,
            )
        };
        let key = &example["key"];
        assert!(verifies(key), "{section}");
        for name in ["kty", "crv"] {
            let Some(value) = key[name].as_str() else {
                continue;
            };
            let mut changed = key.clone();
            changed[name] = Value::from(value.to_lowercase());
            assert!(!verifies(&changed), "{section}, {changed}");
            checked += 1;
        }
        if key["crv"].is_string() {
            let mut changed = key.clone();
            changed.as_object_mut().unwrap().remove("crv");
            assert!(!verifies(&changed), "{section}, {changed}");
        }
    }
    assert!(checked >= 5, "only {checked} names were changed");
}

#[test]
fn the_algorithm_is_settled_from_the_key_and_the_signature() {
    let examples: Vec<Value> = serde_json::from_str(APPENDIX_B).unwrap();
    let key_for = |section: &str| {
        let example = examples
            .iter()
            .find(|example| example["section"] == section)
            .unwrap();
        KeyDirectory::parse_text(&format!("{{\"keys\":[{}]}}", example["key"]))
            .unwrap()
            .keys
            .remove(0)
    };
    let ed25519 = key_for("B.2.6");
    let rsa = key_for("B.2.1");
    let ecdsa = key_for("B.2.4");
    let shared = key_for("B.2.5");
    let settle = |key: &crate::keys::JsonWebKey, alg: Option<&str>| {
        let resolution = resolve_algorithm(key, alg);
        (resolution.name, resolution.supported)
    };
    assert_eq!(settle(&ed25519, None), (ALGORITHM_ED25519.to_owned(), true));
    assert_eq!(
        settle(&ecdsa, None),
        (ALGORITHM_ECDSA_P256_SHA256.to_owned(), true)
    );
    // An RSA key does not say which RSA algorithm it is for.
    assert_eq!(settle(&rsa, None), ("RSA".to_owned(), false));
    assert_eq!(
        settle(&rsa, Some("RSA-PSS-SHA512")),
        (ALGORITHM_RSA_PSS_SHA512.to_owned(), true)
    );
    // The key and the signature disagree, so the signature's name is given.
    assert_eq!(
        settle(&ed25519, Some("rsa-pss-sha512")),
        (ALGORITHM_RSA_PSS_SHA512.to_owned(), false)
    );
    assert_eq!(
        settle(&shared, None),
        (ALGORITHM_HMAC_SHA256.to_owned(), false)
    );
}

/// The clock that never goes back, `running` seconds after it was made.
fn timer(running: &Arc<AtomicU64>) -> crate::Timer {
    let started = Instant::now();
    let running = Arc::clone(running);
    Arc::new(move || started + Duration::from_secs(running.load(Ordering::SeqCst)))
}

/// A directory served by the test and the clocks the element reads.
struct Harness {
    now: Arc<AtomicI64>,
    running: Arc<AtomicU64>,
    fetches: Arc<AtomicUsize>,
    available: Arc<AtomicBool>,
    element: Arc<AgentSignatureElement>,
    pipeline: Arc<Pipeline>,
}

/// Serves the test key's directory while `available` is true, and fails
/// otherwise.
struct Directory {
    fetches: Arc<AtomicUsize>,
    available: Arc<AtomicBool>,
}

impl HttpClient for Directory {
    fn get(&self, request: &HttpRequest<'_>) -> Result<HttpResponse, String> {
        self.fetches.fetch_add(1, Ordering::SeqCst);
        if !self.available.load(Ordering::SeqCst) || request.url != DIRECTORY_URL {
            return Err("the directory is down".to_owned());
        }
        let public = Ed25519KeyPair::from_seed_unchecked(&ED25519_SEED).unwrap();
        let x = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(public.public_key());
        Ok(HttpResponse {
            status: 200,
            url: request.url.to_owned(),
            headers: vec![("Content-Type".to_owned(), DIRECTORY_MEDIA_TYPE.to_owned())],
            body: format!("{{\"keys\":[{{\"kty\":\"OKP\",\"crv\":\"Ed25519\",\"x\":\"{x}\"}}]}}")
                .into_bytes(),
        })
    }
}

impl Harness {
    fn new(
        configure: impl FnOnce(
            crate::AgentSignatureElementBuilder,
        ) -> crate::AgentSignatureElementBuilder,
    ) -> Self {
        let now = Arc::new(AtomicI64::new(SIGNED_AT + 100));
        let fetches = Arc::new(AtomicUsize::new(0));
        let available = Arc::new(AtomicBool::new(true));
        let clock = Arc::clone(&now);
        let running = Arc::new(AtomicU64::new(0));
        let builder = AgentSignatureElement::builder()
            .set_timer(timer(&running))
            .set_http_client(Arc::new(Directory {
                fetches: Arc::clone(&fetches),
                available: Arc::clone(&available),
            }))
            .set_wait_budget(Duration::from_secs(10))
            .set_clock(move || {
                DateTime::<Utc>::from_timestamp(clock.load(Ordering::SeqCst), 0).unwrap()
            });
        let element = Arc::new(configure(builder).build().unwrap());
        let pipeline = Pipeline::builder()
            .add_element(Arc::clone(&element) as _)
            .build()
            .unwrap();
        Harness {
            now,
            running,
            fetches,
            available,
            element,
            pipeline,
        }
    }

    /// Sign a request covering the authority and the agent, made at
    /// `created` and valid for `lifetime` seconds, and process it.
    fn process(&self, created: i64, lifetime: i64) -> (String, String) {
        let result = self.data(created, lifetime);
        (
            result.agent_signature().value().unwrap().clone(),
            result.agent_signature_reason().value().unwrap().clone(),
        )
    }

    /// The element's data for the request [`Harness::process`] processes.
    fn data(&self, created: i64, lifetime: i64) -> crate::AgentSignatureData {
        let params = format!(
            "(\"@authority\" \"signature-agent\";key=\"agent1\");created={created};\
             expires={};keyid=\"{ED25519_THUMBPRINT}\";tag=\"web-bot-auth\"",
            created + lifetime
        );
        let base = format!(
            "\"@authority\": example.com\n\"signature-agent\";key=\"agent1\": \"{AGENT}\"\n\
             \"@signature-params\": {params}"
        );
        let pair = Ed25519KeyPair::from_seed_unchecked(&ED25519_SEED).unwrap();
        let signature =
            base64::engine::general_purpose::STANDARD.encode(pair.sign(base.as_bytes()));
        let evidence = Evidence::builder()
            .add(EVIDENCE_SIGNATURE_KEY, format!("sig1=:{signature}:"))
            .add(EVIDENCE_SIGNATURE_INPUT_KEY, format!("sig1={params}"))
            .add(EVIDENCE_SIGNATURE_AGENT_KEY, format!("agent1=\"{AGENT}\""))
            .add(EVIDENCE_HOST_KEY, "example.com")
            .build();
        let mut data = self.pipeline.create_flow_data_with(evidence);
        data.process().unwrap();
        data.get(AgentSignatureElement::KEY).unwrap().clone()
    }

    /// The reason for a request signed just now, valid for an hour.
    fn reason(&self) -> String {
        let now = self.now.load(Ordering::SeqCst);
        self.process(now - 10, 3600).1
    }

    /// Let `seconds` pass, on both clocks.
    fn advance(&self, seconds: i64) {
        let passed = u64::try_from(seconds).unwrap();
        self.running.fetch_add(passed, Ordering::SeqCst);
        self.set_clock_by(seconds);
    }

    /// Set the system's clock on or back by `seconds`, in which no time
    /// passes.
    fn set_clock_by(&self, seconds: i64) {
        self.now.fetch_add(seconds, Ordering::SeqCst);
    }

    fn set_available(&self, available: bool) {
        self.available.store(available, Ordering::SeqCst);
    }

    fn fetches(&self) -> usize {
        self.fetches.load(Ordering::SeqCst)
    }
}

#[test]
fn a_signature_created_beyond_the_clock_skew_is_not_yet_valid() {
    let harness = Harness::new(|builder| builder);
    assert_eq!(
        harness.process(SIGNED_AT + 100 + 59, 3600).1,
        REASON_VERIFIED
    );
    assert_eq!(
        harness.process(SIGNED_AT + 100 + 61, 3600).1,
        REASON_NOT_YET_VALID
    );
}

#[test]
fn a_signature_past_its_expiry_and_the_skew_is_expired() {
    let harness = Harness::new(|builder| builder);
    let now = SIGNED_AT + 100;
    let created = SIGNED_AT - 1000;
    assert_eq!(
        harness.process(created, now - 59 - created).1,
        REASON_VERIFIED
    );
    assert_eq!(
        harness.process(created, now - 61 - created).1,
        REASON_EXPIRED
    );
}

#[test]
fn a_signature_valid_for_longer_than_the_maximum_lifetime_is_expired() {
    let harness = Harness::new(|builder| builder.set_max_lifetime(Duration::from_secs(600)));
    assert_eq!(harness.process(SIGNED_AT, 600).1, REASON_VERIFIED);
    assert_eq!(harness.process(SIGNED_AT, 601).1, REASON_EXPIRED);
}

#[test]
fn a_failed_fetch_is_remembered_for_the_negative_cache_lifetime() {
    let harness = Harness::new(|builder| builder);
    harness.set_available(false);
    assert_eq!(harness.reason(), REASON_DIRECTORY_UNAVAILABLE);
    assert_eq!(harness.fetches(), 1);
    harness.set_available(true);
    harness.advance(299);
    assert_eq!(harness.reason(), REASON_DIRECTORY_UNAVAILABLE);
    assert_eq!(harness.fetches(), 1);
    harness.advance(2);
    // The failure is now older than five minutes, so a fresh fetch starts
    // and this request waits for it.
    assert_eq!(harness.reason(), REASON_VERIFIED);
    assert_eq!(harness.fetches(), 2);
}

#[test]
fn keys_held_answer_whilst_refreshes_fail_for_one_further_lifetime() {
    let day = 24 * 60 * 60;
    let harness = Harness::new(|builder| builder);
    assert_eq!(harness.reason(), REASON_VERIFIED);
    assert_eq!(harness.fetches(), 1);
    harness.set_available(false);
    harness.advance(day + 1);
    // The directory is stale, so a refresh starts and the copy held answers.
    assert_eq!(harness.reason(), REASON_VERIFIED);
    wait_for_fetches(&harness, 2);
    harness.advance(day - 10);
    assert_eq!(harness.reason(), REASON_VERIFIED);
    harness.advance(20);
    // The keys were read more than two lifetimes ago and every refresh since
    // has failed, so they no longer answer.
    assert_eq!(harness.reason(), REASON_DIRECTORY_UNAVAILABLE);
}

#[test]
fn a_stale_directory_answers_the_refreshing_request_only_within_two_lifetimes() {
    let day = 24 * 60 * 60;
    let harness = Harness::new(|builder| builder);
    assert_eq!(harness.reason(), REASON_VERIFIED);
    harness.set_available(false);
    harness.advance(day + day / 2);
    // The keys were read a lifetime and a half ago, so they answer the
    // request that starts the refresh.
    assert_eq!(harness.reason(), REASON_VERIFIED);

    let harness = Harness::new(|builder| builder);
    assert_eq!(harness.reason(), REASON_VERIFIED);
    harness.set_available(false);
    harness.advance(3 * day);
    // The keys were read three lifetimes ago, so the request that starts the
    // refresh waits for it, and the refresh fails.
    assert_eq!(harness.reason(), REASON_DIRECTORY_UNAVAILABLE);
    assert_eq!(harness.fetches(), 2);
}

/// Keys answer until they are two lifetimes old and not at that age.
#[test]
fn held_keys_stop_answering_at_exactly_two_lifetimes() {
    let day = 24 * 60 * 60;
    for (age, reason) in [
        (2 * day - 1, REASON_VERIFIED),
        (2 * day, REASON_DIRECTORY_UNAVAILABLE),
    ] {
        let harness = Harness::new(|builder| builder);
        assert_eq!(harness.reason(), REASON_VERIFIED);
        harness.set_available(false);
        harness.advance(age);
        assert_eq!(harness.reason(), reason, "keys {age} seconds old");
    }
}

/// Keys held after a failed refresh still answer where the clock is then set
/// back to before they were read.
#[test]
fn held_keys_answer_after_the_clock_is_set_back() {
    let day = 24 * 60 * 60;
    let harness = Harness::new(|builder| builder);
    assert_eq!(harness.reason(), REASON_VERIFIED);
    harness.set_available(false);
    harness.advance(day + 1);
    assert_eq!(harness.reason(), REASON_VERIFIED);
    wait_for_fetches(&harness, 2);
    harness.set_clock_by(-2 * day);
    assert_eq!(harness.reason(), REASON_VERIFIED);
}

/// How long a failed fetch is remembered is measured on a clock that setting
/// the system's time doesn't move.
#[test]
fn a_failed_fetch_is_tried_again_on_time_whatever_the_clock_is_set_to() {
    let hour = 60 * 60;
    for set_by in [-hour, hour] {
        let harness = Harness::new(|builder| builder);
        harness.set_available(false);
        assert_eq!(harness.reason(), REASON_DIRECTORY_UNAVAILABLE);
        harness.set_available(true);
        harness.set_clock_by(set_by);
        harness.advance(299);
        assert_eq!(harness.reason(), REASON_DIRECTORY_UNAVAILABLE, "{set_by}");
        assert_eq!(harness.fetches(), 1, "{set_by}");
        harness.advance(1);
        assert_eq!(harness.reason(), REASON_VERIFIED, "{set_by}");
        assert_eq!(harness.fetches(), 2, "{set_by}");
    }
}

/// How long a directory is kept is measured on that clock too, so it is used
/// for its lifetime and no longer, with the system's time set on by three
/// lifetimes or back by one.
#[test]
fn a_stored_directory_is_kept_for_its_lifetime_whatever_the_clock_is_set_to() {
    let day = 24 * 60 * 60;
    for set_by in [3 * day, -day] {
        let harness = Harness::new(|builder| builder);
        assert_eq!(harness.reason(), REASON_VERIFIED);
        harness.set_clock_by(set_by);
        harness.set_available(false);
        assert_eq!(harness.reason(), REASON_VERIFIED, "{set_by}");
        harness.advance(day - 1);
        assert_eq!(harness.reason(), REASON_VERIFIED, "{set_by}");
        assert_eq!(harness.fetches(), 1, "{set_by}");
        harness.advance(1);
        assert_eq!(harness.reason(), REASON_VERIFIED, "{set_by}");
        wait_for_fetches(&harness, 2);
        // Keys two lifetimes old no longer answer.
        harness.advance(day);
        assert_eq!(harness.reason(), REASON_DIRECTORY_UNAVAILABLE, "{set_by}");
    }
}

/// A directory, a card with its own keys, a card that points to a directory,
/// and a response with a `max-age` are each fetched again once their time has
/// passed on that clock.
#[test]
fn each_stored_document_is_aged_on_the_clock_that_never_goes_back() {
    const KEYS: &str = r#"{"keys":[{"kty":"oct","kid":"k","k":"AQIDBAUGBwg"}]}"#;
    let own_keys = format!("{{\"client_id\":\"{DIRECTORY_URL}\",\"jwks\":{KEYS}}}");
    // The client has one answer, so this is the card and the directory it
    // points to in one.
    let pointing = KEYS.replacen(
        '{',
        &format!("{{\"client_id\":\"{DIRECTORY_URL}\",\"jwks_uri\":\"{DIRECTORY_URL}\","),
        1,
    );
    let mut not_fetched_again = Vec::new();
    // What is fetched, the lifetime it is kept for, and the requests one fetch
    // of it makes. A card a member of type cimd names is kept as a directory
    // is, and not for the hour of a registry's cards.
    for (case, agent_type, body, cache_control, lasts, requests) in [
        ("a directory", AGENT_TYPE_JWKS_URI, KEYS, None, 60 * 60, 1),
        (
            "a max-age",
            AGENT_TYPE_JWKS_URI,
            KEYS,
            Some("max-age=60"),
            60,
            1,
        ),
        (
            "a card with keys",
            AGENT_TYPE_CIMD,
            own_keys.as_str(),
            None,
            60 * 60,
            1,
        ),
        (
            "a card that points to a directory",
            AGENT_TYPE_CIMD,
            pointing.as_str(),
            None,
            60 * 60,
            2,
        ),
        (
            "a card kept for a day",
            AGENT_TYPE_CIMD,
            own_keys.as_str(),
            None,
            24 * 60 * 60,
            1,
        ),
    ] {
        let mut headers = vec![("Content-Type".to_owned(), "application/json".to_owned())];
        headers.extend(cache_control.map(|value| ("Cache-Control".to_owned(), value.to_owned())));
        let client = Arc::new(Answering {
            answer: Ok(HttpResponse {
                status: 200,
                headers,
                body: body.as_bytes().to_vec(),
                ..HttpResponse::default()
            }),
            calls: AtomicUsize::new(0),
        });
        let running = Arc::new(AtomicU64::new(0));
        let cache = {
            let fetcher = Fetcher::new(client.clone(), 1024).with_timer(timer(&running));
            let times = CacheTimes {
                lifetime: TimeDelta::seconds(i64::try_from(lasts.max(60 * 60)).unwrap()),
                negative_lifetime: TimeDelta::minutes(5),
                fetch_timeout: Duration::from_secs(60),
            };
            DirectoryCache::new(Arc::new(fetcher), 10, times, DEFAULT_LIMITS)
        };
        let agent = SignatureAgentEntry {
            label: "agent1".to_owned(),
            value: AGENT.to_owned(),
            agent_type: agent_type.to_owned(),
            key_url: Some(DIRECTORY_URL.to_owned()),
            inline_directory: None,
        };
        let answered = || {
            let found = cache.lookup(
                &agent,
                Instant::now() + Duration::from_secs(30),
                &no_request(),
            );
            matches!(found, Lookup::Resolved(entry) if entry.is_success())
        };
        let calls = || client.calls.load(Ordering::SeqCst);
        assert!(answered(), "{case}");
        running.store(lasts - 1, Ordering::SeqCst);
        assert!(answered(), "{case}");
        assert_eq!(calls(), requests, "{case}");
        running.store(lasts, Ordering::SeqCst);
        assert!(answered(), "{case}");
        let deadline = Instant::now() + Duration::from_secs(20);
        while calls() < 2 * requests && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        if calls() < 2 * requests {
            not_fetched_again.push(case);
        }
    }
    assert!(not_fetched_again.is_empty(), "{not_fetched_again:?}");
}

/// A client that gives every request one answer and counts them.
struct Answering {
    answer: Result<HttpResponse, HttpFailure>,
    calls: AtomicUsize,
}

impl HttpClient for Answering {
    fn get(&self, request: &HttpRequest<'_>) -> Result<HttpResponse, String> {
        self.get_or_failure(request)
            .map_err(|failure| failure.reason)
    }

    fn get_or_failure(&self, request: &HttpRequest<'_>) -> Result<HttpResponse, HttpFailure> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.answer.clone().map(|response| HttpResponse {
            url: request.url.to_owned(),
            ..response
        })
    }
}

/// A fetch whose host name lookup could not start isn't remembered, for a
/// directory or an agent card, so the next request tries again. Any other
/// failure is remembered, even one that holds the same words, in the reason
/// a client gives or in the content type of a response.
///
/// The first request makes one fetch, or two where the first of them fails to
/// start before the request looks at it, because that failure is old at once. So
/// what counts is how many the second request adds.
#[test]
fn a_fetch_whose_lookup_could_not_start_is_tried_again_at_once() {
    let words = "the host name lookup could not start";
    let failed = |not_started| {
        Err(HttpFailure {
            reason: words.to_owned(),
            not_started,
            not_tried: false,
        })
    };
    let answered = Ok(HttpResponse {
        status: 200,
        headers: vec![("Content-Type".to_owned(), words.to_owned())],
        ..HttpResponse::default()
    });
    for (agent_type, answer, added) in [
        (AGENT_TYPE_DIRECTORY, failed(true), 1),
        (AGENT_TYPE_CIMD, failed(true), 1),
        (AGENT_TYPE_DIRECTORY, failed(false), 0),
        (AGENT_TYPE_CIMD, failed(false), 0),
        (AGENT_TYPE_DIRECTORY, answered, 0),
    ] {
        let case = format!("{agent_type}, {answer:?}");
        let client = Arc::new(Answering {
            answer,
            calls: AtomicUsize::new(0),
        });
        let fetcher = Fetcher::new(client.clone(), 1024).with_timer(timer(&Arc::default()));
        let times = CacheTimes {
            lifetime: TimeDelta::hours(24),
            negative_lifetime: TimeDelta::minutes(5),
            fetch_timeout: Duration::from_secs(5),
        };
        let cache = DirectoryCache::new(Arc::new(fetcher), 10, times, DEFAULT_LIMITS);
        let agent = SignatureAgentEntry {
            label: "agent1".to_owned(),
            value: AGENT.to_owned(),
            agent_type: agent_type.to_owned(),
            key_url: Some(DIRECTORY_URL.to_owned()),
            inline_directory: None,
        };
        let calls_after_a_request = || {
            let Lookup::Resolved(entry) = cache.lookup(
                &agent,
                Instant::now() + Duration::from_secs(30),
                &no_request(),
            ) else {
                panic!("{case}: the fetch should have finished");
            };
            assert!(!entry.is_success(), "{case}");
            client.calls.load(Ordering::SeqCst)
        };
        let first = calls_after_a_request();
        assert!((1..=1 + added).contains(&first), "{case}: {first}");
        assert_eq!(calls_after_a_request(), first + added, "{case}");
    }
}

/// The flow data of a request with no evidence, in a pipeline that is never
/// dropped.
fn no_request() -> FlowData {
    static HARNESS: OnceLock<Harness> = OnceLock::new();
    HARNESS
        .get_or_init(|| Harness::new(|builder| builder))
        .pipeline
        .create_flow_data()
}

/// A host the logger panics for.
const LOGGER_PANICS: &str = "logger-panics.test";

/// Keeps what each thread logs while the tests run, and panics for a line that
/// holds `LOGGER_PANICS`.
struct Recorder;

static MESSAGES: Mutex<Vec<(ThreadId, log::Level, String)>> = Mutex::new(Vec::new());

impl log::Log for Recorder {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &log::Record<'_>) {
        let message = record.args().to_string();
        assert!(!message.contains(LOGGER_PANICS), "as intended");
        MESSAGES
            .lock()
            .unwrap()
            .push((std::thread::current().id(), record.level(), message));
    }

    fn flush(&self) {}
}

/// What `run` logs on this thread.
fn logged(run: impl FnOnce()) -> Vec<(log::Level, String)> {
    static RECORDER: Recorder = Recorder;
    // Another test may have set it already.
    let _ = log::set_logger(&RECORDER);
    log::set_max_level(log::LevelFilter::Debug);
    let id = std::thread::current().id();
    MESSAGES
        .lock()
        .unwrap()
        .retain(|(thread, ..)| *thread != id);
    run();
    let messages = MESSAGES.lock().unwrap();
    messages
        .iter()
        .filter(|(thread, ..)| *thread == id)
        .map(|(_, level, message)| (*level, message.clone()))
        .collect()
}

/// A fetcher whose client gives every request `answer`.
fn answering_fetcher(answer: Result<HttpResponse, HttpFailure>) -> Fetcher {
    let client = Arc::new(Answering {
        answer,
        calls: AtomicUsize::new(0),
    });
    Fetcher::new(client, 1024)
}

/// A fetch whose host name lookup could not start is logged at debug level,
/// because every request can log one. Any other failure is a warning.
#[test]
fn a_fetch_whose_lookup_could_not_start_is_logged_at_debug_level() {
    for agent_type in [AGENT_TYPE_DIRECTORY, AGENT_TYPE_CIMD] {
        for (not_started, level) in [(true, log::Level::Debug), (false, log::Level::Warn)] {
            let fetcher = answering_fetcher(Err(HttpFailure {
                reason: "failed".to_owned(),
                not_started,
                not_tried: false,
            }));
            let deadline = Instant::now() + Duration::from_secs(30);
            let messages = logged(|| {
                fetcher.fetch(DIRECTORY_URL, agent_type, deadline);
            });
            assert!(!messages.is_empty(), "{agent_type}");
            for (at, message) in messages {
                assert_eq!(at, level, "{message}");
            }
        }
    }
}

/// Requests that name different addresses write a warning for each up to the
/// limit, and then debug messages. A repeat of an address is one too.
#[test]
fn a_failed_fetch_is_a_warning_once_for_each_address_up_to_the_limit() {
    for agent_type in [AGENT_TYPE_DIRECTORY, AGENT_TYPE_CIMD] {
        let fetcher = answering_fetcher(Err("failed".into()));
        let deadline = Instant::now() + Duration::from_secs(60);
        let warnings = |run: &dyn Fn()| {
            let messages = logged(run);
            let warnings = messages
                .iter()
                .filter(|(level, _)| *level == log::Level::Warn)
                .count();
            (warnings, messages.len())
        };
        let repeated = warnings(&|| {
            for _ in 0..5 {
                fetcher.fetch("https://repeated.test/", agent_type, deadline);
            }
        });
        assert_eq!(repeated, (1, 5), "{agent_type}");
        let flood = warnings(&|| {
            for i in 0..MAXIMUM_LOGGED_KEYS + 100 {
                fetcher.fetch(&format!("https://a{i}.test/"), agent_type, deadline);
            }
        });
        let expected = (MAXIMUM_LOGGED_KEYS - 1, MAXIMUM_LOGGED_KEYS + 100);
        assert_eq!(flood, expected, "{agent_type}");
    }
}

/// The addresses warned of are forgotten every hour of the fetcher's timer,
/// the only clock it has. An address warned of before is then warned of again,
/// and so is a new one after the limit was reached. An address that is not
/// fetched is still a debug message.
#[test]
fn the_addresses_warned_of_are_forgotten_every_hour() {
    let hour = WARNINGS_RESET_MINUTES * 60;
    assert_eq!(hour, 3600);
    for (passed, forgotten) in [(hour - 1, false), (hour, true)] {
        let case = format!("{passed}s later");
        let running = Arc::new(AtomicU64::new(0));
        let fetcher = Fetcher::new(Arc::new(Failing), 1024).with_timer(timer(&running));
        let deadline = Instant::now() + Duration::from_secs(60);
        let level = |url: &str| {
            let messages = logged(|| {
                fetcher.fetch(url, AGENT_TYPE_DIRECTORY, deadline);
            });
            assert_eq!(messages.len(), 1, "{messages:?}");
            messages[0].0
        };
        for i in 0..MAXIMUM_LOGGED_KEYS {
            assert_eq!(level(&format!("https://a{i}.test/")), log::Level::Warn);
        }
        assert_eq!(level("https://a0.test/"), log::Level::Debug);
        assert_eq!(level("https://new.test/"), log::Level::Debug);
        running.fetch_add(passed, Ordering::SeqCst);
        let expected = if forgotten {
            log::Level::Warn
        } else {
            log::Level::Debug
        };
        assert_eq!(level("https://refused.test/"), log::Level::Debug);
        assert_eq!(level("https://a0.test/"), expected, "{case}");
        assert_eq!(level("https://new.test/"), expected, "{case}");
        assert_eq!(level("https://a0.test/"), log::Level::Debug);
    }
}

/// An address that fails as one type of document is still warned of as
/// another, once for each.
#[test]
fn a_failed_fetch_is_a_warning_once_for_each_type_of_document() {
    let fetcher = answering_fetcher(Err("failed".into()));
    let deadline = Instant::now() + Duration::from_secs(60);
    for expected in [log::Level::Warn, log::Level::Debug] {
        for agent_type in [AGENT_TYPE_DIRECTORY, AGENT_TYPE_JWKS_URI, AGENT_TYPE_CIMD] {
            let messages = logged(|| {
                fetcher.fetch("https://down.test/", agent_type, deadline);
            });
            assert_eq!(messages.len(), 1, "{messages:?}");
            assert_eq!(messages[0].0, expected, "{agent_type}");
        }
    }
}

/// The address and the reason are cleaned and shortened in the line logged.
#[test]
fn a_failed_fetch_is_logged_on_one_line_of_bounded_length() {
    let media_type = format!("a\\b\n\u{202e}{}", "c".repeat(1000));
    let fetcher = answering_fetcher(Ok(HttpResponse {
        status: 200,
        headers: vec![("Content-Type".to_owned(), media_type)],
        ..HttpResponse::default()
    }));
    let url = format!("https://long.test/{}", "d".repeat(1000));
    let deadline = Instant::now() + Duration::from_secs(60);
    let messages = logged(|| {
        fetcher.fetch(&url, AGENT_TYPE_DIRECTORY, deadline);
    });
    assert_eq!(messages.len(), 1, "{messages:?}");
    let message = &messages[0].1;
    assert!(message.contains("a\\\\b\\x0a\\u202eccc"), "{message}");
    assert!(message.contains("ddd...'"), "{message}");
    assert!(message.len() < 700, "{message}");
    assert!(!message.contains('\n'), "{message}");
}

/// A single quote, a line feed, and a backslash in an address are escaped.
#[test]
fn an_address_is_escaped_where_it_is_logged() {
    let fetcher = answering_fetcher(Err("failed".into()));
    let deadline = Instant::now() + Duration::from_secs(60);
    let messages = logged(|| {
        let url = "https://10.0.0.1/x' could not be read. FAKE\n\\";
        fetcher.fetch(url, AGENT_TYPE_DIRECTORY, deadline);
    });
    let expected = r"'https://10.0.0.1/x\x27 could not be read. FAKE\x0a\\' could not";
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert!(messages[0].1.contains(expected), "{messages:?}");
}

/// A client that fails every request, and says of a host named `refused` that
/// its address may not be fetched and of one named `busy` that its lookup
/// could not start.
struct Failing;

impl HttpClient for Failing {
    fn get(&self, request: &HttpRequest<'_>) -> Result<HttpResponse, String> {
        self.get_or_failure(request)
            .map_err(|failure| failure.reason)
    }

    fn get_or_failure(&self, request: &HttpRequest<'_>) -> Result<HttpResponse, HttpFailure> {
        Err(HttpFailure {
            reason: "failed".to_owned(),
            not_started: request.url.contains("//busy"),
            not_tried: request.url.contains("//refused"),
        })
    }
}

/// An address nothing is asked of is logged at debug level and takes none of
/// the places, so after more of them than there are places a fetch that is
/// tried and fails is still a warning.
#[test]
fn an_address_that_is_not_fetched_takes_no_warning() {
    for agent_type in [AGENT_TYPE_DIRECTORY, AGENT_TYPE_JWKS_URI, AGENT_TYPE_CIMD] {
        let fetcher = Fetcher::new(Arc::new(Failing), 1024);
        let deadline = Instant::now() + Duration::from_secs(60);
        let addresses: [fn(usize) -> String; 5] = [
            |i| format!("https://10.0.{}.{}/", i / 256, i % 256),
            |i| format!("http://a{i}.test/"),
            |i| format!("https://user@a{i}.test/"),
            |i| format!("https://refused{i}.test/"),
            |i| format!("https://busy{i}.test/"),
        ];
        for address in addresses {
            let messages = logged(|| {
                for i in 0..MAXIMUM_LOGGED_KEYS + 1 {
                    fetcher.fetch(&address(i), agent_type, deadline);
                }
            });
            assert_eq!(messages.len(), MAXIMUM_LOGGED_KEYS + 1);
            for (level, message) in messages {
                assert_eq!(level, log::Level::Debug, "{message}");
            }
        }
        let tried = logged(|| {
            fetcher.fetch("https://down.test/", agent_type, deadline);
        });
        assert_eq!(tried.len(), 1, "{tried:?}");
        assert_eq!(tried[0].0, log::Level::Warn, "{tried:?}");
    }
}

/// A fetch with no time left is never started, so it is logged at debug level,
/// and its address can still be warned of.
#[test]
fn a_fetch_with_no_time_left_gives_no_warning() {
    let fetcher = answering_fetcher(Err("failed".into()));
    for agent_type in [AGENT_TYPE_DIRECTORY, AGENT_TYPE_JWKS_URI, AGENT_TYPE_CIMD] {
        for (left, expected) in [(0, log::Level::Debug), (60, log::Level::Warn)] {
            let messages = logged(|| {
                let deadline = Instant::now() + Duration::from_secs(left);
                fetcher.fetch("https://late.test/", agent_type, deadline);
            });
            assert_eq!(messages.len(), 1, "{messages:?}");
            assert_eq!(messages[0].0, expected, "{agent_type}, {left}s left");
        }
    }
}

/// An inline directory that can't be read, and an agent card that names keys
/// at an address that may not be fetched, are logged at debug level.
#[test]
fn keys_that_are_not_fetched_give_no_warning() {
    let url = "https://card.test/";
    let fetcher = answering_fetcher(Ok(HttpResponse {
        status: 200,
        url: url.to_owned(),
        headers: vec![("Content-Type".to_owned(), JSON_MEDIA_TYPE.to_owned())],
        body: br#"{"client_id":"https://card.test/","jwks_uri":"https://10.0.0.1/keys"}"#.to_vec(),
    }));
    let messages = logged(|| {
        let deadline = Instant::now() + Duration::from_secs(60);
        fetcher.read_inline("data:,x", b"x");
        fetcher.fetch(url, AGENT_TYPE_CIMD, deadline);
    });
    assert_eq!(messages.len(), 2, "{messages:?}");
    for (level, message) in messages {
        assert_eq!(level, log::Level::Debug, "{message}");
    }
}

/// A card a registry lists is warned of once an hour where its fetch was
/// tried, up to a limit of its own, so neither it nor the same card named by a
/// request uses up the other's warning.
#[test]
fn a_registry_card_is_warned_of_up_to_a_limit_of_its_own() {
    use log::Level::{Debug, Warn};
    let running = Arc::new(AtomicU64::new(0));
    let fetcher = Fetcher::new(Arc::new(Failing), 1024).with_timer(timer(&running));
    let deadline = Instant::now() + Duration::from_secs(60);
    let level = |run: &dyn Fn()| {
        let messages = logged(run);
        assert_eq!(messages.len(), 1, "{messages:?}");
        messages[0].0
    };
    let listed = |url: &str| {
        level(&|| {
            fetcher.fetch_card(url, deadline);
        })
    };
    let named = |url: &str| {
        level(&|| {
            fetcher.fetch(url, AGENT_TYPE_CIMD, deadline);
        })
    };
    for i in 0..MAXIMUM_LOGGED_KEYS {
        assert_eq!(listed(&format!("https://refused{i}.test/")), Debug);
        assert_eq!(listed(&format!("https://busy{i}.test/")), Debug);
    }
    for i in 0..MAXIMUM_LOGGED_KEYS {
        assert_eq!(listed(&format!("https://a{i}.test/")), Warn);
    }
    assert_eq!(listed("https://a0.test/"), Debug);
    assert_eq!(listed("https://b.test/"), Debug);
    assert_eq!(named("https://a0.test/"), Warn);
    assert_eq!(named("https://b.test/"), Warn);
    running.fetch_add(WARNINGS_RESET_MINUTES * 60, Ordering::SeqCst);
    assert_eq!(named("https://a0.test/"), Warn);
    assert_eq!(listed("https://a0.test/"), Warn);
    assert_eq!(listed("https://a0.test/"), Debug);
}

/// Answers a registry with `lines`, reads a card on a host named `read`, does
/// not return for one named `stuck`, gives the address in its reason for one
/// named `named`, as reqwest does for one named `reqwest`, and the query alone
/// for one named `query`, and fails every other as `Failing` does.
struct Registry {
    lines: String,
    /// Set once a host named `stuck` was asked.
    stuck: AtomicBool,
}

impl HttpClient for Registry {
    fn get(&self, request: &HttpRequest<'_>) -> Result<HttpResponse, String> {
        self.get_or_failure(request)
            .map_err(|failure| failure.reason)
    }

    fn get_or_failure(&self, request: &HttpRequest<'_>) -> Result<HttpResponse, HttpFailure> {
        let parsed = url::Url::parse(request.url).unwrap();
        let named = match parsed.host_str().and_then(|host| host.split('.').next()) {
            Some("named") => Some(format!("no answer from {parsed}")),
            Some("reqwest") => Some(format!("no answer for url ({parsed}): no route")),
            Some("query") => parsed.query().map(|query| format!("no answer to {query}")),
            _ => None,
        };
        if let Some(reason) = named {
            return Err(reason.into());
        }
        let body = if request.accept == REGISTRY_MEDIA_TYPE {
            self.lines.clone()
        } else if request.url.contains("//read") {
            format!(
                "{{\"client_id\":\"{}\",\"jwks_uri\":\"https://keys.test/\"}}",
                request.url
            )
        } else {
            if request.url.contains("//stuck") {
                self.stuck.store(true, Ordering::SeqCst);
            }
            while request.url.contains("//stuck") {
                std::thread::park();
            }
            return Failing.get_or_failure(request);
        };
        Ok(HttpResponse {
            status: 200,
            url: request.url.to_owned(),
            headers: Vec::new(),
            body: body.into_bytes(),
        })
    }
}

/// What is logged as the registry at `url` is read, by any thread, on lines
/// that hold `part`, and whether a host named `stuck` was asked.
fn registry_messages(
    url: &str,
    lines: &str,
    timeout: Duration,
    part: &str,
) -> (Vec<(log::Level, String)>, bool) {
    // Sets the recorder, which every thread logs to.
    logged(|| ());
    let client = Arc::new(Registry {
        lines: lines.to_owned(),
        stuck: AtomicBool::new(false),
    });
    let stopping = Arc::new(AtomicBool::new(false));
    let fetcher = Fetcher::new(client.clone(), 1024);
    let set = Arc::new(RegistrySet::new(
        fetcher.for_registries(client.clone(), Arc::clone(&stopping)),
        &[url.to_owned()],
        timeout,
        stopping,
    ));
    set.start_due();
    // The read holds the set until it ends.
    let end = Instant::now() + Duration::from_secs(60);
    while Arc::strong_count(&set) > 1 {
        assert!(Instant::now() < end, "the read did not end");
        std::thread::sleep(Duration::from_millis(1));
    }
    let messages = MESSAGES.lock().unwrap();
    let messages = messages
        .iter()
        .filter(|(_, _, message)| message.contains(part))
        .map(|(_, level, message)| (*level, message.clone()))
        .collect();
    (messages, client.stuck.load(Ordering::SeqCst))
}

/// The read of a registry ends with a warning of how many cards could not be
/// read. The lines are a comment, a blank line, an address the checks refuse
/// as text, a card that is read, one for the same keys, one whose name is
/// refused, one whose lookup could not start, one that fails, and one that is
/// listed twice.
#[test]
fn a_registry_read_ends_with_the_number_of_cards_not_read() {
    use log::Level::{Debug, Warn};
    let lines = "# cards\n\nhttps://10.0.0.1/\nhttps://read1.counted.test/\n\
                 https://read2.counted.test/\nhttps://refused.counted.test/\n\
                 https://busy.counted.test/\nhttps://fails.counted.test/\n\
                 https://fails.counted.test/\n";
    let url = "https://registry.counted.test/it's";
    let (messages, _) = registry_messages(url, lines, Duration::from_secs(60), "counted.test");
    let levels: Vec<_> = messages.iter().map(|(level, _)| *level).collect();
    assert_eq!(levels, [Debug, Debug, Debug, Warn, Warn], "{messages:?}");
    assert_eq!(
        messages[0].1,
        "The agent card at 'https://read2.counted.test/' is ignored, because the agent card at \
         'https://read1.counted.test/' names the same keys and was read first."
    );
    assert_eq!(
        messages[4].1,
        r"3 of the 5 agent cards in the registry at 'https://registry.counted.test/it\x27s' could not be read."
    );
    let lines = "# cards\n\nhttps://10.0.0.1/\nhttps://read.good.test/\n";
    let url = "https://registry.good.test/";
    let (messages, _) = registry_messages(url, lines, Duration::from_secs(60), "good.test");
    assert!(messages.is_empty(), "{messages:?}");
}

/// Each line about a registry or a card gives its address without the query and
/// the fragment, however the client writes it in its reason. The whole address
/// is what is counted, so two cards that differ only in the query are each
/// warned of.
#[test]
fn the_lines_of_a_registry_give_addresses_without_the_query() {
    use log::Level::{Debug, Warn};
    let lines = "https://fails.shown.test/card?part=1\nhttps://fails.shown.test/card?part=2\n\
                 HTTPS://named.shown.test/a card?part=1\nhttps://reqwest.shown.test?part=1\n\
                 https://query.shown.test/card?part=1\nhttps://refused.shown.test/card?part=1\n\
                 https://read1.shown.test/card?part=1\nhttps://read2.shown.test/card?part=2\n";
    let url = "https://registry.shown.test/list?part=1#part=2";
    let (messages, _) = registry_messages(url, lines, Duration::from_secs(60), "shown.test");
    let card = |level, address: &str, reason: &str| {
        let text = format!(
            "The agent card at '{address}' could not be read because {reason}. The signature \
             status is unaffected."
        );
        (level, text)
    };
    assert_eq!(
        messages,
        [
            card(Warn, "https://fails.shown.test/card", "failed"),
            card(Warn, "https://fails.shown.test/card", "failed"),
            card(
                Warn,
                "https://named.shown.test/a%20card",
                "the HTTP client failed"
            ),
            card(Warn, "https://reqwest.shown.test/", "no answer: no route"),
            card(
                Warn,
                "https://query.shown.test/card",
                "the HTTP client failed"
            ),
            card(Debug, "https://refused.shown.test/card", "failed"),
            (
                Debug,
                "The agent card at 'https://read2.shown.test/card' is ignored, because the agent \
                 card at 'https://read1.shown.test/card' names the same keys and was read first."
                    .to_owned()
            ),
            (
                Warn,
                "6 of the 8 agent cards in the registry at 'https://registry.shown.test/list' \
                 could not be read."
                    .to_owned()
            ),
        ]
    );
    for (host, reason) in [
        ("named", "the HTTP client failed"),
        ("reqwest", "no answer: no route"),
    ] {
        let part = format!("{host}.unread.test");
        let url = format!("https://{part}/list?part=1#part=2");
        let (messages, _) = registry_messages(&url, "", Duration::from_secs(60), &part);
        let text = format!(
            "The agent card registry at 'https://{part}/list' could not be read because \
             {reason}. The signature status is unaffected."
        );
        assert_eq!(messages, [(Warn, text)]);
    }
}

/// A reason of the element is given as it is, whatever the query.
#[test]
fn a_status_is_given_whatever_the_query_of_the_registry() {
    let fetcher = answering_fetcher(Ok(HttpResponse {
        status: 502,
        url: "https://status.test/list?2".to_owned(),
        headers: Vec::new(),
        body: Vec::new(),
    }));
    let end = Instant::now() + Duration::from_secs(60);
    let messages = logged(|| {
        fetcher.fetch_registry("https://status.test/list?2", end);
        fetcher.fetch_card("https://status.test/card?2", end);
    });
    let texts: Vec<_> = messages.iter().map(|(_, text)| text.as_str()).collect();
    assert_eq!(
        texts,
        [
            "The agent card registry at 'https://status.test/list' could not be read because the \
             response status was 502. The signature status is unaffected.",
            "The agent card at 'https://status.test/card' could not be read because the response \
             status was 502. The signature status is unaffected.",
        ]
    );
}

/// A registry that is not fetched has a line with its address, without its
/// user information, query, and fragment. One that is no address, and has an
/// `@`, is given as no more than its scheme.
#[test]
fn a_registry_that_may_not_be_fetched_is_logged_without_its_user_information() {
    for (index, (address, shown)) in [
        (
            "https://name:word@registry.test:8443/a%20b?k=v#p",
            "https://registry.test:8443/a%20b",
        ),
        (
            "http://registry.test/@list?mail=a@b",
            "http://registry.test/@list",
        ),
        (
            "https://a@corp.test:wo?rd@registry.test/list",
            "https://...",
        ),
        ("https://name:wo/rd?s@registry.test/list", "https://..."),
        ("https://name:wo#rd@registry.test/list", "https://..."),
        ("name@registry.test/list", "..."),
        ("a@b://registry.test/list", "..."),
        ("a:b@c://registry.test/list", "..."),
        ("registry.test/list?k=v&back=https://a@b.test", "..."),
        ("ftp://name:12/3@registry.test/list", "ftp://..."),
        ("registry.test/list?k=v", "registry.test/list"),
    ]
    .into_iter()
    .enumerate()
    {
        let fetcher = answering_fetcher(Err("not asked".into()));
        let messages = logged(|| {
            fetcher.fetch_registry(address, Instant::now() + Duration::from_secs(60));
        });
        let text = format!(
            "The agent card registry at '{shown}' could not be read because the address may not \
             be fetched. The signature status is unaffected."
        );
        assert_eq!(messages, [(log::Level::Warn, text)], "{index}");
    }
}

/// A read that ends where the client does not return says so, and counts the
/// cards that are left. On a busy machine the time limit can pass before the
/// client is asked, so a read where it was not is made again.
#[test]
fn a_registry_read_that_ends_early_is_a_warning() {
    let end = Instant::now() + Duration::from_secs(60);
    let (url, messages) = (0..)
        .find_map(|read| {
            assert!(Instant::now() < end, "the client was never asked");
            let part = format!("early{read}.test");
            let lines = format!("https://stuck.{part}/\nhttps://read.{part}/\n");
            let url = format!("https://registry.{part}/");
            let (messages, stuck) =
                registry_messages(&url, &lines, Duration::from_millis(50), &part);
            stuck.then_some((url, messages))
        })
        .unwrap();
    assert_eq!(
        messages,
        [
            (
                log::Level::Warn,
                format!(
                    "The read of the registry at '{url}' ended early because an earlier fetch \
                     was still running."
                )
            ),
            (
                log::Level::Warn,
                format!("2 of the 2 agent cards in the registry at '{url}' could not be read.")
            ),
        ]
    );
}

#[test]
fn a_registry_added_twice_is_read_once() {
    let element = AgentSignatureElement::builder()
        .set_http_client(Arc::new(Failing))
        .set_registry("https://one.test/")
        .set_registry("https://two.test/")
        .set_registry("https://one.test/")
        .build()
        .unwrap();
    assert_eq!(
        element.registries(),
        ["https://one.test/", "https://two.test/"]
    );
}

/// Only a signature that names an address a card could match starts a read.
/// The last names a key directory, so the ones before it are shown to have
/// come as far. A read counts as started before the request goes on, so no
/// time passes in this.
#[test]
fn only_a_signature_a_card_could_match_starts_a_read() {
    const REGISTRY: &str = "https://registry.trigger.test/cards";
    let client = Arc::new(Scripted {
        documents: HashMap::new(),
        failures: Mutex::default(),
        calls: Mutex::default(),
    });
    let harness = Harness::new(|builder| {
        builder
            .set_http_client(client.clone())
            .set_registry(REGISTRY)
    });
    let agents = [
        "https://card.test/card\";type=\"cimd",
        "data:application/http-message-signatures-directory+json,{}",
    ];
    for agent in agents {
        process_unsigned(&harness.pipeline, agent, "k");
    }
    // Made too long ago, and it has expired.
    harness.process(SIGNED_AT - 86400, 60);
    assert!(!harness.element.has_started_a_read());
    process_unsigned(&harness.pipeline, "https://trigger.test", "k");
    assert!(harness.element.has_started_a_read());
}

/// The limits on fetches of an element that sets none.
const DEFAULT_LIMITS: FetchLimits = FetchLimits {
    running: DEFAULT_MAXIMUM_FETCHES,
    per_second: DEFAULT_MAXIMUM_FETCHES_PER_SECOND,
};

/// A cache whose fetches use `client`.
fn cache_with(client: Arc<dyn HttpClient>) -> DirectoryCache {
    let fetcher = Fetcher::new(client, 1024);
    let times = CacheTimes {
        lifetime: TimeDelta::hours(24),
        negative_lifetime: TimeDelta::minutes(5),
        fetch_timeout: Duration::from_secs(60),
    };
    let limits = FetchLimits {
        per_second: MOST_FETCHES,
        ..DEFAULT_LIMITS
    };
    DirectoryCache::new(Arc::new(fetcher), 1000, times, limits)
}

/// The directory at `url`, waited for as long as `budget`.
fn look_up(cache: &DirectoryCache, url: &str, budget: Duration) -> Lookup {
    let agent = SignatureAgentEntry {
        label: "agent1".to_owned(),
        value: AGENT.to_owned(),
        agent_type: AGENT_TYPE_DIRECTORY.to_owned(),
        key_url: Some(url.to_owned()),
        inline_directory: None,
    };
    cache.lookup(&agent, Instant::now() + budget, &no_request())
}

/// A fetch refused at the limit, whose line the logger panics for, is settled,
/// so it is tried again once a fetch may start.
#[test]
fn a_refused_fetch_settles_where_the_logger_panics() {
    // Sets the recorder, which every thread logs to.
    logged(|| ());
    let client = Arc::new(Waiting::default());
    // No more start until the timer moves.
    let running = Arc::new(AtomicU64::new(0));
    let fetcher = Fetcher::new(client.clone(), 1024).with_timer(timer(&running));
    let times = CacheTimes {
        lifetime: TimeDelta::hours(24),
        negative_lifetime: TimeDelta::minutes(5),
        fetch_timeout: Duration::from_secs(60),
    };
    let cache = DirectoryCache::new(Arc::new(fetcher), 1000, times, DEFAULT_LIMITS);
    for i in 0..MAXIMUM_FETCHES_RUNNING {
        look_up(&cache, &format!("https://a{i}.test/"), Duration::ZERO);
    }
    let url = format!("https://{LOGGER_PANICS}/refused");
    let refused = catch_unwind(AssertUnwindSafe(|| look_up(&cache, &url, Duration::ZERO)));
    assert!(refused.is_err());
    client.released.store(true, Ordering::SeqCst);
    running.store(1, Ordering::SeqCst);
    for i in 0..MAXIMUM_FETCHES_RUNNING {
        let url = format!("https://a{i}.test/");
        look_up(&cache, &url, Duration::from_secs(30));
    }
    // A place is given back just after its fetch settles. Until one is, each
    // try is refused, and the logger panics for the line that says so.
    let guard = Instant::now() + Duration::from_secs(60);
    let settled = loop {
        let tried = catch_unwind(AssertUnwindSafe(|| {
            look_up(&cache, &url, Duration::from_secs(60))
        }));
        if let Ok(settled) = tried {
            break settled;
        }
        assert!(Instant::now() < guard, "no place was given back");
        std::thread::sleep(Duration::from_millis(5));
    };
    assert!(matches!(settled, Lookup::Resolved(_)));
}

/// A fetch that another takes the place of settles at once, though its client
/// has not returned, and isn't remembered.
#[test]
fn a_fetch_whose_place_is_taken_settles_and_is_tried_again() {
    let client = Arc::new(Waiting::default());
    let running = Arc::new(AtomicU64::new(0));
    let fetcher = Fetcher::new(client.clone(), 1024).with_timer(timer(&running));
    let times = CacheTimes {
        lifetime: TimeDelta::hours(24),
        negative_lifetime: TimeDelta::minutes(5),
        fetch_timeout: Duration::from_secs(60),
    };
    let one = FetchLimits {
        running: 1,
        per_second: 1,
    };
    assert!(FAIR_FETCH_TIME <= Duration::from_secs(1));
    let cache = DirectoryCache::new(Arc::new(fetcher), 10, times, one);
    let look_up = |name: &str| look_up(&cache, &format!("https://{name}.test/"), Duration::ZERO);
    let reason = |found: Lookup| match found {
        Lookup::Resolved(entry) => entry.failure_reason.clone(),
        Lookup::Pending => None,
    };
    assert_eq!(reason(look_up("first")), None);
    let refused = Some("too many fetches have started".to_owned());
    assert_eq!(reason(look_up("second")), refused);
    running.store(1, Ordering::SeqCst);
    assert_eq!(reason(look_up("second")), None);
    // The first has settled, so it is tried again, and there is no place yet.
    assert_eq!(reason(look_up("first")), refused);
    client.released.store(true, Ordering::SeqCst);
}

/// A fetch whose line the logger panics for settles and gives its place back,
/// so more of them than may run at once each settle.
#[test]
fn a_fetch_settles_where_the_logger_panics() {
    // Sets the recorder, which every thread logs to.
    logged(|| ());
    let cache = cache_with(Arc::new(Failing));
    for i in 0..=MAXIMUM_FETCHES_RUNNING {
        let url = format!("https://{LOGGER_PANICS}/{i}");
        let Lookup::Resolved(entry) = look_up(&cache, &url, Duration::from_secs(5)) else {
            panic!("fetch {i} should have settled");
        };
        let reason = entry.failure_reason.as_deref();
        assert_eq!(reason, Some("the fetch did not complete"), "{i}");
    }
}

/// A fetch that settles where the logger panics is dated on the timer, so it
/// is remembered for the negative cache lifetime and then tried again.
#[test]
fn a_fetch_the_logger_panics_for_is_remembered_on_the_timer() {
    // Sets the recorder, which every thread logs to.
    logged(|| ());
    let client = Arc::new(Answering {
        answer: Err(HttpFailure {
            reason: "failed".to_owned(),
            not_started: false,
            not_tried: false,
        }),
        calls: AtomicUsize::new(0),
    });
    let day = 24 * 60 * 60;
    let running = Arc::new(AtomicU64::new(day));
    let fetcher = Fetcher::new(client.clone(), 1024).with_timer(timer(&running));
    let times = CacheTimes {
        lifetime: TimeDelta::hours(24),
        negative_lifetime: TimeDelta::minutes(5),
        fetch_timeout: Duration::from_secs(60),
    };
    let cache = DirectoryCache::new(Arc::new(fetcher), 10, times, DEFAULT_LIMITS);
    let url = format!("https://{LOGGER_PANICS}/dated");
    for (passed, calls) in [(0, 1), (299, 1), (300, 2)] {
        running.store(day + passed, Ordering::SeqCst);
        let settled = look_up(&cache, &url, Duration::from_secs(30));
        assert!(matches!(settled, Lookup::Resolved(_)), "{passed}");
        assert_eq!(client.calls.load(Ordering::SeqCst), calls, "{passed}");
    }
}

/// A client that panics.
struct Panicking;

impl HttpClient for Panicking {
    fn get(&self, _: &HttpRequest<'_>) -> Result<HttpResponse, String> {
        panic!("the client panicked, as intended")
    }
}

/// A fetch whose client panics was tried and failed, so it is a warning.
#[test]
fn a_fetch_that_does_not_complete_is_a_warning() {
    // Sets the recorder, which every thread logs to.
    logged(|| ());
    let url = "https://client-panics.test/keys";
    let cache = cache_with(Arc::new(Panicking));
    let settled = look_up(&cache, url, Duration::from_secs(30));
    assert!(matches!(settled, Lookup::Resolved(_)));
    let messages = MESSAGES.lock().unwrap().clone();
    let levels: Vec<_> = messages
        .iter()
        .filter(|(_, _, text)| text.contains(url) && text.contains("the fetch did not complete"))
        .map(|(_, level, _)| *level)
        .collect();
    assert_eq!(levels, [log::Level::Warn]);
}

/// A registry read whose line the logger panics for settles, so a request
/// does not wait for it to the end of the wait budget.
#[test]
fn a_registry_read_settles_where_the_logger_panics() {
    // Sets the recorder, which every thread logs to.
    logged(|| ());
    let budget = Duration::from_secs(10);
    let harness = Harness::new(|builder| {
        builder
            .set_wait_budget(budget)
            .set_registry(format!("https://{LOGGER_PANICS}/cards"))
    });
    let started = Instant::now();
    assert_eq!(harness.reason(), REASON_VERIFIED);
    assert!(started.elapsed() < budget);
}

/// The check at start up logs its own result and nothing else, and a request
/// that then names the address it could not reach still warns.
#[test]
fn the_reachability_check_uses_up_no_warning() {
    let agent = "https://checked.test";
    let url = format!("{agent}/.well-known/http-message-signatures-directory");
    // Sets the recorder, which every thread logs to.
    logged(|| ());
    let levels = || -> Vec<log::Level> {
        let messages = MESSAGES.lock().unwrap();
        messages
            .iter()
            .filter(|(_, _, message)| message.contains(&url))
            .map(|(_, level, _)| *level)
            .collect()
    };
    let client = Arc::new(Answering {
        answer: Err("failed".into()),
        calls: AtomicUsize::new(0),
    });
    let harness = Harness::new(|builder| {
        builder
            .set_http_client(client)
            .set_reachability_check_url(&url)
    });
    let deadline = Instant::now() + Duration::from_secs(20);
    while !levels().contains(&log::Level::Error) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(levels(), [log::Level::Error]);
    process_unsigned(&harness.pipeline, agent, "k");
    assert_eq!(levels(), [log::Level::Error, log::Level::Warn]);
}

/// An address a warning was written for is remembered as its digest, however
/// long it is, and two that differ only at their ends are two addresses.
#[test]
fn a_logged_address_is_remembered_as_its_digest() {
    let set = Mutex::<LoggedKeys>::default();
    let now = Instant::now();
    let long = "a".repeat(100_000);
    assert!(remember_once(&set, &long, now));
    assert!(remember_once(&set, &format!("{long}b"), now));
    assert!(!remember_once(&set, &long, now));
    let digests = &set.lock().unwrap().digests;
    let lengths: Vec<usize> = digests.iter().map(|digest| digest.len()).collect();
    assert_eq!(lengths, [32, 32]);
}

/// The check at start up escapes and shortens the reason it logs.
#[test]
fn the_reachability_check_escapes_its_reason() {
    // Sets the recorder, which every thread logs to.
    logged(|| ());
    let url = "https://odd.test/keys";
    let client = Arc::new(Answering {
        answer: Ok(HttpResponse {
            status: 200,
            url: url.to_owned(),
            headers: vec![(
                "Content-Type".to_owned(),
                format!("a\n{}", "b".repeat(1000)),
            )],
            ..HttpResponse::default()
        }),
        calls: AtomicUsize::new(0),
    });
    let _harness = Harness::new(|builder| {
        builder
            .set_http_client(client)
            .set_reachability_check_url(url)
    });
    let deadline = Instant::now() + Duration::from_secs(20);
    let message = loop {
        let messages = MESSAGES.lock().unwrap();
        let found = messages.iter().find(|(_, _, text)| text.contains(url));
        if let Some((_, _, text)) = found {
            break text.clone();
        }
        drop(messages);
        assert!(Instant::now() < deadline, "the check logged nothing");
        std::thread::sleep(Duration::from_millis(5));
    };
    assert!(message.contains("a\\x0abbb"), "{message}");
    assert!(message.contains("bbb.... Unless"), "{message}");
    assert!(message.len() < 800, "{message}");
}

/// Logged text ends before an escape that would take it past 200 characters.
#[test]
fn an_escape_is_never_cut_in_two() {
    let letters = |count: usize| "a".repeat(count);
    for (text, expected) in [
        (letters(200), letters(200)),
        (letters(201), letters(200) + "..."),
        (letters(196) + "\n", letters(196) + "\\x0a"),
        (letters(197) + "\n", letters(197) + "..."),
        (letters(199) + "\n", letters(199) + "..."),
        (letters(199) + "\\", letters(199) + "..."),
        (letters(199) + "\u{e9}", letters(199) + "\u{e9}"),
    ] {
        assert_eq!(loggable(&text), expected, "{text:?}");
    }
}

/// A client whose requests wait until it lets them go.
#[derive(Default)]
struct Waiting {
    released: AtomicBool,
}

impl HttpClient for Waiting {
    fn get(&self, _request: &HttpRequest<'_>) -> Result<HttpResponse, String> {
        while !self.released.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(5));
        }
        Err("failed".to_owned())
    }
}

/// The debug messages about key times and about too many fetches escape the
/// address too.
#[test]
fn an_address_is_escaped_in_a_debug_message() {
    let url = "https://agent.test/x'\\";
    let escaped = r"'https://agent.test/x\x27\\'";
    let fetcher = answering_fetcher(Ok(HttpResponse {
        status: 200,
        url: url.to_owned(),
        headers: vec![("Content-Type".to_owned(), JSON_MEDIA_TYPE.to_owned())],
        body: br#"{"keys":[{"kty":"OKP","crv":"Ed25519","x":"AA","nbf":1735689600000}]}"#.to_vec(),
    }));
    let times = logged(|| {
        let deadline = Instant::now() + Duration::from_secs(60);
        fetcher.fetch(url, AGENT_TYPE_JWKS_URI, deadline);
    });
    let expected = format!("{escaped} carried key times in milliseconds");
    assert_eq!(times.len(), 1, "{times:?}");
    assert!(times[0].1.contains(&expected), "{times:?}");

    let client = Arc::new(Waiting::default());
    let fetcher = Fetcher::new(client.clone(), 1024).with_timer(timer(&Arc::default()));
    let cache = DirectoryCache::new(
        Arc::new(fetcher),
        MAXIMUM_FETCHES_RUNNING + 1,
        CacheTimes {
            lifetime: TimeDelta::hours(1),
            negative_lifetime: TimeDelta::hours(1),
            fetch_timeout: Duration::from_secs(60),
        },
        FetchLimits {
            per_second: 1,
            ..DEFAULT_LIMITS
        },
    );
    let look_up = |url: String| {
        let agent = SignatureAgentEntry {
            label: "agent1".to_owned(),
            value: AGENT.to_owned(),
            agent_type: AGENT_TYPE_DIRECTORY.to_owned(),
            key_url: Some(url),
            inline_directory: None,
        };
        cache.lookup(&agent, Instant::now(), &no_request());
    };
    for i in 0..MAXIMUM_FETCHES_RUNNING {
        look_up(format!("https://a{i}.test/"));
    }
    let refused = logged(|| look_up(url.to_owned()));
    client.released.store(true, Ordering::SeqCst);
    let expected = format!("{escaped} was not fetched");
    assert!(!refused.is_empty());
    for (_, message) in refused {
        assert!(message.contains(&expected), "{message}");
    }
}

/// Process a request that names `agent` and a key, whose signature is no
/// signature of any key.
fn process_unsigned(pipeline: &Arc<Pipeline>, agent: &str, key_id: &str) {
    let input = format!(
        "sig1=(\"@authority\" \"signature-agent\";key=\"agent1\");created={SIGNED_AT};\
         expires={};keyid=\"{key_id}\";tag=\"web-bot-auth\"",
        SIGNED_AT + 86400
    );
    let evidence = Evidence::builder()
        .add(EVIDENCE_SIGNATURE_KEY, "sig1=:AAAA:")
        .add(EVIDENCE_SIGNATURE_INPUT_KEY, input)
        .add(EVIDENCE_SIGNATURE_AGENT_KEY, format!("agent1=\"{agent}\""))
        .add(EVIDENCE_HOST_KEY, "example.com")
        .build();
    let mut data = pipeline.create_flow_data_with(evidence);
    data.process().unwrap();
}

/// A shared secret is a warning once for each key id up to the limit. A
/// repeat, and every key id after that, is a debug message, and the first key
/// id is still remembered then.
#[test]
fn a_shared_secret_is_a_warning_once_for_each_key_id_up_to_the_limit() {
    let beyond = 5;
    let keys: Vec<String> = (0..MAXIMUM_LOGGED_KEYS + beyond)
        .map(|i| format!("{{\"kty\":\"oct\",\"kid\":\"k{i}\",\"k\":\"c2VjcmV0\"}}"))
        .collect();
    let client = Arc::new(Answering {
        answer: Ok(HttpResponse {
            status: 200,
            url: DIRECTORY_URL.to_owned(),
            headers: vec![("Content-Type".to_owned(), DIRECTORY_MEDIA_TYPE.to_owned())],
            body: format!("{{\"keys\":[{}]}}", keys.join(",")).into_bytes(),
        }),
        calls: AtomicUsize::new(0),
    });
    let harness = Harness::new(|builder| builder.set_http_client(client));
    let level = |key_id: String| {
        let messages = logged(|| process_unsigned(&harness.pipeline, AGENT, &key_id));
        let levels: Vec<log::Level> = messages
            .iter()
            .filter(|(_, message)| message.contains(&format!("key id '{key_id}'")))
            .map(|(level, _)| *level)
            .collect();
        assert_eq!(levels.len(), 1, "{key_id}: {messages:?}");
        levels[0]
    };
    assert_eq!(level("k0".to_owned()), log::Level::Warn);
    assert_eq!(level("k0".to_owned()), log::Level::Debug);
    for i in 1..MAXIMUM_LOGGED_KEYS + beyond {
        let expected = if i < MAXIMUM_LOGGED_KEYS {
            log::Level::Warn
        } else {
            log::Level::Debug
        };
        assert_eq!(level(format!("k{i}")), expected, "k{i}");
    }
    assert_eq!(level("k0".to_owned()), log::Level::Debug);
}

/// The levels of the one message that each request with the key id `k` logs,
/// for two requests one after the other, one a second before the hour, and one after it.
fn levels_over_an_hour(harness: &Harness) -> Vec<log::Level> {
    let hour = WARNINGS_RESET_MINUTES * 60;
    [0, 0, hour - 1, 1]
        .into_iter()
        .map(|seconds| {
            harness.running.fetch_add(seconds, Ordering::SeqCst);
            let messages = logged(|| process_unsigned(&harness.pipeline, AGENT, "k"));
            assert_eq!(messages.len(), 1, "{messages:?}");
            messages[0].0
        })
        .collect()
}

/// What `levels_over_an_hour` gives for a warning written once an hour.
const WARNED_ONCE_AN_HOUR: [log::Level; 4] = [
    log::Level::Warn,
    log::Level::Debug,
    log::Level::Debug,
    log::Level::Warn,
];

/// A shared secret is warned of again after an hour.
#[test]
fn a_shared_secret_is_warned_of_again_after_an_hour() {
    let client = Arc::new(Answering {
        answer: Ok(HttpResponse {
            status: 200,
            url: DIRECTORY_URL.to_owned(),
            headers: vec![("Content-Type".to_owned(), DIRECTORY_MEDIA_TYPE.to_owned())],
            body: br#"{"keys":[{"kty":"oct","kid":"k","k":"c2VjcmV0"}]}"#.to_vec(),
        }),
        calls: AtomicUsize::new(0),
    });
    let harness = Harness::new(|builder| builder.set_http_client(client));
    assert_eq!(levels_over_an_hour(&harness), WARNED_ONCE_AN_HOUR);
}

/// A directory that is still being fetched is warned of again after an hour.
#[test]
fn a_pending_directory_is_warned_of_again_after_an_hour() {
    let client = Arc::new(Waiting::default());
    let harness = Harness::new(|builder| {
        builder
            .set_http_client(client.clone())
            .set_wait_budget(Duration::from_millis(1))
    });
    let levels = levels_over_an_hour(&harness);
    client.released.store(true, Ordering::SeqCst);
    assert_eq!(levels, WARNED_ONCE_AN_HOUR);
}

/// A client that serves documents by address, fails the first requests for
/// some, and counts the requests for each.
struct Scripted {
    documents: HashMap<&'static str, (&'static str, String)>,
    failures: Mutex<HashMap<&'static str, Vec<HttpFailure>>>,
    calls: Mutex<HashMap<String, usize>>,
}

impl Scripted {
    fn calls(&self, url: &str) -> usize {
        self.calls.lock().unwrap().get(url).copied().unwrap_or(0)
    }
}

impl HttpClient for Scripted {
    fn get(&self, request: &HttpRequest<'_>) -> Result<HttpResponse, String> {
        self.get_or_failure(request)
            .map_err(|failure| failure.reason)
    }

    fn get_or_failure(&self, request: &HttpRequest<'_>) -> Result<HttpResponse, HttpFailure> {
        *self
            .calls
            .lock()
            .unwrap()
            .entry(request.url.to_owned())
            .or_default() += 1;
        let mut failures = self.failures.lock().unwrap();
        if let Some(failure) = failures.get_mut(request.url).and_then(Vec::pop) {
            return Err(failure);
        }
        let (content_type, body) = self.documents.get(request.url).ok_or("nothing is there")?;
        Ok(HttpResponse {
            status: 200,
            url: request.url.to_owned(),
            headers: vec![("Content-Type".to_owned(), (*content_type).to_owned())],
            body: body.clone().into_bytes(),
        })
    }
}

/// A registry, or a card it lists, whose host name lookup could not start is
/// not read again in the same hour. The signature is verified either way.
#[test]
fn a_registry_or_card_whose_lookup_could_not_start_waits_for_the_next_read() {
    const REGISTRY: &str = "https://registry.test/cards";
    const CARD: &str = "https://signature-agent.test/card";
    let public = Ed25519KeyPair::from_seed_unchecked(&ED25519_SEED).unwrap();
    let x = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(public.public_key());
    // The address whose first request is refused, and how often each address
    // is asked for over three requests. A second request would be answered.
    for (fails, registry_calls, card_calls) in [(REGISTRY, 1, 0), (CARD, 1, 1)] {
        let client = Arc::new(Scripted {
            documents: HashMap::from([
                (
                    DIRECTORY_URL,
                    (
                        DIRECTORY_MEDIA_TYPE,
                        format!(
                            "{{\"keys\":[{{\"kty\":\"OKP\",\"crv\":\"Ed25519\",\"x\":\"{x}\"}}]}}"
                        ),
                    ),
                ),
                (REGISTRY, (REGISTRY_MEDIA_TYPE, format!("{CARD}\n"))),
                (
                    CARD,
                    (
                        JSON_MEDIA_TYPE,
                        format!(
                            "{{\"client_id\":\"{CARD}\",\"client_name\":\"Test Agent\",\
                             \"jwks_uri\":\"{DIRECTORY_URL}\"}}"
                        ),
                    ),
                ),
            ]),
            failures: Mutex::new(HashMap::from([(
                fails,
                vec![HttpFailure {
                    reason: "refused".to_owned(),
                    not_started: true,
                    not_tried: false,
                }],
            )])),
            calls: Mutex::new(HashMap::new()),
        });
        let harness = Harness::new(|builder| {
            builder
                .set_http_client(client.clone())
                .set_registry(REGISTRY)
        });
        for _ in 0..3 {
            let data = harness.data(SIGNED_AT, 3600);
            assert_eq!(
                data.agent_signature_reason().value().unwrap(),
                REASON_VERIFIED,
                "{fails}"
            );
            assert!(data.agent_signature_name().value().is_err(), "{fails}");
        }
        assert_eq!(client.calls(REGISTRY), registry_calls, "{fails}");
        assert_eq!(client.calls(CARD), card_calls, "{fails}");
        harness.running.fetch_add(60 * 60, Ordering::SeqCst);
        let data = harness.data(SIGNED_AT, 3600);
        assert_eq!(data.agent_signature_name().value().unwrap(), "Test Agent");
    }
}

/// Wait for the background fetches to reach `count`.
fn wait_for_fetches(harness: &Harness, count: usize) {
    for _ in 0..1000 {
        if harness.fetches() >= count {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("only {} fetches were made", harness.fetches());
}
