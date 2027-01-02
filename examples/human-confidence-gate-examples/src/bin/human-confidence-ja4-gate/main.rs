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

// A Human Confidence gate for a host whose TLS terminator or load balancer
// reports the visitor's JA4 and HTTP/2 settings, using axum, tokio and
// reqwest. There is no holding page. The server sends what it measures to
// the cloud, and Human Confidence comes straight back. Run it, then open
// http://localhost:5151/products/1
//
//   _51DEGREES_LICENSE_KEY=... _51DEGREES_JA4_HEADER=x-ja4 \
//     _51DEGREES_H2_HEADER=x-h2 cargo run
//
// Environment variables:
//   _51DEGREES_LICENSE_KEY         stays on the server
//   _51DEGREES_JA4_HEADER          the request header holding the JA4
//   _51DEGREES_H2_HEADER           the request header holding the HTTP/2
//                                  settings
//   _51DEGREES_CLOUD_ENDPOINT      the API base, ending /api/v4/
//   _51DEGREES_EXAMPLE_HTTP_PORTS  the port, 5151 unless set
//
// Command line option, used in place of its variable:
//   --license-key <key>            the License Key
use std::collections::{HashMap, HashSet, VecDeque};
use std::env;
use std::net::{IpAddr, SocketAddr};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{ConnectInfo, Request};
use axum::http::header::{CONTENT_TYPE, LOCATION, SET_COOKIE};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Router;
use serde_json::Value;

/// An environment variable, or the default when it's unset or empty.
fn setting(name: &str, default: &str) -> String {
    env::var(name)
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| default.to_owned())
}

/// A key from its command line option, as `--name value` or `--name=value`,
/// or from its environment variable when the option is missing or empty. An
/// option with no value ends the example, and no message shows a key.
fn key(option: &str, variable: &str) -> String {
    let mut given = String::new();
    let mut arguments = env::args_os().skip(1);
    while let Some(argument) = arguments.next() {
        let argument = argument.to_string_lossy();
        let Some(rest) = argument.strip_prefix(option) else {
            continue;
        };
        if let Some(value) = rest.strip_prefix('=') {
            given = value.to_owned();
        } else if rest.is_empty() {
            let value = arguments.next().unwrap_or_else(|| "--".into());
            let value = value.to_string_lossy();
            if value.starts_with("--") {
                eprintln!("{option} needs a value");
                std::process::exit(2);
            }
            given = value.into_owned();
        }
    }
    if given.is_empty() {
        setting(variable, "")
    } else {
        given
    }
}

/// Says so when an option given isn't one of `options`. Nothing of what was
/// given is shown, because it can hold a key.
fn tell_of_other_options(options: &[&str]) {
    let mut arguments = env::args_os().skip(1);
    while let Some(argument) = arguments.next() {
        let argument = argument.to_string_lossy();
        if options.contains(&&*argument) {
            // Its value is the next argument.
            arguments.next();
            continue;
        }
        let name = argument.split('=').next().unwrap_or_default();
        // A dash pasted from a document can be a longer one.
        if name.starts_with(['-', '\u{2013}', '\u{2014}']) && !options.contains(&name) {
            eprintln!(
                "An option given isn't one of this example's, and is left out. It takes {}.",
                options.join(" and ")
            );
            return;
        }
    }
}

static CLOUD: LazyLock<String> = LazyLock::new(|| {
    let base = setting(
        "_51DEGREES_CLOUD_ENDPOINT",
        "https://cloud.51degrees.com/api/v4/",
    );
    format!("{}/", base.trim_end_matches('/'))
});
// Stays on the server.
static LICENSE: LazyLock<String> = LazyLock::new(|| key("--license-key", "_51DEGREES_LICENSE_KEY"));
// The request headers your TLS terminator or load balancer puts the
// visitor's JA4 and HTTP/2 settings in. Without them the answer has no
// value.
static JA4_HEADER: LazyLock<String> =
    LazyLock::new(|| setting("_51DEGREES_JA4_HEADER", "").to_lowercase());
static H2_HEADER: LazyLock<String> =
    LazyLock::new(|| setting("_51DEGREES_H2_HEADER", "").to_lowercase());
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
const VALUES: &str = "derived.humanconfidence,derived.humanconfidencesource";
// Ask the cloud again after 30 minutes.
const KEEP: Duration = Duration::from_secs(30 * 60);
// The oldest session makes room for a new one.
const MAX_SESSIONS: usize = 10_000;
// A slow cloud can't hold up the website longer.
const TIMEOUT: Duration = Duration::from_secs(2);
// Larger than any browser sends, never forwarded.
const MAX_BODY: usize = 16384;
// Headers that are never sent, even when the cloud lists them. protocol and
// the request- names describe the connection and the request, which only the
// server knows. Send the signature headers only if your server verifies Web
// Bot Auth.
const DROPPED: [&str; 13] = [
    "cookie",
    "authorization",
    "proxy-authorization",
    "protocol",
    "request-method",
    "request-path",
    "request-query",
    "id.usage",
    "id.email",
    "id.salt",
    "signature",
    "signature-input",
    "signature-agent",
];

