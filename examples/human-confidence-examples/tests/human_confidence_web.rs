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

//! Tests for the Human Confidence web demo, run against a fake cloud on a
//! local port. No real keys are used.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, OnceLock};

use axum::extract::{Form, Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use human_confidence_examples::{
    app, has_human_confidence, is_level, no_value_message, Settings, CONTACT_URL, DEFAULT_PORT,
    FIND_OUT_MORE,
};

const RESOURCE_KEY: &str = "resource-key-placeholder";
const LICENSE_KEY: &str = "license-key-placeholder";

/// The crate's README, whose links are held to the same tags as the code's.
const README: &str = include_str!("../README.md");

/// The tags every link in this crate starts with, up to the file it is in.
const TAGS: &str = "utm_source=code&utm_medium=example&utm_campaign=51degrees-rust&utm_content=examples-human-confidence-examples-";

/// What the fake cloud was sent, and how it answers a json call that
/// carries a sealed value.
#[derive(Default)]
struct Cloud {
    passive: Mutex<Option<HashMap<String, String>>>,
    redeem: Mutex<Option<HashMap<String, String>>>,
    /// Set if anything called `hc/redeem`, which a package never does.
    hc_redeem: Mutex<bool>,
    /// The engine's calls that sent no sealed value.
    unredeemed: Mutex<usize>,
    redeem_status: u16,
    redeem_body: &'static str,
    has_property: bool,
    /// Answer the passive call as for a key without the properties.
    no_source: bool,
    /// Answer the passive call without the properties.
    left_out: bool,
    /// Answer the passive call with a sealed result and no source, as the
    /// cloud answers a call that presents a Resource Key.
    passive_sealed: bool,
    /// Refuse the License Key at discovery, naming it, as a service does.
    refuse_license: bool,
}

async fn evidence_keys() -> Json<serde_json::Value> {
    Json(serde_json::json!([
        "header.user-agent",
        "header.sec-ch-ua",
        "header.ja4",
        "header.h2",
        "header.client-ip",
        "header.connection-ip",
        "query.51D_example",
        "query.humanconfidence",
        "query.transaction",
        "cookie.51D_example",
        "server.client-ip",
        "server.ja4",
        "server.h2",
        "server.connection-ip"
    ]))
}

async fn accessible_properties(
    State(cloud): State<Arc<Cloud>>,
    Query(query): Query<HashMap<String, String>>,
) -> Json<serde_json::Value> {
    assert_eq!(
        query.get("resource").map(String::as_str),
        Some(RESOURCE_KEY)
    );
    let mut properties = vec![serde_json::json!({ "Name": "IsMobile" })];
    if cloud.has_property {
        properties.push(serde_json::json!({ "Name": "HumanConfidence" }));
    }
    Json(serde_json::json!({
        "Products": { "device": { "DataTier": "CloudV5Pro", "Properties": properties } }
    }))
}

/// The accessible properties for a License Key alone, which the engine asks
/// for in the body of a POST.
async fn licensed_properties(
    State(cloud): State<Arc<Cloud>>,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    let license = form.get("license").cloned().unwrap_or_default();
    if cloud.refuse_license {
        return (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({ "errors": [format!("The license key {license} is not valid.")] })),
        )
            .into_response();
    }
    assert_eq!(license, LICENSE_KEY);
    Json(serde_json::json!({
        "Products": { "derived": { "DataTier": "CloudV5Pro", "Properties": [
            { "Name": "HumanConfidence" }
        ] } }
    }))
    .into_response()
}

