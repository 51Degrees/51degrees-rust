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

//! The request line and the authority through the axum adapter, over a real
//! socket, compared with the same request given to the web crate directly.
//!
//! Most requests are signed over `@method`, `@authority`, `@path`, `@query`, and
//! `@target-uri`, and some over `@authority` alone, with the Ed25519 test key of
//! RFC 9421 Appendix B.1.4. The Agent Signature element checks each one, and can
//! only verify it where the adapter gives every part it covers byte for byte.
//! Over HTTP/2 the authority arrives as `:authority`, with no Host header.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::Request;
use axum::http::uri::Scheme;
use axum::http::{HeaderMap, Method, Uri, Version};
use axum::routing::get;
use axum::{Router, ServiceExt};
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use fiftyone_agent_signature::constants::{
    DIRECTORY_MEDIA_TYPE, REASON_COMPONENT_UNAVAILABLE, REASON_NO_SIGNATURE,
    REASON_SIGNATURE_MISMATCH, REASON_VERIFIED, STATUS_ABSENT, STATUS_INVALID, STATUS_UNVERIFIED,
    STATUS_VERIFIED,
};
use fiftyone_agent_signature::{
    AgentSignatureData, AgentSignatureElement, AgentSignatureElementBuilder, HttpClient,
    HttpRequest, HttpResponse,
};
use fiftyone_pipeline_core::FlowElement;
use fiftyone_pipeline_web::{build_evidence, RequestData, WebIntegrationOptions, WebPipeline};
use fiftyone_pipeline_web_axum::{register, AxumRequestData, FiftyOneResult, FiftyOneState};
use http_body_util::{BodyExt, Empty};
use hyper::body::Bytes;
use hyper_util::rt::{TokioExecutor, TokioIo};
use ring::signature::Ed25519KeyPair;
use tokio::net::{TcpListener, TcpStream};
use tower::util::MapRequestLayer;
use tower::Layer;

/// The private part of the Ed25519 test key of RFC 9421 Appendix B.1.4.
const ED25519_SEED: [u8; 32] = [
    0x9f, 0x83, 0x62, 0xf8, 0x7a, 0x48, 0x4a, 0x95, 0x4e, 0x6e, 0x74, 0x0c, 0x5b, 0x4c, 0x0e, 0x84,
    0x22, 0x91, 0x39, 0xa2, 0x0a, 0xa8, 0xab, 0x56, 0xff, 0x66, 0x58, 0x6f, 0x6a, 0x7d, 0x29, 0xc5,
];

/// The public part of that key, as RFC 9421 Appendix B.1.4 prints it.
const ED25519_X: &str = "JrQLj5P_89iXES9-vFgrIy29clF9CC_oPPsw3c5D0bs";

/// The thumbprint of that key, which a signature names it by.
const ED25519_THUMBPRINT: &str = "poqkLGiymh_W0uP6PZFw-dvez3QJT5SolqXBCW38r0U";

/// The agent the test requests name.
const AGENT: &str = "https://signature-agent.test";

/// Where that agent's keys are fetched from.
const DIRECTORY_URL: &str =
    "https://signature-agent.test/.well-known/http-message-signatures-directory";

/// When the test signatures are made, 1 January 2025.
const CREATED: i64 = 1_735_689_600;

/// When the test signatures stop being valid, which is in 2124.
const EXPIRES: i64 = 4_889_289_600;

/// The authority every test request is made to.
const AUTHORITY: &str = "example.com";

/// The path every request but the nested router's is made to, with an escape
/// a decoder would change.
const PATH: &str = "/a%2Fb/c";

/// The query of those requests, with an escape and a repeated name.
const QUERY: &str = "x=1&y=%20&x=2";

/// How long a request may wait for the key directory. The test client
/// answers at once, so this only matters on a slow machine.
const WAIT_BUDGET_SECONDS: u64 = 30;

/// Serves the test key's directory from memory.
struct DirectoryClient;

