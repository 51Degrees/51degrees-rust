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

//! The two Human Confidence gate examples, each started as its own process,
//! as a person starts it, with `_51DEGREES_CLOUD_ENDPOINT` naming a
//! stand-in for the cloud on this machine. No real cloud service is called.
//! Each test fails if the example panics.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Router;

const STEP1: &str = env!("CARGO_BIN_EXE_human-confidence-gate");
const JA4: &str = env!("CARGO_BIN_EXE_human-confidence-ja4-gate");
const LICENSE: &str = "AQTestLicenseKey";
const RESOURCE: &str = "AQTestResourceKey";
const SEALED: &str = "sealedResultNotReal_0123456789";

/// One call the stand-in received.
#[derive(Clone, Debug)]
struct Call {
    path: String,
    query: String,
    headers: HashMap<String, String>,
    body: String,
    form: Vec<(String, String)>,
}

impl Call {
    fn get(&self, name: &str) -> Option<&str> {
        self.form
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    fn all(&self, name: &str) -> Vec<&str> {
        self.form
            .iter()
            .filter(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
            .collect()
    }
}

/// What the stand-in sends back: a status and a body, or nothing at all.
type Answer = fn(&Call) -> Option<(u16, String)>;

/// A stand-in for the cloud that records each call and answers it.
struct StandIn {
    base: String,
    calls: Arc<Mutex<Vec<Call>>>,
    server: tokio::task::JoinHandle<()>,
}

impl StandIn {
    async fn start(answer: Answer) -> StandIn {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let state = (calls.clone(), answer);
        let app = Router::new().fallback(record).with_state(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/api/v4/", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        StandIn {
            base,
            calls,
            server,
        }
    }

    fn calls(&self) -> Vec<Call> {
        self.calls.lock().unwrap().clone()
    }

    fn calls_to(&self, end: &str) -> Vec<Call> {
        let calls = self.calls().into_iter();
        calls.filter(|call| call.path.ends_with(end)).collect()
    }
}

impl Drop for StandIn {
    fn drop(&mut self) {
        self.server.abort();
    }
}

async fn record(
    State((calls, answer)): State<(Arc<Mutex<Vec<Call>>>, Answer)>,
    request: Request,
) -> Response {
    let (parts, body) = request.into_parts();
    let body = axum::body::to_bytes(body, usize::MAX)
        .await
        .unwrap_or_else(|_| Bytes::new());
    let body = String::from_utf8_lossy(&body).into_owned();
    let form = reqwest::Url::parse(&format!("http://form/?{body}"))
        .unwrap()
        .query_pairs()
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    let headers = parts
        .headers
        .iter()
        .map(|(name, value)| {
            let value = String::from_utf8_lossy(value.as_bytes()).into_owned();
            (name.as_str().to_owned(), value)
        })
        .collect();
    let call = Call {
        path: parts.uri.path().to_owned(),
        query: parts.uri.query().unwrap_or_default().to_owned(),
        headers,
        body,
        form,
    };
    calls.lock().unwrap().push(call.clone());
    let Some((status, body)) = answer(&call) else {
        // No answer, so the caller's limit runs out.
        std::future::pending::<()>().await;
        unreachable!();
    };
    let status = StatusCode::from_u16(status).unwrap();
    (status, [("content-type", "application/json")], body).into_response()
}

/// An example running as its own process. Stopped when dropped, and the test
/// fails then if the example panicked.
struct Example {
    url: String,
    child: Child,
    out: Option<JoinHandle<String>>,
    err: Option<JoinHandle<String>>,
}

impl Example {
    fn start(file: &str, base: &str, env: &[(&str, &str)]) -> Example {
        Example::start_with(file, base, env, &[])
    }

    /// Starts the example with these command line arguments too. Another
    /// program can take the port before the example does, so that is tried
    /// again with another port.
    fn start_with(file: &str, base: &str, env: &[(&str, &str)], arguments: &[&str]) -> Example {
        let mut printed = String::new();
        for _ in 0..5 {
            match Example::try_start(file, base, env, arguments) {
                Ok(example) => return example,
                Err(text) => printed = text,
            }
            if !printed.contains("the port is free") {
                break;
            }
        }
        panic!("the example ended before it started serving: {printed}");
    }

    /// Starts the example, or gives what it printed when it ends first.
    fn try_start(
        file: &str,
        base: &str,
        env: &[(&str, &str)],
        arguments: &[&str],
    ) -> Result<Example, String> {
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let mut command = Command::new(file);
        command.args(arguments);
        // The test's own environment, as the other example tests pass it, so
        // Windows keeps what its networking needs, less any 51Degrees name.
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("_51DEGREES_") {
                command.env_remove(name);
            }
        }
        command
            .env("_51DEGREES_CLOUD_ENDPOINT", base)
            .env("_51DEGREES_LICENSE_KEY", LICENSE)
            .env("_51DEGREES_RESOURCE_KEY", RESOURCE)
            .env("_51DEGREES_EXAMPLE_HTTP_PORTS", port.to_string())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (name, value) in env {
            command.env(name, value);
        }
        let mut child = command.spawn().unwrap();
        let mut stderr = child.stderr.take().unwrap();
        let err = std::thread::spawn(move || {
            let mut text = String::new();
            let _ = stderr.read_to_string(&mut text);
            text
        });
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let mut printed_so_far = String::new();
        let mut err = Some(err);
        loop {
            let mut line = String::new();
            let read = stdout.read_line(&mut line).unwrap();
            printed_so_far.push_str(&line);
            if read == 0 {
                let _ = child.wait();
                return Err(err.take().unwrap().join().unwrap_or_default());
            }
            if line.contains("Open http://localhost:") {
                break;
            }
        }
        // Keep reading, so the example never blocks on a full pipe.
        let out = std::thread::spawn(move || {
            let _ = stdout.read_to_string(&mut printed_so_far);
            printed_so_far
        });
        Ok(Example {
            url: format!("http://127.0.0.1:{port}"),
            child,
            out: Some(out),
            err,
        })
    }

    /// Stops the example, and gives all it printed.
    fn stop(mut self) -> String {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let out = self.out.take().unwrap().join().unwrap();
        let err = self.err.take().unwrap().join().unwrap();
        out + &err
    }
}

impl Drop for Example {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let err = self.err.take().and_then(|err| err.join().ok());
        if !std::thread::panicking() {
            let err = err.unwrap_or_default();
            assert!(!err.contains("panicked"), "the example panicked: {err}");
        }
    }
}