async fn json(
    State(cloud): State<Arc<Cloud>>,
    Path(file): Path<String>,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    // The cloud request engine's call, which redeems where it sends a
    // sealed value.
    if file == "json" {
        if !form.contains_key("humanconfidence") {
            *cloud.unredeemed.lock().unwrap() += 1;
            return Json(serde_json::json!({ "derived": {} })).into_response();
        }
        *cloud.redeem.lock().unwrap() = Some(form);
        return (
            StatusCode::from_u16(cloud.redeem_status).unwrap(),
            cloud.redeem_body,
        )
            .into_response();
    }
    assert_eq!(file, format!("{RESOURCE_KEY}.json"));
    *cloud.passive.lock().unwrap() = Some(form);
    if cloud.passive_sealed {
        return Json(serde_json::json!({
            "derived": {
                "humanconfidence": SEALED_PASSIVE,
                "humanconfidencesource": null,
                "humanconfidencesourcenullreason": "The value is sealed."
            }
        }))
        .into_response();
    }
    if cloud.left_out {
        return Json(serde_json::json!({ "device": { "ismobile": false } })).into_response();
    }
    if cloud.no_source {
        return Json(serde_json::json!({
            "derived": {
                "humanconfidence": null,
                "humanconfidencenullreason": "Not in this key.",
                "humanconfidencesource": null,
                "humanconfidencesourcenullreason": "Not in this key."
            }
        }))
        .into_response();
    }
    Json(serde_json::json!({
        "device": { "ismobile": false },
        "derived": { "humanconfidencesource": "Passive", "humanconfidence": "Medium" }
    }))
    .into_response()
}

async fn hc_redeem(State(cloud): State<Arc<Cloud>>) -> StatusCode {
    *cloud.hc_redeem.lock().unwrap() = true;
    StatusCode::OK
}

async fn serve(router: Router) -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap();
    });
    address
}

/// Start a fake cloud and return it with its API base.
async fn fake_cloud(cloud: Cloud) -> (Arc<Cloud>, String) {
    let cloud = Arc::new(cloud);
    let router = Router::new()
        .route("/api/v4/evidencekeys", get(evidence_keys))
        .route(
            "/api/v4/accessibleproperties",
            get(accessible_properties).post(licensed_properties),
        )
        .route("/api/v4/hc/redeem", post(hc_redeem))
        .route("/api/v4/{file}", post(json))
        .with_state(cloud.clone());
    let address = serve(router).await;
    (cloud, format!("http://{address}/api/v4/"))
}

/// Start a fake cloud and the demo in front of it. Returns the cloud and the
/// demo's base address.
async fn demo(cloud: Cloud) -> (Arc<Cloud>, String) {
    demo_with(cloud, Some(LICENSE_KEY)).await
}

/// As [`demo`], with the License Key given or none.
async fn demo_with(cloud: Cloud, license_key: Option<&str>) -> (Arc<Cloud>, String) {
    let (cloud, api) = fake_cloud(cloud).await;
    let human_confidence = has_human_confidence(&api, RESOURCE_KEY).await.unwrap();
    let no_value = if human_confidence {
        None
    } else {
        no_value_message(&api, RESOURCE_KEY).await.unwrap()
    };
    let log = Arc::new(Mutex::new(Vec::new()));
    let lines = log.clone();
    let address = serve(app(Settings {
        resource_key: RESOURCE_KEY.to_owned(),
        license_key: license_key.map(str::to_owned),
        api,
        human_confidence,
        no_value,
        log: Some(Arc::new(move |line: &str| {
            lines.lock().unwrap().push(line.to_owned())
        })),
    }))
    .await;
    let base = format!("http://{address}/");
    logs().lock().unwrap().insert(base.clone(), log);
    (cloud, base)
}

/// The lines each demo wrote to its log, by the demo's base address.
type Logs = Mutex<HashMap<String, Arc<Mutex<Vec<String>>>>>;

fn logs() -> &'static Logs {
    static LOGS: OnceLock<Logs> = OnceLock::new();
    LOGS.get_or_init(Logs::default)
}

/// What the demo at `base` wrote to its log for the last sealed value it
/// read, as JSON.
fn last_read(base: &str) -> serde_json::Value {
    let log = logs().lock().unwrap()[base].clone();
    let line = log
        .lock()
        .unwrap()
        .last()
        .cloned()
        .expect("a read was logged");
    let read = line
        .strip_prefix("Human Confidence read on the server: ")
        .unwrap_or_else(|| panic!("unexpected log line {line}"));
    serde_json::from_str(read).unwrap()
}