// One client for every call to the cloud, each limited to 2 seconds in all.
static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .timeout(TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("the HTTP client starts")
});

/// Calls the cloud. Returns the JSON answer, or None for an error status or
/// an answer that isn't JSON. An error only when the cloud can't be reached
/// or doesn't answer in 2 seconds.
async fn cloud(request: reqwest::Request) -> Result<Option<Value>, reqwest::Error> {
    let response = CLIENT.execute(request).await?;
    let ok = response.status().is_success();
    let text = response.text().await?;
    if !ok {
        return Ok(None);
    }
    Ok(serde_json::from_str(&text).ok())
}

// The request headers the cloud uses, read on the first check and kept.
static HEADER_NAMES: Mutex<Option<HashSet<String>>> = Mutex::new(None);

/// The names of the request headers the cloud uses. Only these are sent.
/// None when the cloud gave no list.
async fn cloud_headers() -> Result<Option<HashSet<String>>, reqwest::Error> {
    if let Some(names) = HEADER_NAMES.lock().unwrap().clone() {
        return Ok(Some(names));
    }
    let request = CLIENT.get(format!("{}evidencekeys", *CLOUD)).build()?;
    let Some(Value::Array(keys)) = cloud(request).await? else {
        return Ok(None);
    };
    let names: HashSet<String> = keys
        .iter()
        .filter_map(Value::as_str)
        .filter_map(|key| key.strip_prefix("header."))
        .map(str::to_lowercase)
        .collect();
    *HEADER_NAMES.lock().unwrap() = Some(names.clone());
    Ok(Some(names))
}

/// The visitor's IP address, JA4 and HTTP/2 settings, as your server sees
/// them. Behind a load balancer or CDN, take the address from the header
/// yours sets instead.
#[derive(Clone, PartialEq)]
struct Visitor {
    ip: IpAddr,
    ja4: Option<String>,
    h2: Option<String>,
}

fn visitor(peer: SocketAddr, headers: &HeaderMap) -> Visitor {
    let measured = |name: &str| {
        let value = headers.get(name).filter(|_| !name.is_empty())?;
        let value = value.to_str().ok().filter(|value| !value.is_empty())?;
        Some(value.to_owned())
    };
    Visitor {
        // IPv4 addresses can arrive written as IPv6, ::ffff:a.b.c.d
        ip: peer.ip().to_canonical(),
        ja4: measured(&JA4_HEADER),
        h2: measured(&H2_HEADER),
    }
}

/// The answer a session was given, until when, and for which visitor.
#[derive(Clone)]
struct Human {
    answer: String,
    until: Instant,
    visitor: Visitor,
}

/// Asks the cloud for the visitor's Human Confidence. The answer to keep
/// in the session is Medium when the cloud can't be reached or doesn't
/// answer in time.
async fn human_check(visitor: Visitor, headers: &HeaderMap) -> Human {
    let checked = async {
        let Some(names) = cloud_headers().await? else {
            return Ok(None);
        };
        let mut evidence: Vec<(String, String)> = Vec::new();
        for name in headers.keys().map(HeaderName::as_str) {
            // Only your TLS terminator's values count, never ones the
            // visitor sends, and the address is the connection's.
            let kept = names.contains(name)
                && !DROPPED.contains(&name)
                && !["ja4", "h2", "client-ip"].contains(&name);
            if let Some(value) = headers.get(name).filter(|_| kept) {
                if let Ok(mut value) = value.to_str() {
                    // The address of the page before, without its query
                    // string.
                    if name == "referer" {
                        value = value.split('?').next().unwrap_or_default();
                    }
                    evidence.push((name.to_owned(), value.to_owned()));
                }
            }
        }
        if let Some(ja4) = &visitor.ja4 {
            evidence.push(("ja4".to_owned(), ja4.clone()));
        }
        if let Some(h2) = &visitor.h2 {
            evidence.push(("h2".to_owned(), h2.clone()));
        }
        // The License Key goes in the body, never the URL.
        evidence.push(("license".to_owned(), LICENSE.clone()));
        evidence.push(("values".to_owned(), VALUES.to_owned()));
        // The connection's address, never one the visitor sends, set last.
        evidence.push(("client-ip".to_owned(), visitor.ip.to_string()));
        let request = CLIENT
            .post(format!("{}json", *CLOUD))
            .form(&evidence)
            .build()?;
        // Larger than any browser sends. Never forwarded, treated as Medium.
        let size = request.body().and_then(|body| body.as_bytes());
        if size.map_or(0, <[u8]>::len) > MAX_BODY {
            return Ok(None);
        }
        cloud(request).await
    };
    // Medium for an error status or an answer that isn't JSON.
    let answer = match checked.await {
        Ok(json) => json
            .as_ref()
            .and_then(|json| json["derived"]["humanconfidence"].as_str())
            .unwrap_or("Medium")
            .to_owned(),
        Err(error) => {
            // The cloud couldn't be reached in time, so the value is Medium.
            eprintln!("51Degrees: {error}");
            "Medium".to_owned()
        }
    };
    if answer == "Low" {
        println!("Low: {} {}", visitor.ip, user_agent_of(headers));
    }
    Human {
        answer,
        until: Instant::now() + KEEP,
        visitor,
    }
}

