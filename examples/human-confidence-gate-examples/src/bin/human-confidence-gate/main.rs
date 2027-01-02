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
//   _51DEGREES_RESOURCE_KEY        goes in the holding page. With none, the
//                                  example says how to get one and ends
//   _51DEGREES_LICENSE_KEY         stays on the server, and redeems
//   _51DEGREES_CLOUD_ENDPOINT      the API base, ending /api/v4/
//   _51DEGREES_EXAMPLE_HTTP_PORTS  the port, 5151 unless set
//   _51DEGREES_GA4_MEASUREMENT_ID  your GA4 measurement ID, G-..., to send
//                                  Human Confidence to Google Analytics
//   _51DEGREES_GA4_API_SECRET      a Measurement Protocol API secret for
//                                  that stream, which stays on the server
//   _51DEGREES_GA4_ENDPOINT        GA4's collect address, unless set
//
// Command line options, each used in place of its variable:
//   --resource-key <key>           the Resource Key
//   --license-key <key>            the License Key
use std::collections::{HashMap, VecDeque};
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
// Goes in the page.
static RESOURCE: LazyLock<String> =
    LazyLock::new(|| key("--resource-key", "_51DEGREES_RESOURCE_KEY"));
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
// The oldest session makes room for a new one.
const MAX_SESSIONS: usize = 10_000;
// A slow cloud can't hold up the website longer.
const TIMEOUT: Duration = Duration::from_secs(2);
// Larger than any sealed value, never sent.
const MAX_SEALED: usize = 16384;
static GA4_ID: LazyLock<String> = LazyLock::new(|| setting("_51DEGREES_GA4_MEASUREMENT_ID", ""));
// Server only.
static GA4_SECRET: LazyLock<String> = LazyLock::new(|| setting("_51DEGREES_GA4_API_SECRET", ""));
// Google's validation server, /debug/mp/collect, answers with what is wrong
// with an event and collects nothing.
static GA4_ENDPOINT: LazyLock<String> = LazyLock::new(|| {
    setting(
        "_51DEGREES_GA4_ENDPOINT",
        "https://www.google-analytics.com/mp/collect",
    )
});