fn with_property() -> Cloud {
    Cloud {
        has_property: true,
        redeem_status: 200,
        redeem_body: "{}",
        ..Cloud::default()
    }
}

#[test]
fn default_port_is_5151() {
    assert_eq!(DEFAULT_PORT, 5151);
}

#[tokio::test]
async fn page_is_filled_in_and_never_cached() {
    let (_, base) = demo(with_property()).await;
    let response = reqwest::get(&base).await.unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(response.headers().get("cache-control").unwrap(), "no-store");
    let page = response.text().await.unwrap();
    let (script, page_id) = script_and_page(&page);
    assert!(
        script.starts_with("http://127.0.0.1:"),
        "the script comes from the cloud: {script}"
    );
    assert!(script.contains(&format!("/api/v4/{RESOURCE_KEY}.js?transaction=")));
    assert!(!page_id.is_empty());
    assert!(!page.contains("__SCRIPT__") && !page.contains("__PAGE__"));
    assert!(!page.contains(LICENSE_KEY));

    // Each load is a new page, with its own id and transaction.
    let again = reqwest::get(&base).await.unwrap().text().await.unwrap();
    let (other_script, other_page) = script_and_page(&again);
    assert_ne!(other_page, page_id);
    assert_ne!(other_script, script);
    assert!(!page.contains(&CONTACT_URL.replace('&', "&amp;")));
    let css = reqwest::get(format!("{base}examples-main.min.css"))
        .await
        .unwrap();
    assert_eq!(css.status(), 200);
}

#[tokio::test]
async fn the_page_always_sends_the_sealed_value_and_never_reads_the_source_to_decide() {
    let (_, base) = demo(with_property()).await;
    let page = reqwest::get(&base).await.unwrap().text().await.unwrap();
    let script = &page[page.find("<script>").expect("the page's own code")..];
    assert!(script.contains("body.set(\"humanconfidence\", value);"));
    assert!(script.contains("body.set(\"humanconfidencepage\", PAGE);"));
    // The complete handler sends whatever the source is.
    let handler = &script[script
        .find("window.fod.complete(")
        .expect("the complete handler")..];
    assert!(handler.contains("readActive(value"), "{handler}");
    for decision in ["\"Active\"", "\"Passive\""] {
        assert!(
            !script.contains(decision),
            "the page decides on the source: {decision}"
        );
    }
}

#[tokio::test]
async fn page_ends_with_the_find_out_more_section() {
    let (_, base) = demo(with_property()).await;
    let page = reqwest::get(&base).await.unwrap().text().await.unwrap();
    let section = page
        .rfind(examples_shared::FIND_OUT_MORE_HEADING)
        .expect("the page has a Find out more section");
    assert!(section > page.find("</table>").unwrap());
    let after = &page[section..];
    assert_eq!(FIND_OUT_MORE.len(), 3);
    for (label, url) in FIND_OUT_MORE {
        let link = format!("<a href=\"{}\">{label}</a>", url.replace('&', "&amp;"));
        assert!(after.contains(&link), "no {label} link in {after}");
    }
    for repository in examples_shared::CLOUD_REPOSITORIES {
        assert!(after.contains(repository), "no {repository} in {after}");
    }
    assert!(
        after.replace("\r\n", "\n").trim_end().ends_with(
            "</body>
</html>"
        ),
        "got {after}"
    );
}

#[test]
fn links_carry_the_repository_tags() {
    for (label, url) in FIND_OUT_MORE {
        assert!(
            url.ends_with(&format!("?{TAGS}src-lib.rs&utm_term=find-out-more")),
            "{label} is tagged {url}"
        );
    }
    let links: Vec<&str> = README
        .split("](")
        .skip(1)
        .filter_map(|rest| rest.split(')').next())
        .filter(|url| url.contains("51degrees.com"))
        .collect();
    assert!(links.len() >= 4, "found {links:?}");
    for url in links {
        assert!(
            url.contains(&format!("?{TAGS}readme.md&utm_term=")),
            "the README link is tagged {url}"
        );
    }
}