impl HttpClient for DirectoryClient {
    fn get(&self, request: &HttpRequest<'_>) -> Result<HttpResponse, String> {
        if request.url != DIRECTORY_URL {
            return Err(format!("nothing is served at {}", request.url));
        }
        let body = format!(
            "{{\"keys\":[{{\"kty\":\"OKP\",\"crv\":\"Ed25519\",\
             \"kid\":\"test-key-ed25519\",\"x\":\"{ED25519_X}\"}}]}}"
        );
        Ok(HttpResponse {
            status: 200,
            url: request.url.to_owned(),
            headers: vec![("Content-Type".to_owned(), DIRECTORY_MEDIA_TYPE.to_owned())],
            body: body.into_bytes(),
        })
    }
}

/// The web pipeline with the Agent Signature element in it, whose fixed
/// scheme is the one the test server is called with, because axum does not
/// give the scheme of a connection.
fn web_pipeline() -> WebPipeline {
    web_pipeline_with(|builder| builder.set_fixed_scheme("http"))
}

/// The same, with other settings of the element.
fn web_pipeline_with(
    configure: impl FnOnce(AgentSignatureElementBuilder) -> AgentSignatureElementBuilder,
) -> WebPipeline {
    let builder = AgentSignatureElement::builder()
        .set_http_client(Arc::new(DirectoryClient))
        .set_wait_budget(Duration::from_secs(WAIT_BUDGET_SECONDS));
    let element = configure(builder).build().unwrap();
    let elements: Vec<Arc<dyn FlowElement>> = vec![Arc::new(element)];
    WebPipeline::build(elements, WebIntegrationOptions::default()).unwrap()
}

/// The status and the reason, as one string.
fn outcome(data: &AgentSignatureData) -> String {
    let status = data.agent_signature().value().cloned();
    let reason = data.agent_signature_reason().value().cloned();
    format!(
        "{}/{}",
        status.unwrap_or_default(),
        reason.unwrap_or_default()
    )
}

/// What an application route reads: the outcome, the protocol the request
/// arrived over and whether it carried a Host header.
async fn report(result: FiftyOneResult, request: Request) -> String {
    let answer = result
        .get(AgentSignatureElement::KEY, outcome)
        .unwrap_or_default();
    format!(
        "{answer} {:?} host:{}",
        request.version(),
        request.headers().contains_key("host")
    )
}

/// The application, with every path answered by [`report`].
fn app(web: &WebPipeline) -> Router {
    let state = FiftyOneState::from_web_pipeline(web);
    register(Router::new().fallback(report), state)
}

/// Serve the application on a loopback port, over HTTP/1.1 and HTTP/2.
async fn serve(app: Router) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    address
}

/// Serve the application with `change` made to each request in front of the
/// router.
async fn serve_behind(app: Router, change: fn(Request) -> Request) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let service = MapRequestLayer::new(change).layer(app);
    let service = ServiceExt::<Request>::into_make_service(service);
    tokio::spawn(async move { axum::serve(listener, service).await.unwrap() });
    address
}

/// Give the Uri a scheme, with the authority the request names.
fn add_scheme(mut request: Request) -> Request {
    let mut parts = request.uri().clone().into_parts();
    parts.scheme = Some(Scheme::HTTPS);
    // The http crate makes no Uri with a scheme and no authority.
    if parts.authority.is_none() {
        assert!(Uri::from_parts(parts).is_err());
        parts = request.uri().clone().into_parts();
        parts.scheme = Some(Scheme::HTTPS);
        let host = request.headers()["host"].to_str().unwrap();
        parts.authority = Some(host.parse().unwrap());
    }
    *request.uri_mut() = Uri::from_parts(parts).unwrap();
    request
}

/// Give the Uri another path, and keep the rest.
fn change_path(mut request: Request) -> Request {
    let mut parts = request.uri().clone().into_parts();
    parts.path_and_query = Some("/changed?y=2".parse().unwrap());
    *request.uri_mut() = Uri::from_parts(parts).unwrap();
    request
}

