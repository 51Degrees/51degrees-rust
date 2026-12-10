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

// A Human Confidence gate in front of a retailer's product pages and price
// API, using axum, tokio and reqwest. Run it, then open
// http://localhost:5151/products/1
//
//   _51DEGREES_RESOURCE_KEY=... _51DEGREES_LICENSE_KEY=... cargo run
//
// Environment variables:
//   _51DEGREES_RESOURCE_KEY        goes in the holding page
//   _51DEGREES_LICENSE_KEY         stays on the server, and redeems
//   _51DEGREES_CLOUD_ENDPOINT      the API base, ending /api/v4/
//   _51DEGREES_EXAMPLE_HTTP_PORTS  the port, 5151 unless set
use std::collections::HashMap;
use std::env;
use std::net::{IpAddr, SocketAddr};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{ConnectInfo, DefaultBodyLimit, Form, FromRequest, Request};
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, LOCATION, SET_COOKIE};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Router;

/// An environment variable, or the default when it's unset or empty.
fn setting(name: &str, default: &str) -> String {
    env::var(name)
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| default.to_owned())
}

static CLOUD: LazyLock<String> = LazyLock::new(|| {
    let base = setting(
        "_51DEGREES_CLOUD_ENDPOINT",
        "https://cloud.51degrees.com/api/v4/",
    );
    format!("{}/", base.trim_end_matches('/'))
});
// Stays on the server.
static LICENSE: LazyLock<String> = LazyLock::new(|| setting("_51DEGREES_LICENSE_KEY", ""));
// Goes in the page.
static RESOURCE: LazyLock<String> = LazyLock::new(|| setting("_51DEGREES_RESOURCE_KEY", ""));
static PORT: LazyLock<u16> = LazyLock::new(|| {
    let ports = setting("_51DEGREES_EXAMPLE_HTTP_PORTS", "5151");
    ports
        .split(',')
        .next()
        .unwrap_or("")
        .trim()
        .parse()
        .unwrap_or(5151)
});
// Check again after 30 minutes.
const KEEP: Duration = Duration::from_secs(30 * 60);
// A slow cloud can't hold up the website longer.
const TIMEOUT: Duration = Duration::from_secs(2);
// Larger than any sealed value, never sent.
const MAX_SEALED: usize = 16384;

// One client for every call to the cloud, each limited to 2 seconds in all.
static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .timeout(TIMEOUT)
        .build()
        .expect("the HTTP client starts")
});

/// Redeems a sealed value with the cloud, for the session's transaction.
/// Returns High, Medium or Low. Medium when the cloud can't be reached or
/// doesn't answer in 2 seconds.
async fn redeem(sealed: &str, transaction: Option<String>) -> &'static str {
    // An empty or oversized value is never sent, and counts as Medium. So is
    // a value from a session with no transaction, which can't be tied to it.
    let Some(transaction) = transaction else {
        return "Medium";
    };
    if sealed.is_empty() || sealed.len() > MAX_SEALED {
        return "Medium";
    }
    let sent = CLIENT
        .post(format!("{}hc/redeem", *CLOUD))
        // The License Key goes in a header, never the URL or the page.
        .header("X-51D-License-Key", LICENSE.as_str())
        // The cloud redeems the value only for the transaction it was made for.
        .form(&[("sealedResult", sealed), ("transaction", &transaction)])
        .send()
        .await;
    let Ok(response) = sent else {
        // The cloud couldn't be reached in time, so the value is Medium.
        return "Medium";
    };
    // An error status counts as Medium.
    if !response.status().is_success() {
        return "Medium";
    }
    let Ok(json) = response.json::<serde_json::Value>().await else {
        // An answer that isn't JSON counts as Medium.
        return "Medium";
    };
    // Any status other than success counts as Medium.
    if json["status"] != "success" {
        return "Medium";
    }
    match json["humanConfidence"].as_str() {
        Some("High") => "High",
        Some("Low") => "Low",
        _ => "Medium",
    }
}