#[tokio::test]
async fn passive_sends_only_the_clouds_headers_and_the_client_ip() {
    let (cloud, base) = demo(with_property()).await;
    let answer: serde_json::Value = reqwest::Client::new()
        .get(format!("{base}passive"))
        .header("User-Agent", "test-agent")
        .header("Sec-CH-UA", "\"Test\";v=\"1\"")
        .header("Authorization", "Bearer placeholder")
        .header("X-Other", "other")
        .header("client-ip", "203.0.113.9")
        .header("ja4", "t13d1516h2_8daaf6152771_02713d6af862")
        .header("h2", "1:65536;2:0;4:6291456;6:262144|15663105|0|m,a,s,p")
        .header("connection-ip", "203.0.113.10")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(answer["source"], "Passive");
    assert_eq!(answer["humanConfidence"], "Medium");

    let sent = cloud.passive.lock().unwrap().clone().unwrap();
    assert_eq!(
        sent.get("user-agent").map(String::as_str),
        Some("test-agent")
    );
    assert_eq!(
        sent.get("sec-ch-ua").map(String::as_str),
        Some("\"Test\";v=\"1\"")
    );
    assert_eq!(sent.get("client-ip").map(String::as_str), Some("127.0.0.1"));
    assert!(!sent.contains_key("authorization"));
    assert!(!sent.contains_key("x-other"));
    assert!(!sent.contains_key("ja4"));
    assert!(!sent.contains_key("h2"));
    assert!(!sent.contains_key("connection-ip"));
    assert_eq!(sent.len(), 3, "unexpected evidence {sent:?}");
}

#[tokio::test]
async fn passive_without_the_source_reports_none() {
    let (_, base) = demo(Cloud {
        no_source: true,
        ..with_property()
    })
    .await;
    let answer: serde_json::Value = reqwest::Client::new()
        .get(format!("{base}passive"))
        .header("User-Agent", "test-agent")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(answer.get("error").is_none(), "the passive call failed");
    assert!(answer["source"].is_null(), "no source is made up: {answer}");
    assert!(
        answer["humanConfidence"].is_null(),
        "no level is made up: {answer}"
    );
    // The cloud's reason for each goes to the page, which shows it.
    assert_eq!(answer["sourceMessage"], "Not in this key.");
    assert_eq!(answer["humanConfidenceMessage"], "Not in this key.");
}

#[tokio::test]
async fn the_page_shows_why_a_property_has_no_value() {
    let (_, base) = demo(with_property()).await;
    let page = reqwest::get(&base).await.unwrap().text().await.unwrap();
    for message in [
        "answer.sourceMessage",
        "answer.humanConfidenceMessage",
        "derived.humanconfidencesourcenullreason",
        "derived.humanconfidencenullreason",
    ] {
        assert!(page.contains(message), "the page never shows {message}");
    }
}

/// A sealed result, as the cloud gives one to a Resource Key call.
const SEALED_PASSIVE: &str = "c2VhbGVkLXBhc3NpdmUtcmVzdWx0";

#[tokio::test]
async fn passive_shows_a_sealed_result_as_sealed_and_never_as_a_level() {
    let (_, base) = demo(Cloud {
        passive_sealed: true,
        ..with_property()
    })
    .await;
    let answer: serde_json::Value = reqwest::Client::new()
        .get(format!("{base}passive"))
        .header("User-Agent", "test-agent")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(answer.get("error").is_none(), "the passive call failed");
    assert_eq!(answer["sealed"], true, "{answer}");
    assert!(
        answer["humanConfidence"].is_null(),
        "a sealed result is not a level: {answer}"
    );
    assert!(answer["source"].is_null(), "no source is made up: {answer}");
    assert!(
        !answer.to_string().contains(SEALED_PASSIVE),
        "the page has no use for the sealed text: {answer}"
    );
}