/// The visitor's User-Agent, for the log.
fn user_agent_of(headers: &HeaderMap) -> String {
    let value = headers
        .get("user-agent")
        .and_then(|value| value.to_str().ok());
    value.unwrap_or_default().to_owned()
}

// Each session is kept on the server, under a random id in its cookie.
static SESSIONS: LazyLock<Mutex<HashMap<String, Option<Human>>>> = LazyLock::new(Default::default);
// The ids of the sessions kept, the oldest first.
static IDS: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());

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
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).expect("the system has a random source");
    let fresh: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    let mut ids = IDS.lock().unwrap();
    while ids.len() >= MAX_SESSIONS {
        let oldest = ids.pop_front().unwrap_or_default();
        sessions.remove(&oldest);
    }
    ids.push_back(fresh.clone());
    sessions.insert(fresh.clone(), None);
    let cookie = format!("sid={fresh}; Path=/; HttpOnly; SameSite=Lax");
    (fresh, Some(cookie))
}

/// The session's answer, if it's still fresh and was given for this IP
/// address, JA4 and HTTP/2 settings. Otherwise None, and the session
/// counts as unchecked.
fn checked(id: &str, visitor: &Visitor) -> Option<Human> {
    let sessions = SESSIONS.lock().unwrap();
    let human = sessions.get(id)?.clone()?;
    (human.until > Instant::now() && human.visitor == *visitor).then_some(human)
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
\tThis gate, explained: https://51degrees.com/documentation/_services__cloud__human_confidence.html?utm_source=code&utm_medium=example&utm_campaign=51degrees-rust&utm_content=examples-human-confidence-gate-examples-src-bin-human-confidence-ja4-gate-main.rs&utm_term=find-out-more-guide
\tHuman Confidence quick start: https://51degrees.com/documentation/_human_confidence__quickstart.html?utm_source=code&utm_medium=example&utm_campaign=51degrees-rust&utm_content=examples-human-confidence-gate-examples-src-bin-human-confidence-ja4-gate-main.rs&utm_term=find-out-more-quickstart
\tContact us: https://51degrees.com/contact-us?utm_source=code&utm_medium=example&utm_campaign=51degrees-rust&utm_content=examples-human-confidence-gate-examples-src-bin-human-confidence-ja4-gate-main.rs&utm_term=find-out-more-contact";

/// Every request comes here, and leaves with the session's cookie when the
/// session is new.
async fn handle(ConnectInfo(peer): ConnectInfo<SocketAddr>, request: Request) -> Response {
    let (id, cookie) = session_of(request.headers());
    let mut response = answer(&id, peer, request).await;
    if let Some(cookie) = cookie.and_then(|cookie| HeaderValue::from_str(&cookie).ok()) {
        response.headers_mut().insert(SET_COOKIE, cookie);
    }
    response
}

/// The answer to a request, for the session with this id.
async fn answer(id: &str, peer: SocketAddr, request: Request) -> Response {
    let (parts, _) = request.into_parts();
    let (method, path, headers) = (&parts.method, parts.uri.path(), &parts.headers);
    let visitor = visitor(peer, headers);

    // Pages for people. Unchecked sessions are checked first.
    if method == Method::GET && one_below(path, "/products/") {
        let human = match checked(id, &visitor) {
            Some(human) => human,
            None => {
                let human = human_check(visitor, headers).await;
                if let Some(kept) = SESSIONS.lock().unwrap().get_mut(id) {
                    *kept = Some(human.clone());
                }
                human
            }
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
    if method == Method::GET && one_below(path, "/api/prices/") {
        if checked(id, &visitor).is_none_or(|human| human.answer != "High") {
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
    tell_of_other_options(&["--license-key"]);
    let app = Router::new()
        .fallback(handle)
        .into_make_service_with_connect_info::<SocketAddr>();
    // Read the key now, so an option with no value ends the example here.
    LazyLock::force(&LICENSE);
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", *PORT))
        .await
        .expect("the port is free");
    println!("Open http://localhost:{}/products/1", *PORT);
    println!("{FIND_OUT_MORE}");
    axum::serve(listener, app).await.expect("the server runs");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_session_takes_the_place_of_the_oldest() {
        let cookie = |id: &str| {
            let mut headers = HeaderMap::new();
            headers.insert("cookie", format!("sid={id}").parse().unwrap());
            headers
        };
        let (first, _) = session_of(&HeaderMap::new());
        let (second, _) = session_of(&HeaderMap::new());
        for _ in 2..=MAX_SESSIONS {
            session_of(&HeaderMap::new());
        }
        assert_eq!(SESSIONS.lock().unwrap().len(), MAX_SESSIONS);
        // The second is still known, and the first gets a new cookie.
        assert_eq!(session_of(&cookie(&second)), (second, None));
        assert!(session_of(&cookie(&first)).1.is_some());
    }
}