/// A browser stand-in that keeps the session cookie between requests.
struct Browser {
    base: String,
    client: reqwest::Client,
    headers: Vec<(String, String)>,
    cookie: Mutex<String>,
}

impl Browser {
    fn new(example: &Example, headers: &[(&str, &str)]) -> Browser {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        Browser {
            base: example.url.clone(),
            client,
            headers: headers
                .iter()
                .map(|(name, value)| (name.to_string(), value.to_string()))
                .collect(),
            cookie: Mutex::new(String::new()),
        }
    }

    async fn visit(&self, route: &str) -> reqwest::Response {
        self.request(route, None, &[]).await
    }

    async fn request(
        &self,
        route: &str,
        form: Option<String>,
        more: &[(&str, &str)],
    ) -> reqwest::Response {
        let url = format!("{}{route}", self.base);
        let mut request = match &form {
            Some(_) => self.client.post(url),
            None => self.client.get(url),
        };
        let mut headers: Vec<(String, String)> = self.headers.clone();
        for (name, value) in more {
            headers.retain(|(key, _)| key != name);
            headers.push((name.to_string(), value.to_string()));
        }
        for (name, value) in headers {
            request = request.header(name, value);
        }
        let cookie = self.cookie.lock().unwrap().clone();
        if !cookie.is_empty() {
            request = request.header("cookie", cookie);
        }
        if let Some(form) = form {
            request = request
                .header("content-type", "application/x-www-form-urlencoded")
                .body(form);
        }
        let response = request.send().await.unwrap();
        if let Some(set) = response.headers().get("set-cookie") {
            let set = set.to_str().unwrap();
            *self.cookie.lock().unwrap() = set.split(';').next().unwrap().to_owned();
        }
        response
    }

    /// Posts a sealed value to /human-check, as the holding page does.
    async fn post(&self, sealed: &str) -> reqwest::Response {
        let form = format!("humanconfidence={}", urlencode(sealed));
        self.request("/human-check", Some(form), &[]).await
    }
}

fn urlencode(value: &str) -> String {
    let url = reqwest::Url::parse_with_params("http://form/", &[("v", value)]).unwrap();
    url.query().unwrap().trim_start_matches("v=").to_owned()
}

fn location(response: &reqwest::Response) -> Option<String> {
    let value = response.headers().get("location")?;
    Some(value.to_str().unwrap().to_owned())
}

/// A base address nothing listens on, so the cloud can't be reached. The port
/// is the client end of a connection. Both of its ends are given with the
/// address, and nothing else can listen on the port while they are open.
fn closed() -> ((TcpListener, TcpStream), String) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client_end = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let base = format!("http://{}/api/v4/", client_end.local_addr().unwrap());
    ((listener, client_end), base)
}