#[test]
fn only_high_medium_and_low_are_levels() {
    for level in ["High", "Medium", "Low", "high", "MEDIUM", "lOW"] {
        assert!(is_level(level), "{level} is a level");
    }
    for other in ["Unknown", "unknown", "UNKNOWN", "", " High", SEALED_PASSIVE] {
        assert!(!is_level(other), "{other:?} is not a level");
    }
}

/// The client script's address and the page id the demo put in a page.
fn script_and_page(page: &str) -> (String, String) {
    let value = |name: &str| {
        let start = page
            .find(&format!("var {name} = \""))
            .unwrap_or_else(|| panic!("no {name} in the page"))
            + name.len()
            + 8;
        page[start..start + page[start..].find('"').unwrap()].to_owned()
    };
    (value("SCRIPT"), value("PAGE"))
}

/// Load the demo's page, as a browser does, and return its page id and the
/// transaction its script address carries.
async fn load_page(base: &str) -> (String, String) {
    let page = reqwest::get(base).await.unwrap().text().await.unwrap();
    let (script, page_id) = script_and_page(&page);
    let transaction = script.split("transaction=").nth(1).unwrap().to_owned();
    (page_id, transaction)
}

/// Send the demo a sealed value and a page id as the page does. Where the
/// demo read the two Properties, check that the page got no body, so no
/// level, and return what the demo wrote to its log. Otherwise return the
/// error the page got.
async fn read_active(base: &str, sealed: &str, page_id: &str) -> serde_json::Value {
    let answer = reqwest::Client::new()
        .post(format!("{base}active"))
        .form(&[
            ("humanconfidence", sealed),
            ("humanconfidencepage", page_id),
        ])
        .send()
        .await
        .unwrap();
    if answer.status() == reqwest::StatusCode::NO_CONTENT {
        let body = answer.text().await.unwrap();
        assert!(body.is_empty(), "the page got a body: {body}");
        return last_read(base);
    }
    answer.json().await.unwrap()
}

/// A json answer for a sealed value that redeemed, as the cloud gives it.
fn sealed_answer(level: &str, source: &str) -> &'static str {
    match (level, source) {
        ("High", "Active") => {
            r#"{"derived":{"humanconfidence":"High","humanconfidencesource":"Active"}}"#
        }
        ("Low", "Passive") => {
            r#"{"derived":{"humanconfidence":"Low","humanconfidencesource":"Passive"}}"#
        }
        _ => r#"{"derived":{"humanconfidence":"Medium","humanconfidencesource":"Passive"}}"#,
    }
}

/// The cloud's null reason for a sealed value that expired.
const EXPIRED_REASON: &str =
    "No value: the sealed result expired. Redeem it within 10 seconds of it being made.";

/// A json answer for a sealed value that did not redeem, as the cloud
/// gives it, with a null source and the reason for the status.
const EXPIRED: &str = r#"{"derived":{"humanconfidence":"Medium","humanconfidencesource":null,"humanconfidencesourcenullreason":"No value: the sealed result expired. Redeem it within 10 seconds of it being made."}}"#;

// The package's messages for a sealed value that did not redeem.
const NO_LICENSE_KEY: &str = "No value: the Cloud Request Engine has no License Key. Give it a License Key valid for Human Confidence.";
const NO_TRANSACTION: &str = "No value: no transaction is kept for this page. Send the sealed result once, with its page id, to the server that served the page.";
const REQUEST_FAILED: &str = "No value: the request to the remote server failed or timed out. Check the connection to the remote server and try again.";
const NO_HUMAN_CONFIDENCE: &str = "No value: the remote server returned no HumanConfidence. Check that the cloud endpoint supports Human Confidence.";
const UNKNOWN_HUMAN_CONFIDENCE: &str = "No value: the remote server returned a HumanConfidence this package does not know. Update the package.";