// One client for every call to the cloud, each limited to 2 seconds in all.
static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .timeout(TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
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

/// Sends the level to GA4 as the page's own event, fod, through the
/// Measurement Protocol, so it joins the visitor's visit. It sends only when
/// both GA4 settings are set and the page sent its GA4 client ID. The answer
/// is High, Medium or Low, and the client ID and session ID are the page's.
async fn send_to_ga4(answer: &str, client_id: Option<&str>, session_id: Option<&str>) {
    let client_id = client_id.unwrap_or_default();
    let client_id_ok = (1..=100).contains(&client_id.len())
        && client_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'));
    if GA4_ID.is_empty() || GA4_SECRET.is_empty() || !client_id_ok {
        return;
    }
    let mut params = serde_json::json!({ "derived_humanconfidence": answer });
    // The session ID joins the event to the visit the page's tag started.
    let session_id = session_id.unwrap_or_default();
    if (1..=15).contains(&session_id.len()) && session_id.bytes().all(|b| b.is_ascii_digit()) {
        params["session_id"] = session_id.parse::<u64>().unwrap_or_default().into();
    }
    let sent = CLIENT
        .post(format!(
            "{}?measurement_id={}&api_secret={}",
            *GA4_ENDPOINT,
            encode(&GA4_ID),
            encode(&GA4_SECRET)
        ))
        .json(&serde_json::json!({
            "client_id": client_id,
            "events": [{ "name": "fod", "params": params }]
        }))
        .send()
        .await;
    let answered = match sent {
        Ok(response) => {
            let status = response.status();
            response.text().await.map(|text| (status, text))
        }
        Err(error) => Err(error),
    };
    match answered {
        // GA4 answers with no body. Its validation server answers with what
        // is wrong with the event, if anything.
        Ok((status, text)) => {
            if !status.is_success() || !text.is_empty() {
                println!("GA4: {} {text}", status.as_u16());
            }
        }
        // The error's text holds the URL, and so the API secret, so only its
        // kind is logged.
        Err(error) if error.is_timeout() => eprintln!("GA4: timeout"),
        Err(_) => eprintln!("GA4: request failed"),
    }
}

/// The page an unchecked session gets. It loads the 51Degrees script with
/// the Resource Key and the session's transaction value, posts the sealed
/// value to /human-check, with the page's GA4 client ID and session ID when
/// GA4 is set up, and reloads.
fn holding_page(transaction: &str) -> String {
    let script = format!(
        "{}{}.js?transaction={}",
        *CLOUD,
        encode(&RESOURCE),
        encode(transaction)
    );
    let id = serde_json::Value::from(GA4_ID.as_str()).to_string();
    // Your Google tag, with no page view for this holding page.
    let tag = if GA4_ID.is_empty() {
        String::new()
    } else {
        format!(
            r#"<script async src="https://www.googletagmanager.com/gtag/js?id={}"></script>
<script>
window.dataLayer = window.dataLayer || [];
function gtag() {{ dataLayer.push(arguments); }}
gtag('js', new Date());
gtag('config', {id}, {{ send_page_view: false }});
</script>
"#,
            encode(&GA4_ID)
        )
    };
    r#"<!doctype html>
<html lang="en"><head><meta charset="utf-8"><title>One moment</title></head>
<body><p>One moment, please.</p>
GOOGLE_TAG<script src="SCRIPT"></script>
<script>
var GA4 = GA4_JSON;
var sent = false;
function send(value) {
  if (sent) return;
  sent = true;
  var body = 'humanconfidence=' + encodeURIComponent(value || '');
  var posted = false;
  function post() {
    if (posted) return;
    posted = true;
    fetch('/human-check', {
      method: 'POST',
      headers: { 'Content-Type': 'application/x-www-form-urlencoded' },
      body: body
    }).finally(function () { location.reload(); });
  }
  if (!GA4 || typeof gtag === 'undefined') return post();
  // The GA4 client ID and session ID go with the sealed value, so the
  // server's event joins this visit. A blocked tag never answers, so the
  // page posts without them after a second.
  var asked = 0;
  function got(name) {
    return function (id) {
      if (id) body += '&' + name + '=' + encodeURIComponent(id);
      if (++asked === 2) post();
    };
  }
  gtag('get', GA4, 'client_id', got('ga_client_id'));
  gtag('get', GA4, 'session_id', got('ga_session_id'));
  setTimeout(post, 1000);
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
        .replace("GA4_JSON", &id)
        // Last, so nothing in the tag is replaced.
        .replace("GOOGLE_TAG", &tag)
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
// The ids of the sessions kept, the oldest first.
static IDS: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());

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
    let mut ids = IDS.lock().unwrap();
    while ids.len() >= MAX_SESSIONS {
        let oldest = ids.pop_front().unwrap_or_default();
        sessions.remove(&oldest);
    }
    ids.push_back(fresh.clone());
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

// Where a Resource Key is created.
const CREATE_KEY: &str = "https://51degrees.com/configure?utm_source=code&utm_medium=example&utm_campaign=51degrees-rust&utm_content=examples-human-confidence-gate-examples-src-bin-human-confidence-gate-main.rs&utm_term=resource-key-required";

// Printed when the example starts, with links to follow up.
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
        let mut form = form.map(|Form(form)| form).unwrap_or_default();
        let sealed = form.remove("humanconfidence").unwrap_or_default();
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
        let ga4 = |name| form.get(name).map(String::as_str);
        send_to_ga4(answer, ga4("ga_client_id"), ga4("ga_session_id")).await;
        return StatusCode::NO_CONTENT.into_response();
    }

    // Pages for people. Unchecked sessions get the holding page first.
    if method == Method::GET && one_below(&path, "/products/") {
        let Some(human) = checked(id, ip) else {
            // A random value ties the sealed value the page gets to this session.
            let transaction = SESSIONS
                .lock()
                .unwrap()
                .get_mut(id)
                .map(|session| session.transaction.get_or_insert_with(random_hex))
                .cloned()
                .unwrap_or_else(random_hex);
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
    tell_of_other_options(&["--resource-key", "--license-key"]);
    // Without a Resource Key there is no holding page to serve, so say how to
    // get one and end without starting the server.
    if RESOURCE.trim().is_empty() {
        eprintln!(
            "No Resource Key available. Set the _51DEGREES_RESOURCE_KEY \
             environment variable to a Resource Key that includes \
             HumanConfidence to run this example. You can create one at \
             {CREATE_KEY}"
        );
        println!("{FIND_OUT_MORE}");
        return;
    }
    let app = Router::new()
        .fallback(handle)
        // Reads a form body of up to 64 KB.
        .layer(DefaultBodyLimit::max(65536))
        .into_make_service_with_connect_info::<SocketAddr>();
    // Read the keys now, so an option with no value ends the example here.
    LazyLock::force(&RESOURCE);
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