fn redeemed(status: &str, level: &str) -> Option<(u16, String)> {
    let body = format!(r#"{{"status":"{status}","humanConfidence":"{level}"}}"#);
    Some((200, body))
}

fn transaction_in(html: &str) -> String {
    let start = html.find(".js?transaction=").unwrap() + 16;
    let transaction = &html[start..start + 64];
    assert!(transaction.bytes().all(|b| b.is_ascii_hexdigit()));
    assert_eq!(html.as_bytes()[start + 64], b'"');
    transaction.to_owned()
}

// The step 1 gate.

#[test]
fn step1_with_no_resource_key_says_how_to_get_one_and_ends() {
    // The port is taken, so an example that starts its server ends with an
    // error.
    let taken = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = taken.local_addr().unwrap().port().to_string();
    for key in [None, Some("  ")] {
        let mut command = Command::new(STEP1);
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("_51DEGREES_") {
                command.env_remove(name);
            }
        }
        command.env("_51DEGREES_EXAMPLE_HTTP_PORTS", &port);
        if let Some(key) = key {
            command.env("_51DEGREES_RESOURCE_KEY", key);
        }
        let output = command.output().unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{}: {stderr}", output.status);
        assert!(stderr.contains("_51DEGREES_RESOURCE_KEY"), "{stderr}");
        assert!(
            stderr.contains(
                "https://51degrees.com/configure?utm_source=code&utm_medium=example\
                 &utm_campaign=51degrees-rust\
                 &utm_content=examples-human-confidence-gate-examples-src-bin-human-confidence-gate-main.rs\
                 &utm_term=resource-key-required"
            ),
            "{stderr}"
        );
        assert!(stdout.starts_with("Find out more:"), "{stdout}");
    }
}

#[tokio::test]
async fn step1_sends_an_unchecked_session_the_holding_page_with_its_transaction() {
    let cloud = StandIn::start(|_| redeemed("success", "High")).await;
    let example = Example::start(STEP1, &cloud.base, &[]);
    let browser = Browser::new(&example, &[]);
    let page = browser.visit("/products/1").await;
    assert_eq!(page.status(), 200);
    assert_eq!(page.headers()["cache-control"], "no-store");
    let cookie = page.headers()["set-cookie"].to_str().unwrap().to_owned();
    assert!(cookie.contains("HttpOnly") && cookie.contains("SameSite=Lax"));
    let html = page.text().await.unwrap();
    let transaction = transaction_in(&html);
    assert!(html.contains(&format!("/api/v4/{RESOURCE}.js")));
    assert!(html.contains("10000"));
    // A reload keeps the same transaction until it is used.
    let again = browser.visit("/products/1").await.text().await.unwrap();
    assert_eq!(transaction_in(&again), transaction);
}