#[tokio::test]
async fn no_part_of_the_license_key_reaches_the_page_when_the_engine_fails() {
    const KEY: &str = "LK-0123456789-WXYZ";
    let (_, base) = demo_with(
        Cloud {
            refuse_license: true,
            ..with_property()
        },
        Some(KEY),
    )
    .await;
    let (page_id, _) = load_page(&base).await;
    let answer = read_active(&base, "sealed-value", &page_id)
        .await
        .to_string();
    assert!(answer.contains("could not be read"), "{answer}");
    let characters: Vec<char> = KEY.chars().collect();
    for part in characters.windows(4) {
        let part: String = part.iter().collect();
        assert!(!answer.contains(&part), "'{part}' is in {answer}");
    }
    assert!(!answer.contains("not valid"), "no detail reaches the page");
}

/// The demo's answer for a sealed value that did not redeem: Medium, and no
/// source, with `message`.
fn medium_and_no_source(message: &str) -> serde_json::Value {
    serde_json::json!({ "source": null, "sourceMessage": message, "humanConfidence": "Medium" })
}

#[tokio::test]
async fn active_shows_the_source_the_cloud_gives() {
    for (level, source) in [("Low", "Passive"), ("High", "Active")] {
        let (_, base) = demo(Cloud {
            redeem_body: sealed_answer(level, source),
            ..with_property()
        })
        .await;
        let (page_id, _) = load_page(&base).await;
        assert_eq!(
            read_active(&base, "sealed-value", &page_id).await,
            serde_json::json!({ "source": source, "humanConfidence": level })
        );
    }
}

#[tokio::test]
async fn the_page_gets_no_level_and_the_server_logs_it() {
    let (_, base) = demo(Cloud {
        redeem_body: sealed_answer("High", "Active"),
        ..with_property()
    })
    .await;
    let (page_id, _) = load_page(&base).await;
    let answer = reqwest::Client::new()
        .post(format!("{base}active"))
        .form(&[
            ("humanconfidence", "sealed-value"),
            ("humanconfidencepage", page_id.as_str()),
        ])
        .send()
        .await
        .unwrap();
    assert_eq!(answer.status(), reqwest::StatusCode::NO_CONTENT);
    assert_eq!(answer.text().await.unwrap(), "", "the page got a body");
    assert_eq!(
        last_read(&base),
        serde_json::json!({ "source": "Active", "humanConfidence": "High" })
    );
}

#[tokio::test]
async fn active_shows_the_two_properties_the_package_gives() {
    let (cloud, base) = demo(Cloud {
        redeem_body: sealed_answer("High", "Active"),
        ..with_property()
    })
    .await;
    let (page_id, transaction) = load_page(&base).await;
    let answer = read_active(&base, "sealed-value", &page_id).await;
    assert_eq!(
        answer,
        serde_json::json!({ "source": "Active", "humanConfidence": "High" })
    );

    // The package redeemed it through the json call, with the License Key
    // in the body and the transaction kept for this page, and nothing
    // called hc/redeem.
    let sent = cloud.redeem.lock().unwrap().clone().unwrap();
    assert_eq!(
        sent.get("humanconfidence").map(String::as_str),
        Some("sealed-value")
    );
    assert_eq!(sent.get("transaction"), Some(&transaction));
    assert_eq!(sent.get("license").map(String::as_str), Some(LICENSE_KEY));
    assert_eq!(
        sent.get("values").map(String::as_str),
        Some("derived.HumanConfidence,derived.HumanConfidenceSource")
    );
    assert!(!sent.contains_key("humanconfidencepage"));
    assert!(!sent.contains_key("sealedResult") && !sent.contains_key("value"));
    assert!(
        !*cloud.hc_redeem.lock().unwrap(),
        "the example never redeems"
    );
}