/// The three headers of a GET request signed over the five request
/// components and the agent, made to [`AUTHORITY`].
fn sign(path: &str, query: &str) -> Vec<(&'static str, String)> {
    sign_for(AUTHORITY, path, query)
}

/// The same three headers for a request made to the authority given.
fn sign_for(authority: &str, path: &str, query: &str) -> Vec<(&'static str, String)> {
    let member = format!("\"{AGENT}\"");
    let target_uri = if query.is_empty() {
        format!("http://{authority}{path}")
    } else {
        format!("http://{authority}{path}?{query}")
    };
    let components = [
        ("\"@method\"", "GET".to_owned()),
        ("\"@authority\"", authority.to_owned()),
        ("\"@path\"", path.to_owned()),
        ("\"@query\"", format!("?{query}")),
        ("\"@target-uri\"", target_uri),
        ("\"signature-agent\";key=\"agent1\"", member.clone()),
    ];
    sign_components(&components, &member)
}

/// The three headers of a request signed over [`AUTHORITY`] and the agent
/// alone.
fn sign_authority() -> Vec<(&'static str, String)> {
    let member = format!("\"{AGENT}\"");
    let components = [
        ("\"@authority\"", AUTHORITY.to_owned()),
        ("\"signature-agent\";key=\"agent1\"", member.clone()),
    ];
    sign_components(&components, &member)
}

/// The three headers of a request signed over `components`, each as its
/// identifier and its value.
fn sign_components(components: &[(&str, String)], member: &str) -> Vec<(&'static str, String)> {
    let identifiers: Vec<&str> = components.iter().map(|(id, _)| *id).collect();
    let params = format!(
        "({});created={CREATED};expires={EXPIRES};keyid=\"{ED25519_THUMBPRINT}\";\
         alg=\"ed25519\";tag=\"web-bot-auth\"",
        identifiers.join(" ")
    );
    let mut base = String::new();
    for (identifier, value) in components {
        base.push_str(&format!("{identifier}: {value}\n"));
    }
    base.push_str(&format!("\"@signature-params\": {params}"));
    let pair = Ed25519KeyPair::from_seed_unchecked(&ED25519_SEED).unwrap();
    let signature = STANDARD.encode(pair.sign(base.as_bytes()));
    vec![
        ("signature", format!("sig1=:{signature}:")),
        ("signature-input", format!("sig1={params}")),
        ("signature-agent", format!("agent1={member}")),
    ]
}

/// The same request given to the web crate directly, with its Host header,
/// its method and its target as the client sent them.
struct DirectRequest {
    headers: Vec<(String, String)>,
    target: String,
}

impl RequestData for DirectRequest {
    fn headers(&self) -> Vec<(String, String)> {
        self.headers.clone()
    }

    fn cookies(&self) -> Vec<(String, String)> {
        Vec::new()
    }

    fn query_params(&self) -> Vec<(String, String)> {
        Vec::new()
    }

    fn client_ip(&self) -> Option<String> {
        None
    }

    fn is_https(&self) -> bool {
        false
    }

    fn method(&self) -> Option<String> {
        Some("GET".to_owned())
    }

    fn request_target(&self) -> Option<String> {
        Some(self.target.clone())
    }
}

/// The outcome for the GET request given to the web crate directly.
fn direct(web: &WebPipeline, target: &str, signed: &[(&str, String)]) -> String {
    let mut headers = vec![("host".to_owned(), AUTHORITY.to_owned())];
    headers.extend(
        signed
            .iter()
            .map(|(name, value)| ((*name).to_owned(), value.clone())),
    );
    let request = DirectRequest {
        headers,
        target: target.to_owned(),
    };
    let pipeline = web.pipeline();
    let evidence = build_evidence(&request, pipeline.evidence_key_filter());
    let mut flow_data = pipeline.create_flow_data_with(evidence);
    let _ = flow_data.process();
    flow_data
        .get(AgentSignatureElement::KEY)
        .map(outcome)
        .unwrap_or_default()
}