#[tokio::test]
async fn step1_redeems_with_the_license_key_in_a_header_and_the_transaction_once() {
    let cloud = StandIn::start(|_| redeemed("success", "High")).await;
    let example = Example::start(STEP1, &cloud.base, &[]);
    let browser = Browser::new(&example, &[]);
    let html = browser.visit("/products/1").await.text().await.unwrap();
    let transaction = transaction_in(&html);
    let checked = browser.post(SEALED).await;
    assert_eq!(checked.status(), 204);
    assert!(checked.bytes().await.unwrap().is_empty());
    let call = &cloud.calls()[0];
    assert_eq!(call.path, "/api/v4/hc/redeem");
    assert_eq!(call.headers["x-51d-license-key"], LICENSE);
    assert_eq!(call.get("sealedResult"), Some(SEALED));
    assert_eq!(call.get("transaction"), Some(transaction.as_str()));
    assert!(!call.path.contains(LICENSE));
    assert_eq!(browser.visit("/products/1").await.status(), 200);
    let prices = browser.visit("/api/prices/1").await;
    assert_eq!(prices.status(), 200);
    assert_eq!(prices.text().await.unwrap(), r#"{"price":19.99}"#);
    // The transaction was used, so a second value has none and is not sent.
    browser.post(SEALED).await;
    assert_eq!(cloud.calls().len(), 1);
}

async fn step1_sends(answer: Answer, to: &str) {
    let cloud = StandIn::start(answer).await;
    let example = Example::start(STEP1, &cloud.base, &[]);
    let browser = Browser::new(&example, &[]);
    browser.visit("/products/1").await;
    browser.post(SEALED).await;
    let page = browser.visit("/products/1").await;
    assert_eq!(page.status(), 302);
    assert_eq!(location(&page).as_deref(), Some(to));
    assert_eq!(browser.visit("/api/prices/1").await.status(), 403);
}

#[tokio::test]
async fn step1_sends_low_to_automated_access() {
    step1_sends(|_| redeemed("success", "Low"), "/automated-access").await;
}

#[tokio::test]
async fn step1_sends_medium_to_challenge() {
    step1_sends(|_| redeemed("success", "Medium"), "/challenge").await;
}

#[tokio::test]
async fn step1_sends_a_status_other_than_success_to_challenge() {
    step1_sends(|_| redeemed("replayed", "High"), "/challenge").await;
}

#[tokio::test]
async fn step1_sends_an_error_status_to_challenge() {
    let answer: Answer = |_| {
        let body = r#"{"status":"success","humanConfidence":"High"}"#;
        Some((500, body.to_owned()))
    };
    step1_sends(answer, "/challenge").await;
}

#[tokio::test]
async fn step1_sends_an_answer_that_is_not_json_to_challenge() {
    step1_sends(|_| Some((200, "not json".to_owned())), "/challenge").await;
}

#[tokio::test]
async fn step1_counts_a_cloud_that_does_not_answer_in_time_as_medium() {
    let cloud = StandIn::start(|_| None).await;
    let example = Example::start(STEP1, &cloud.base, &[]);
    let browser = Browser::new(&example, &[]);
    browser.visit("/products/1").await;
    // The cloud never answers, so this returns only once the example stops
    // waiting for it. The limit only ends a wait that the example never ends.
    let answer = tokio::time::timeout(Duration::from_secs(60), browser.post(SEALED))
        .await
        .expect("the example stops waiting for the cloud");
    assert_eq!(answer.status(), 204);
    assert_eq!(cloud.calls_to("/hc/redeem").len(), 1);
    let page = browser.visit("/products/1").await;
    assert_eq!(location(&page).as_deref(), Some("/challenge"));
    assert_eq!(browser.visit("/api/prices/1").await.status(), 403);
}

#[tokio::test]
async fn step1_counts_a_cloud_that_cannot_be_reached_as_medium() {
    let (_held, base) = closed();
    let example = Example::start(STEP1, &base, &[]);
    let browser = Browser::new(&example, &[]);
    browser.visit("/products/1").await;
    assert_eq!(browser.post(SEALED).await.status(), 204);
    let page = browser.visit("/products/1").await;
    assert_eq!(location(&page).as_deref(), Some("/challenge"));
    assert_eq!(browser.visit("/api/prices/1").await.status(), 403);
}

const GA4_SECRET: &str = "NotARealGa4ApiSecret";

/// The GA4 settings, with the stand-in as GA4's collect address.
fn ga4_env(cloud: &StandIn) -> Vec<(&'static str, String)> {
    vec![
        ("_51DEGREES_GA4_MEASUREMENT_ID", "G-TEST123".to_owned()),
        ("_51DEGREES_GA4_API_SECRET", GA4_SECRET.to_owned()),
        (
            "_51DEGREES_GA4_ENDPOINT",
            cloud.base.replace("/api/v4/", "/mp/collect"),
        ),
    ]
}

fn borrowed<'a>(env: &'a [(&'static str, String)]) -> Vec<(&'static str, &'a str)> {
    env.iter()
        .map(|(name, value)| (*name, value.as_str()))
        .collect()
}

async fn step1_sends_to_ga4(answer: Answer, level: &str) {
    let cloud = StandIn::start(answer).await;
    let env = ga4_env(&cloud);
    let example = Example::start(STEP1, &cloud.base, &borrowed(&env));
    let browser = Browser::new(&example, &[]);
    let html = browser.visit("/products/1").await.text().await.unwrap();
    assert!(html.contains("googletagmanager.com/gtag/js?id=G-TEST123"));
    assert!(html.contains("send_page_view: false"));
    assert!(!html.contains(GA4_SECRET));
    let form = format!(
        "humanconfidence={SEALED}&ga_client_id=1234567890.1765380000&ga_session_id=1765380000"
    );
    browser.request("/human-check", Some(form), &[]).await;
    let sent = cloud.calls_to("/mp/collect");
    assert_eq!(sent.len(), 1);
    let url = reqwest::Url::parse(&format!("http://localhost/?{}", sent[0].query)).unwrap();
    let query: HashMap<_, _> = url.query_pairs().into_owned().collect();
    assert_eq!(query["measurement_id"], "G-TEST123");
    assert_eq!(query["api_secret"], GA4_SECRET);
    assert_eq!(sent[0].headers["content-type"], "application/json");
    let body: serde_json::Value = serde_json::from_str(&sent[0].body).unwrap();
    let expected = serde_json::json!({
        "client_id": "1234567890.1765380000",
        "events": [{
            "name": "fod",
            "params": { "derived_humanconfidence": level, "session_id": 1765380000 }
        }]
    });
    assert_eq!(body, expected);
}

#[tokio::test]
async fn step1_sends_high_to_ga4_as_the_page_event_with_its_client_and_session_ids() {
    let answer: Answer = |call| {
        if call.path.starts_with("/mp/collect") {
            return Some((204, String::new()));
        }
        redeemed("success", "High")
    };
    step1_sends_to_ga4(answer, "High").await;
}

#[tokio::test]
async fn step1_sends_medium_to_ga4_when_the_cloud_does_not_answer() {
    let answer: Answer = |call| {
        if call.path.starts_with("/mp/collect") {
            return Some((204, String::new()));
        }
        None
    };
    step1_sends_to_ga4(answer, "Medium").await;
}

async fn step1_sends_nothing_to_ga4(with_ga4: bool, extra: &str) {
    let answer: Answer = |call| {
        if call.path.starts_with("/mp/collect") {
            return Some((204, String::new()));
        }
        redeemed("success", "High")
    };
    let cloud = StandIn::start(answer).await;
    let env = if with_ga4 {
        ga4_env(&cloud)
    } else {
        Vec::new()
    };
    let example = Example::start(STEP1, &cloud.base, &borrowed(&env));
    let browser = Browser::new(&example, &[]);
    let html = browser.visit("/products/1").await.text().await.unwrap();
    if !with_ga4 {
        assert!(!html.contains("googletagmanager"));
    }
    let form = format!("humanconfidence={SEALED}{extra}");
    browser.request("/human-check", Some(form), &[]).await;
    assert_eq!(cloud.calls_to("/mp/collect").len(), 0);
    assert_eq!(browser.visit("/products/1").await.status(), 200);
}

#[tokio::test]
async fn step1_sends_nothing_to_ga4_without_the_ga4_settings() {
    step1_sends_nothing_to_ga4(false, "&ga_client_id=1.2").await;
}

#[tokio::test]
async fn step1_sends_nothing_to_ga4_without_a_client_id() {
    step1_sends_nothing_to_ga4(true, "").await;
}

#[tokio::test]
async fn step1_sends_nothing_to_ga4_with_a_client_id_that_is_not_one() {
    let extra = format!("&ga_client_id={}", urlencode("x\"><script>"));
    step1_sends_nothing_to_ga4(true, &extra).await;
}

async fn step1_never_sends(sealed: &str) {
    let cloud = StandIn::start(|_| redeemed("success", "High")).await;
    let example = Example::start(STEP1, &cloud.base, &[]);
    let browser = Browser::new(&example, &[]);
    browser.visit("/products/1").await;
    browser.post(sealed).await;
    assert_eq!(cloud.calls().len(), 0);
    let page = browser.visit("/products/1").await;
    assert_eq!(location(&page).as_deref(), Some("/challenge"));
}

#[tokio::test]
async fn step1_never_sends_an_empty_value_and_counts_it_as_medium() {
    step1_never_sends("").await;
}

#[tokio::test]
async fn step1_never_sends_an_oversized_value_and_counts_it_as_medium() {
    step1_never_sends(&"x".repeat(16385)).await;
}

#[tokio::test]
async fn step1_never_sends_a_value_from_a_session_with_no_transaction() {
    let cloud = StandIn::start(|_| redeemed("success", "High")).await;
    let example = Example::start(STEP1, &cloud.base, &[]);
    let browser = Browser::new(&example, &[]);
    browser.post(SEALED).await;
    assert_eq!(cloud.calls().len(), 0);
}

// The JA4 gate.

const KEYS: &str = r#"["header.user-agent","header.accept-language","header.protocol",
"header.signature","header.ja4","header.h2","header.client-ip","header.referer",
"header.cookie","header.authorization","header.proxy-authorization",
"header.request-method","header.request-path","header.request-query","query.user-agent"]"#;
const MEASURED: [(&str, &str); 2] = [
    ("x-ja4", "t13d1516h2_8daaf6152771_02713d6af862"),
    ("x-h2", "1:65536;2:0;4:6291456;6:262144|15663105|0|m,a,s,p"),
];
const JA4_ENV: [(&str, &str); 2] = [
    ("_51DEGREES_JA4_HEADER", "x-ja4"),
    ("_51DEGREES_H2_HEADER", "x-h2"),
];

fn ja4_answer(call: &Call, level: &str) -> Option<(u16, String)> {
    if call.path.ends_with("evidencekeys") {
        return Some((200, KEYS.to_owned()));
    }
    let body = format!(r#"{{"derived":{{"humanconfidence":{level}}}}}"#);
    Some((200, body))
}

#[tokio::test]
async fn ja4_sends_only_the_listed_headers_the_measured_values_and_client_ip_last() {
    let cloud = StandIn::start(|call| ja4_answer(call, r#""High""#)).await;
    let example = Example::start(JA4, &cloud.base, &JA4_ENV);
    let mut headers = MEASURED.to_vec();
    headers.extend([
        ("user-agent", "A browser"),
        ("accept-language", "en-GB"),
        ("protocol", "forged"),
        ("signature", "forged"),
        ("ja4", "forged"),
        ("h2", "forged"),
        ("authorization", "secret"),
        ("x-not-listed", "a value"),
        ("client-ip", "203.0.113.9"),
    ]);
    let browser = Browser::new(&example, &headers);
    assert_eq!(browser.visit("/products/1").await.status(), 200);
    let call = cloud.calls_to("/json").remove(0);
    assert_eq!(call.get("user-agent"), Some("A browser"));
    assert_eq!(call.get("accept-language"), Some("en-GB"));
    assert_eq!(call.all("ja4"), [MEASURED[0].1]);
    assert_eq!(call.all("h2"), [MEASURED[1].1]);
    assert_eq!(call.get("license"), Some(LICENSE));
    assert_eq!(
        call.get("values"),
        Some("derived.humanconfidence,derived.humanconfidencesource")
    );
    for name in ["protocol", "signature", "authorization", "x-not-listed"] {
        assert_eq!(call.get(name), None, "{name} was sent");
    }
    // Sent once, last, as the connection's address, never the visitor's.
    assert_eq!(call.form.last().unwrap().0, "client-ip");
    assert_eq!(call.all("client-ip"), ["127.0.0.1"]);
    assert!(!call.path.contains(LICENSE));
}

#[tokio::test]
async fn ja4_sends_the_referer_without_its_query_string() {
    let cloud = StandIn::start(|call| ja4_answer(call, r#""High""#)).await;
    let example = Example::start(JA4, &cloud.base, &JA4_ENV);
    let referer = [("referer", "https://example.com/search?q=shoes?a=1")];
    let browser = Browser::new(&example, &referer);
    browser.visit("/products/1").await;
    let call = cloud.calls_to("/json").remove(0);
    assert_eq!(call.get("referer"), Some("https://example.com/search"));
}

#[tokio::test]
async fn ja4_never_sends_the_dropped_headers_when_the_cloud_lists_them() {
    let cloud = StandIn::start(|call| ja4_answer(call, r#""High""#)).await;
    let example = Example::start(JA4, &cloud.base, &JA4_ENV);
    let dropped = [
        ("cookie", "basket=1"),
        ("authorization", "a value"),
        ("proxy-authorization", "a value"),
        ("request-method", "a value"),
        ("request-path", "a value"),
        ("request-query", "a value"),
    ];
    let browser = Browser::new(&example, &dropped);
    browser.visit("/products/1").await;
    let call = cloud.calls_to("/json").remove(0);
    for (name, _) in dropped {
        assert_eq!(call.get(name), None, "{name} was sent");
    }
}

#[tokio::test]
async fn ja4_keeps_the_answer_for_the_same_visitor_and_asks_again_for_another() {
    let cloud = StandIn::start(|call| ja4_answer(call, r#""High""#)).await;
    let example = Example::start(JA4, &cloud.base, &JA4_ENV);
    let browser = Browser::new(&example, &MEASURED);
    browser.visit("/products/1").await;
    browser.visit("/products/1").await;
    assert_eq!(browser.visit("/api/prices/1").await.status(), 200);
    assert_eq!(cloud.calls_to("/json").len(), 1);
    let another_ja4 = [("x-ja4", "another")];
    browser.request("/products/1", None, &another_ja4).await;
    assert_eq!(cloud.calls_to("/json").len(), 2);
    let another_h2 = [("x-h2", "another")];
    browser.request("/products/1", None, &another_h2).await;
    assert_eq!(cloud.calls_to("/json").len(), 3);
    // The list of headers is read once.
    assert_eq!(cloud.calls_to("/evidencekeys").len(), 1);
}

async fn ja4_sends(answer: Answer, to: &str) {
    let cloud = StandIn::start(answer).await;
    let example = Example::start(JA4, &cloud.base, &JA4_ENV);
    let browser = Browser::new(&example, &MEASURED);
    let page = browser.visit("/products/1").await;
    assert_eq!(location(&page).as_deref(), Some(to));
    assert_eq!(browser.visit("/api/prices/1").await.status(), 403);
}

#[tokio::test]
async fn ja4_sends_low_to_automated_access() {
    ja4_sends(|call| ja4_answer(call, r#""Low""#), "/automated-access").await;
}

#[tokio::test]
async fn ja4_sends_no_value_to_challenge() {
    ja4_sends(|call| ja4_answer(call, "null"), "/challenge").await;
}

#[tokio::test]
async fn ja4_sends_an_error_status_to_challenge() {
    let answer: Answer = |call| {
        if call.path.ends_with("evidencekeys") {
            return Some((200, KEYS.to_owned()));
        }
        Some((500, r#"{"derived":{"humanconfidence":"High"}}"#.to_owned()))
    };
    ja4_sends(answer, "/challenge").await;
}

#[tokio::test]
async fn ja4_counts_a_cloud_that_does_not_answer_in_time_as_medium() {
    ja4_sends(|_| None, "/challenge").await;
}

#[tokio::test]
async fn ja4_counts_a_cloud_that_cannot_be_reached_as_medium() {
    let (_held, base) = closed();
    let example = Example::start(JA4, &base, &JA4_ENV);
    let browser = Browser::new(&example, &MEASURED);
    let page = browser.visit("/products/1").await;
    assert_eq!(location(&page).as_deref(), Some("/challenge"));
    assert_eq!(browser.visit("/api/prices/1").await.status(), 403);
}

#[tokio::test]
async fn ja4_never_sends_an_oversized_body() {
    let cloud = StandIn::start(|call| ja4_answer(call, r#""High""#)).await;
    let example = Example::start(JA4, &cloud.base, &JA4_ENV);
    let long = "x".repeat(16385);
    let browser = Browser::new(&example, &[("user-agent", long.as_str())]);
    let page = browser.visit("/products/1").await;
    assert_eq!(location(&page).as_deref(), Some("/challenge"));
    assert_eq!(cloud.calls_to("/json").len(), 0);
}

// The keys as options, for both gates.

const OPTION_LICENSE: &str = "AQOptionLicenseKey";
const OPTION_RESOURCE: &str = "AQOptionResourceKey";

/// The options that give both keys, as `--name value` and as `--name=value`.
fn key_options() -> [Vec<String>; 2] {
    let named = [
        ("--resource-key", OPTION_RESOURCE),
        ("--license-key", OPTION_LICENSE),
    ];
    [
        named
            .iter()
            .flat_map(|(name, value)| [name.to_string(), value.to_string()])
            .collect(),
        named
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect(),
    ]
}

/// The environment with the variables of both keys, and with none of them.
/// An empty variable is the same as one that isn't set.
const KEY_ENVS: [&[(&str, &str)]; 2] = [
    &[],
    &[
        ("_51DEGREES_RESOURCE_KEY", ""),
        ("_51DEGREES_LICENSE_KEY", ""),
    ],
];

/// The output of an example names none of the keys.
fn assert_no_key(printed: &str) {
    for key in [LICENSE, RESOURCE, OPTION_LICENSE, OPTION_RESOURCE] {
        assert!(!printed.contains(key), "{key} was printed: {printed}");
    }
}

#[tokio::test]
async fn step1_takes_its_keys_as_options_before_the_variables() {
    for arguments in key_options() {
        let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
        for env in KEY_ENVS {
            let cloud = StandIn::start(|_| redeemed("success", "High")).await;
            let example = Example::start_with(STEP1, &cloud.base, env, &arguments);
            let browser = Browser::new(&example, &[]);
            let html = browser.visit("/products/1").await.text().await.unwrap();
            assert!(html.contains(&format!("/api/v4/{OPTION_RESOURCE}.js")));
            assert!(!html.contains(OPTION_LICENSE));
            browser.post(SEALED).await;
            let call = cloud.calls_to("/hc/redeem").remove(0);
            assert_eq!(call.headers["x-51d-license-key"], OPTION_LICENSE);
            assert_no_key(&example.stop());
        }
    }
}

#[tokio::test]
async fn ja4_takes_its_license_key_as_an_option_before_the_variable() {
    for arguments in key_options() {
        let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
        for env in KEY_ENVS {
            let env = [env, &JA4_ENV].concat();
            let cloud = StandIn::start(|call| ja4_answer(call, r#""High""#)).await;
            let example = Example::start_with(JA4, &cloud.base, &env, &arguments);
            let browser = Browser::new(&example, &MEASURED);
            assert_eq!(browser.visit("/products/1").await.status(), 200);
            let call = cloud.calls_to("/json").remove(0);
            assert_eq!(call.all("license"), [OPTION_LICENSE]);
            assert_no_key(&example.stop());
        }
    }
}

/// The line that says an option isn't one of the example's.
const OTHER_OPTION: &str = "An option given isn't one of this example's";

/// Neither an argument that isn't one of the options nor an option with an
/// empty value changes a key, and an unknown option is told of once.
#[tokio::test]
async fn other_arguments_leave_the_keys_of_the_variables() {
    let arguments = ["a-word", "--other", "--license-keys=x", "--license-key="];
    let cloud = StandIn::start(|_| redeemed("success", "High")).await;
    let example = Example::start_with(STEP1, &cloud.base, &[], &arguments);
    let browser = Browser::new(&example, &[]);
    let html = browser.visit("/products/1").await.text().await.unwrap();
    assert!(html.contains(&format!("/api/v4/{RESOURCE}.js")));
    browser.post(SEALED).await;
    let call = cloud.calls_to("/hc/redeem").remove(0);
    assert_eq!(call.headers["x-51d-license-key"], LICENSE);
    let printed = example.stop();
    assert_eq!(printed.matches(OTHER_OPTION).count(), 1, "{printed}");
    assert!(printed.contains("It takes --resource-key and --license-key."));

    let arguments = [&arguments[..], &["--resource-key=x"]].concat();
    let cloud = StandIn::start(|call| ja4_answer(call, r#""High""#)).await;
    let example = Example::start_with(JA4, &cloud.base, &JA4_ENV, &arguments);
    let browser = Browser::new(&example, &MEASURED);
    browser.visit("/products/1").await;
    let call = cloud.calls_to("/json").remove(0);
    assert_eq!(call.all("license"), [LICENSE]);
    let printed = example.stop();
    assert_eq!(printed.matches(OTHER_OPTION).count(), 1, "{printed}");
    assert!(printed.contains("It takes --license-key."));
}

/// However an unknown option is written, the example tells of it and shows
/// nothing of it.
#[tokio::test]
async fn an_unknown_option_is_told_of_without_its_text() {
    let forms: [&[&str]; 9] = [
        &["--licence-key", OPTION_LICENSE],
        &[&format!("--licence-key={OPTION_LICENSE}")],
        &[&format!("--license-key{OPTION_LICENSE}")],
        &[&format!("--license-key:{OPTION_LICENSE}")],
        &[&format!("--license-key {OPTION_LICENSE}")],
        &["-license-key", OPTION_LICENSE],
        &[&format!("-license-key={OPTION_LICENSE}")],
        &["\u{2013}license-key", OPTION_LICENSE],
        &["\u{2014}license-key", OPTION_LICENSE],
    ];
    for (file, env) in [(STEP1, &[][..]), (JA4, &JA4_ENV[..])] {
        for arguments in forms {
            let cloud = StandIn::start(|_| redeemed("success", "High")).await;
            let printed = Example::start_with(file, &cloud.base, env, arguments).stop();
            let told = printed.matches(OTHER_OPTION).count();
            assert_eq!(told, 1, "{arguments:?}: {printed}");
            assert_no_key(&printed);
        }
    }
}

/// The License Key option, in each way of giving its value, is not told of in
/// either example.
#[tokio::test]
async fn a_known_option_is_not_told_of() {
    let forms: [&[&str]; 2] = [
        &["--license-key", OPTION_LICENSE],
        &[&format!("--license-key={OPTION_LICENSE}")],
    ];
    for (file, env) in [(STEP1, &[][..]), (JA4, &JA4_ENV[..])] {
        for arguments in forms {
            let cloud = StandIn::start(|_| redeemed("success", "High")).await;
            let printed = Example::start_with(file, &cloud.base, env, arguments).stop();
            assert!(!printed.contains(OTHER_OPTION), "{arguments:?}: {printed}");
        }
    }
}

/// An option with no value ends the example before it serves, with a message
/// that names the option and no key.
#[test]
fn an_option_with_no_value_ends_the_example() {
    let resource = format!("--resource-key={OPTION_RESOURCE}");
    for (file, arguments, named) in [
        (
            STEP1,
            vec![resource.as_str(), "--license-key"],
            "--license-key",
        ),
        (
            STEP1,
            vec!["--license-key", resource.as_str()],
            "--license-key",
        ),
        (STEP1, vec!["--resource-key"], "--resource-key"),
        (
            JA4,
            vec![resource.as_str(), "--license-key"],
            "--license-key",
        ),
    ] {
        // The port is taken, so an example that goes on to serve ends too.
        let taken = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = taken.local_addr().unwrap().port().to_string();
        let output = Command::new(file)
            .args(&arguments)
            .env("_51DEGREES_LICENSE_KEY", LICENSE)
            .env("_51DEGREES_RESOURCE_KEY", RESOURCE)
            .env("_51DEGREES_EXAMPLE_HTTP_PORTS", port)
            .output()
            .unwrap();
        let printed = String::from_utf8_lossy(&output.stdout).into_owned()
            + &String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "{printed}");
        assert!(
            printed.contains(&format!("{named} needs a value")),
            "{printed}"
        );
        assert_no_key(&printed);
    }
}