/// Percent-encodes a value, as JavaScript's encodeURIComponent does.
fn encode(value: &str) -> String {
    value
        .bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' => (byte as char).to_string(),
            b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')' => {
                (byte as char).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

/// The page an unchecked session gets. It loads the 51Degrees script with
/// the Resource Key and the session's transaction value, posts the sealed
/// value to /human-check, and reloads.
fn holding_page(transaction: &str) -> String {
    let script = format!(
        "{}{}.js?transaction={}",
        *CLOUD,
        encode(&RESOURCE),
        encode(transaction)
    );
    r#"<!doctype html>
<html lang="en"><head><meta charset="utf-8"><title>One moment</title></head>
<body><p>One moment, please.</p>
<script src="SCRIPT"></script>
<script>
var sent = false;
function send(value) {
  if (sent) return;
  sent = true;
  fetch('/human-check', {
    method: 'POST',
    headers: { 'Content-Type': 'application/x-www-form-urlencoded' },
    body: 'humanconfidence=' + encodeURIComponent(value || '')
  }).finally(function () { location.reload(); });
}
// If the script hasn't completed after 10 seconds, carry on without it.
setTimeout(function () { send(''); }, 10000);
if (typeof fod !== 'undefined') {
  fod.complete(function (data) {
    send(data.derived && data.derived.humanconfidence);
  });
}
</script></body></html>"#
        .replace("SCRIPT", &script)
}

/// The answer a session was given, until when, and for which IP address.
#[derive(Clone)]
struct Human {
    answer: &'static str,
    until: Instant,
    ip: IpAddr,
}

/// What the server keeps for a session.
#[derive(Default)]
struct Session {
    transaction: Option<String>,
    human: Option<Human>,
}

// Each session is kept on the server, under a random id in its cookie.
static SESSIONS: LazyLock<Mutex<HashMap<String, Session>>> = LazyLock::new(Default::default);

/// 32 random bytes, as hex.
fn random_hex() -> String {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).expect("the system has a random source");
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The request's session id, and the cookie to set when it's a new one.
fn session_of(headers: &HeaderMap) -> (String, Option<String>) {
    let mut sessions = SESSIONS.lock().unwrap();
    let cookies = headers.get_all("cookie").iter();
    let id = cookies
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|pair| pair.trim().strip_prefix("sid="))
        .find(|id| id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()));
    if let Some(id) = id.filter(|id| sessions.contains_key(*id)) {
        return (id.to_owned(), None);
    }
    let fresh = random_hex();
    sessions.insert(fresh.clone(), Session::default());
    let cookie = format!("sid={fresh}; Path=/; HttpOnly; SameSite=Lax");
    (fresh, Some(cookie))
}

/// The visitor's IP address. Behind a load balancer or CDN, take it from the
/// header yours sets instead.
fn ip_of(peer: SocketAddr) -> IpAddr {
    peer.ip().to_canonical()
}

/// The visitor's User-Agent, for the log.
fn user_agent_of(headers: &HeaderMap) -> String {
    let value = headers
        .get("user-agent")
        .and_then(|value| value.to_str().ok());
    value.unwrap_or_default().to_owned()
}

/// The session's answer, if it's still fresh and was given for this IP
/// address. Otherwise None, and the session counts as unchecked.
fn checked(id: &str, ip: IpAddr) -> Option<Human> {
    let sessions = SESSIONS.lock().unwrap();
    let human = sessions.get(id)?.human.clone()?;
    (human.until > Instant::now() && human.ip == ip).then_some(human)
}

/// Sends an answer.
fn send(status: StatusCode, body: &str, headers: &[(HeaderName, &str)]) -> Response {
    let mut response = (status, body.to_owned()).into_response();
    let map = response.headers_mut();
    map.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    for (name, value) in headers {
        if let Ok(value) = HeaderValue::from_str(value) {
            map.insert(name.clone(), value);
        }
    }
    response
}

/// True when the path is the prefix then one segment, as /products/1 is.
fn one_below(path: &str, prefix: &str) -> bool {
    path.strip_prefix(prefix)
        .is_some_and(|rest| !rest.is_empty() && !rest.contains('/'))
}

// Printed when the server starts, with links to follow up.
const FIND_OUT_MORE: &str = "Find out more:
\tThe Pipeline API: https://github.com/51Degrees/51degrees-rust/tree/main/pipeline-core
\tThis gate, explained: https://51degrees.com/documentation/_services__cloud__human_confidence.html?utm_source=code&utm_medium=example&utm_campaign=51degrees-rust&utm_content=examples-human-confidence-gate-examples-src-bin-human-confidence-gate-main.rs&utm_term=find-out-more-guide
\tHuman Confidence quick start: https://51degrees.com/documentation/_human_confidence__quickstart.html?utm_source=code&utm_medium=example&utm_campaign=51degrees-rust&utm_content=examples-human-confidence-gate-examples-src-bin-human-confidence-gate-main.rs&utm_term=find-out-more-quickstart
\tContact us: https://51degrees.com/contact-us?utm_source=code&utm_medium=example&utm_campaign=51degrees-rust&utm_content=examples-human-confidence-gate-examples-src-bin-human-confidence-gate-main.rs&utm_term=find-out-more-contact";