/// Send a GET over HTTP/1.1, as a client does, with the target in the
/// request line and the authority in the Host header.
async fn send_http1(address: SocketAddr, target: &str, signed: &[(&str, String)]) -> String {
    send_http1_with_host(address, target, Some(AUTHORITY), signed).await
}

/// Send a GET over HTTP/1.1 with the target as it is given, in absolute form
/// where it has an authority, and with the Host header given or none.
async fn send_http1_with_host(
    address: SocketAddr,
    target: &str,
    host: Option<&str>,
    signed: &[(&str, String)],
) -> String {
    let stream = TcpStream::connect(address).await.unwrap();
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .unwrap();
    tokio::spawn(connection);
    let mut request = hyper::Request::get(target).version(Version::HTTP_11);
    if let Some(host) = host {
        request = request.header("host", host);
    }
    for (name, value) in signed {
        request = request.header(*name, value);
    }
    let response = sender
        .send_request(request.body(Empty::<Bytes>::new()).unwrap())
        .await
        .unwrap();
    body_text(response).await
}

/// Send a GET over HTTP/2 with prior knowledge, as a client does, with the
/// authority in `:authority` and no Host header.
async fn send_http2(address: SocketAddr, target: &str, signed: &[(&str, String)]) -> String {
    let stream = TcpStream::connect(address).await.unwrap();
    let (mut sender, connection) =
        hyper::client::conn::http2::handshake(TokioExecutor::new(), TokioIo::new(stream))
            .await
            .unwrap();
    tokio::spawn(connection);
    let mut request =
        hyper::Request::get(format!("http://{AUTHORITY}{target}")).version(Version::HTTP_2);
    for (name, value) in signed {
        request = request.header(*name, value);
    }
    let response = sender
        .send_request(request.body(Empty::<Bytes>::new()).unwrap())
        .await
        .unwrap();
    body_text(response).await
}

/// The response body as text.
async fn body_text(response: hyper::Response<hyper::body::Incoming>) -> String {
    let body = response.into_body().collect().await.unwrap().to_bytes();
    String::from_utf8(body.to_vec()).unwrap()
}