#[tokio::test]
async fn a_sealed_value_that_did_not_redeem_shows_medium_and_no_source() {
    for (status, body, message) in [
        (200, EXPIRED, EXPIRED_REASON),
        (
            200,
            r#"{"derived":{"humanconfidence":null}}"#,
            UNKNOWN_HUMAN_CONFIDENCE,
        ),
        (200, r#"{"derived":{}}"#, NO_HUMAN_CONFIDENCE),
        (500, r#"{"errors":["down"]}"#, REQUEST_FAILED),
    ] {
        let (_, base) = demo(Cloud {
            redeem_status: status,
            redeem_body: body,
            ..with_property()
        })
        .await;
        let (page_id, _) = load_page(&base).await;
        assert_eq!(
            read_active(&base, "sealed-value", &page_id).await,
            medium_and_no_source(message),
            "{status} {body}"
        );
    }
}

#[tokio::test]
async fn a_page_the_server_did_not_give_or_already_used_is_not_redeemed() {
    let no_transaction = NO_TRANSACTION;
    let (cloud, base) = demo(Cloud {
        redeem_body: sealed_answer("High", "Active"),
        ..with_property()
    })
    .await;
    assert_eq!(
        read_active(&base, "sealed-value", "made-up").await,
        medium_and_no_source(no_transaction)
    );
    assert!(
        cloud.redeem.lock().unwrap().is_none(),
        "nothing sealed sent"
    );

    let (page_id, _) = load_page(&base).await;
    read_active(&base, "sealed-value", &page_id).await;
    *cloud.redeem.lock().unwrap() = None;
    assert_eq!(
        read_active(&base, "sealed-value", &page_id).await,
        medium_and_no_source(no_transaction),
        "a page's transaction is used once"
    );
    assert!(cloud.redeem.lock().unwrap().is_none());
    assert_eq!(*cloud.unredeemed.lock().unwrap(), 2);
}

#[tokio::test]
async fn without_a_license_key_nothing_is_redeemed_and_the_level_is_medium() {
    let (cloud, base) = demo_with(
        Cloud {
            redeem_body: sealed_answer("High", "Active"),
            ..with_property()
        },
        None,
    )
    .await;
    let (page_id, _) = load_page(&base).await;
    assert_eq!(
        read_active(&base, "sealed-value", &page_id).await,
        medium_and_no_source(NO_LICENSE_KEY)
    );
    assert!(cloud.redeem.lock().unwrap().is_none());
}

#[tokio::test]
async fn active_without_a_sealed_value_says_so() {
    let (cloud, base) = demo(with_property()).await;
    let (page_id, _) = load_page(&base).await;
    let answer = read_active(&base, "", &page_id).await;
    assert_eq!(answer["error"], "The page sent no sealed value.");
    assert!(cloud.redeem.lock().unwrap().is_none());
}
#[tokio::test]
async fn a_key_without_the_property_links_to_contact_us() {
    let (cloud, base) = demo(Cloud {
        has_property: false,
        left_out: true,
        ..with_property()
    })
    .await;
    let page = reqwest::get(&base).await.unwrap().text().await.unwrap();
    assert!(page.contains(&format!(
        "<a href=\"{}\">Contact us</a> to add it.",
        CONTACT_URL.replace('&', "&amp;")
    )));
    assert!(page.contains("HumanConfidence"));
    // The server read the property once. The page and the passive answer show
    // the package's message that says why it has no value.
    assert_eq!(*cloud.unredeemed.lock().unwrap(), 1);
    let answer: serde_json::Value = reqwest::get(format!("{base}passive"))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(answer["humanConfidence"].is_null(), "{answer}");
    assert!(answer["sourceMessage"].is_null(), "{answer}");
    let message = answer["humanConfidenceMessage"]
        .as_str()
        .expect("a message");
    assert!(
        message.to_lowercase().contains("humanconfidence"),
        "{message}"
    );
    assert!(
        page.contains(&format!(
            "HumanConfidence has no value. {}</p>",
            message.replace('&', "&amp;").replace('"', "&quot;")
        )),
        "the page shows no message: {message}"
    );
    assert_eq!(
        CONTACT_URL,
        format!("https://51degrees.com/contact-us?{TAGS}src-lib.rs&utm_term=human-confidence")
    );
}