/// Every request comes here, and leaves with the session's cookie when the
/// session is new.
async fn handle(ConnectInfo(peer): ConnectInfo<SocketAddr>, request: Request) -> Response {
    let (id, cookie) = session_of(request.headers());
    let mut response = answer(&id, ip_of(peer), request).await;
    if let Some(cookie) = cookie.and_then(|cookie| HeaderValue::from_str(&cookie).ok()) {
        response.headers_mut().insert(SET_COOKIE, cookie);
    }
    response
}

/// The answer to a request, for the session with this id.
async fn answer(id: &str, ip: IpAddr, request: Request) -> Response {
    let method = request.method().clone();
    let path = request.uri().path().to_owned();

    // The holding page posts the sealed value here.
    if method == Method::POST && path == "/human-check" {
        let user_agent = user_agent_of(request.headers());
        let form = Form::<HashMap<String, String>>::from_request(request, &()).await;
        let sealed = form
            .ok()
            .and_then(|Form(mut form)| form.remove("humanconfidence"))
            .unwrap_or_default();
        // Take the transaction value out of the session, so it's used once.
        let transaction = SESSIONS
            .lock()
            .unwrap()
            .get_mut(id)
            .and_then(|session| session.transaction.take());
        let answer = redeem(&sealed, transaction).await;
        if answer == "Low" {
            println!("Low: {ip} {user_agent}");
        }
        let human = Human {
            answer,
            until: Instant::now() + KEEP,
            ip,
        };
        if let Some(session) = SESSIONS.lock().unwrap().get_mut(id) {
            session.human = Some(human);
        }
        return StatusCode::NO_CONTENT.into_response();
    }

    // Pages for people. Unchecked sessions get the holding page first.
    if method == Method::GET && one_below(&path, "/products/") {
        let Some(human) = checked(id, ip) else {
            // A random value ties the sealed value the page gets to this session.
            let transaction = SESSIONS
                .lock()
                .unwrap()
                .entry(id.to_owned())
                .or_default()
                .transaction
                .get_or_insert_with(random_hex)
                .clone();
            return send(
                StatusCode::OK,
                &holding_page(&transaction),
                &[(CACHE_CONTROL, "no-store")],
            );
        };
        if human.answer == "High" {
            return send(StatusCode::OK, "Product page with prices", &[]);
        }
        let location = if human.answer == "Low" {
            "/automated-access"
        } else {
            "/challenge"
        };
        return send(StatusCode::FOUND, "", &[(LOCATION, location)]);
    }

    // APIs answer only sessions the gate has let in.
    if method == Method::GET && one_below(&path, "/api/prices/") {
        if checked(id, ip).map(|human| human.answer) != Some("High") {
            return send(StatusCode::FORBIDDEN, "", &[]);
        }
        let price = r#"{"price":19.99}"#;
        return send(StatusCode::OK, price, &[(CONTENT_TYPE, "application/json")]);
    }
    if method == Method::GET && path == "/challenge" {
        return send(
            StatusCode::OK,
            "Your CAPTCHA, sign-in, or notice goes here.",
            &[],
        );
    }
    if method == Method::GET && path == "/automated-access" {
        return send(
            StatusCode::OK,
            "This page is for people. To use our prices in software, ask us \
             about a data license.",
            &[],
        );
    }
    send(StatusCode::NOT_FOUND, "Not found", &[])
}

#[tokio::main]
async fn main() {
    let app = Router::new()
        .fallback(handle)
        // Reads a form body of up to 64 KB.
        .layer(DefaultBodyLimit::max(65536))
        .into_make_service_with_connect_info::<SocketAddr>();
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", *PORT))
        .await
        .expect("the port is free");
    println!("Open http://localhost:{}/products/1", *PORT);
    println!("{FIND_OUT_MORE}");
    axum::serve(listener, app).await.expect("the server runs");
}