/// A CONNECT request, whose target is an authority alone, gives all three
/// parts of the request line, with an empty path and an empty query.
#[test]
fn a_connect_request_gives_the_whole_request_line() {
    let web = web_pipeline();
    let headers = HeaderMap::new();
    let uri: Uri = "example.com:443".parse().unwrap();
    let request = AxumRequestData::new(&headers, &uri).with_method(Method::CONNECT);

    let evidence = build_evidence(&request, web.pipeline().evidence_key_filter());

    assert_eq!(evidence.get("server.request-method"), Some("CONNECT"));
    assert_eq!(evidence.get("server.request-path"), Some(""));
    assert_eq!(evidence.get("server.request-query"), Some(""));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_signed_request_over_http1_gives_the_same_answer_as_the_web_crate() {
    let web = web_pipeline();
    let target = format!("{PATH}?{QUERY}");
    let signed = sign(PATH, QUERY);

    let expected = direct(&web, &target, &signed);
    assert_eq!(expected, format!("{STATUS_VERIFIED}/{REASON_VERIFIED}"));

    let address = serve(app(&web)).await;
    assert_eq!(
        send_http1(address, &target, &signed).await,
        format!("{expected} HTTP/1.1 host:true")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_signed_request_over_http2_gives_the_same_answer_as_the_web_crate() {
    let web = web_pipeline();
    let target = format!("{PATH}?{QUERY}");
    let signed = sign(PATH, QUERY);

    let expected = direct(&web, &target, &signed);
    assert_eq!(expected, format!("{STATUS_VERIFIED}/{REASON_VERIFIED}"));

    // The request arrives with no Host header, so the authority the
    // signature covers can only have come from :authority.
    let address = serve(app(&web)).await;
    assert_eq!(
        send_http2(address, &target, &signed).await,
        format!("{expected} HTTP/2.0 host:false")
    );
}

/// With no fixed scheme, the scheme of the request is not known, whatever the
/// target says and whatever header a client adds. A signature over
/// `@authority` alone needs no scheme.
#[tokio::test(flavor = "multi_thread")]
async fn with_no_fixed_scheme_a_signature_that_needs_the_scheme_is_not_checked() {
    let web = web_pipeline_with(|builder| builder);
    let address = serve(app(&web)).await;
    let origin = format!("{PATH}?{QUERY}");
    for target in [origin.clone(), format!("http://{AUTHORITY}{origin}")] {
        for header in [None, Some(("x-forwarded-proto", "http".to_owned()))] {
            for (signed, expected) in [
                (
                    sign(PATH, QUERY),
                    format!("{STATUS_UNVERIFIED}/{REASON_COMPONENT_UNAVAILABLE}"),
                ),
                (
                    sign_authority(),
                    format!("{STATUS_VERIFIED}/{REASON_VERIFIED}"),
                ),
            ] {
                let mut headers = signed;
                headers.extend(header.clone());
                assert_eq!(
                    send_http1(address, &target, &headers).await,
                    format!("{expected} HTTP/1.1 host:true"),
                    "{target} {header:?}"
                );
            }
        }
    }
}

/// Where the element trusts forwarded evidence, the header a gateway adds
/// gives the scheme.
#[tokio::test(flavor = "multi_thread")]
async fn a_trusted_gateway_gives_the_scheme() {
    let web = web_pipeline_with(|builder| builder.set_trust_forwarded_evidence(true));
    let address = serve(app(&web)).await;
    let target = format!("{PATH}?{QUERY}");
    for (scheme, expected) in [
        ("http", format!("{STATUS_VERIFIED}/{REASON_VERIFIED}")),
        (
            "https",
            format!("{STATUS_INVALID}/{REASON_SIGNATURE_MISMATCH}"),
        ),
    ] {
        let mut headers = sign(PATH, QUERY);
        headers.push(("forwarded", format!("for=192.0.2.1;proto={scheme}")));
        assert_eq!(
            send_http1(address, &target, &headers).await,
            format!("{expected} HTTP/1.1 host:true")
        );
    }
}

/// A target in absolute form gives `@authority` and `@target-uri` its own
/// authority (RFC 9421 section 2.2.3 and RFC 9112 section 3.2.2).
#[tokio::test(flavor = "multi_thread")]
async fn an_absolute_target_gives_its_own_authority() {
    let web = web_pipeline();
    let address = serve(app(&web)).await;
    let with_port = "target.example:8080";
    let mut answers = Vec::new();
    let mut expected = Vec::new();
    for (authority, host) in [
        (AUTHORITY, Some(AUTHORITY)),
        (AUTHORITY, Some("other.example")),
        (AUTHORITY, None),
        (with_port, Some(with_port)),
        (with_port, Some("target.example")),
        (with_port, Some("other.example:9090")),
        (with_port, None),
    ] {
        let signed = sign_for(authority, PATH, QUERY);
        let target = format!("http://{authority}{PATH}?{QUERY}");
        let answer = send_http1_with_host(address, &target, host, &signed).await;
        answers.push((authority, host, answer));
        let verified = format!(
            "{STATUS_VERIFIED}/{REASON_VERIFIED} HTTP/1.1 host:{}",
            host.is_some()
        );
        expected.push((authority, host, verified));
    }
    assert_eq!(answers, expected);
}

/// The user part of a target is left out of the host, and a target that starts
/// with `http:` and has no authority gives no host, so `@authority` has no
/// value.
#[tokio::test(flavor = "multi_thread")]
async fn a_user_part_and_a_target_with_no_authority_over_a_socket() {
    let web = web_pipeline();
    let address = serve(app(&web)).await;
    let target = format!("http://user@{AUTHORITY}{PATH}?{QUERY}");
    let signed = sign(PATH, QUERY);
    assert_eq!(
        send_http1(address, &target, &signed).await,
        format!("{STATUS_VERIFIED}/{REASON_VERIFIED} HTTP/1.1 host:true")
    );
    assert_eq!(
        send_http1_with_host(address, "http:", None, &sign_authority()).await,
        format!("{STATUS_UNVERIFIED}/{REASON_COMPONENT_UNAVAILABLE} HTTP/1.1 host:false")
    );
}

/// An empty port in the Host header is left out of the authority, and
/// signature headers that are empty or hold only white space are read as if
/// they weren't sent.
#[tokio::test(flavor = "multi_thread")]
async fn an_empty_port_and_empty_signature_headers_over_a_socket() {
    let web = web_pipeline();
    let address = serve(app(&web)).await;
    let target = format!("{PATH}?{QUERY}");
    let host = format!("{AUTHORITY}:");
    let signed = sign(PATH, QUERY);
    assert_eq!(
        send_http1_with_host(address, &target, Some(&host), &signed).await,
        format!("{STATUS_VERIFIED}/{REASON_VERIFIED} HTTP/1.1 host:true")
    );

    for value in ["", " \t"] {
        let empty = [
            ("signature", value.to_owned()),
            ("signature-input", value.to_owned()),
        ];
        assert_eq!(
            send_http1(address, &target, &empty).await,
            format!("{STATUS_ABSENT}/{REASON_NO_SIGNATURE} HTTP/1.1 host:true"),
            "{value:?}"
        );
    }
}

/// A layer that adds a scheme or changes the path leaves the host as it was
/// sent, in front of the router or inside it. The router keeps the Uri it was
/// given, so a layer inside it changes nothing a signature covers.
#[tokio::test(flavor = "multi_thread")]
async fn a_layer_that_adds_a_scheme_or_changes_the_path_leaves_the_host() {
    let web = web_pipeline();
    let target = format!("{PATH}?{QUERY}");
    let verified = |version: &str, host: bool| {
        format!("{STATUS_VERIFIED}/{REASON_VERIFIED} HTTP/{version} host:{host}")
    };
    for (name, change) in [
        ("scheme", add_scheme as fn(Request) -> Request),
        ("path", change_path),
    ] {
        let before = serve_behind(app(&web), change).await;
        let state = FiftyOneState::from_web_pipeline(&web);
        let router = register(Router::new().fallback(report), state);
        let inside = serve(router.layer(MapRequestLayer::new(change))).await;
        for (address, signed) in [
            (before, sign_authority()),
            (inside, sign_authority()),
            (inside, sign(PATH, QUERY)),
        ] {
            assert_eq!(
                send_http1(address, &target, &signed).await,
                verified("1.1", true),
                "{name}"
            );
            assert_eq!(
                send_http2(address, &target, &signed).await,
                verified("2.0", false),
                "{name}"
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_nested_router_gives_the_path_the_client_sent() {
    let web = web_pipeline();
    let path = "/app/articles/rust";
    let signed = sign(path, "");

    let expected = direct(&web, path, &signed);
    assert_eq!(expected, format!("{STATUS_VERIFIED}/{REASON_VERIFIED}"));

    // The routes under /app see /articles/rust, which is not the path the
    // client signed.
    let state = FiftyOneState::from_web_pipeline(&web);
    let inner = register(Router::new().route("/articles/rust", get(report)), state);
    let address = serve(Router::new().nest("/app", inner)).await;
    for answer in [
        send_http1(address, path, &signed).await,
        send_http2(address, path, &signed).await,
    ] {
        assert!(answer.starts_with(&format!("{expected} ")), "{answer}");
    }
}
