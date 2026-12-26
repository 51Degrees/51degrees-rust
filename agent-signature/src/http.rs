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

//! The HTTP client key directories, agent cards and registries are fetched
//! with.
//!
//! The element only ever sends a GET, from a thread of its own, so the
//! client is a small blocking trait. With the `reqwest-client` feature the
//! crate provides `ReqwestClient`, which follows no redirects. A caller can
//! supply any other client through
//! [`crate::AgentSignatureElementBuilder::set_http_client`], and decides for
//! itself whether that client follows redirects. Either way the client says
//! which address finally answered, in [`HttpResponse::url`], and the element
//! refuses a document that came from anywhere other than the address it
//! asked for.

use std::time::Duration;

/// One GET the element asks the client to make.
#[derive(Debug, Clone)]
pub struct HttpRequest<'a> {
    /// The absolute address to fetch.
    pub url: &'a str,
    /// The value of the `Accept` header.
    pub accept: &'a str,
    /// The value of the `User-Agent` header, naming the product and its
    /// version.
    pub user_agent: &'a str,
    /// The time left for the request, after which it should be abandoned.
    pub timeout: Duration,
    /// The most of the body the element reads. The element refuses a body
    /// longer than this, so a client need read no more than one byte beyond
    /// it, and should not, because the address is chosen by whoever sent the
    /// request being checked.
    pub max_response_bytes: usize,
}

/// A response the client received, whatever its status.
#[derive(Debug, Clone, Default)]
pub struct HttpResponse {
    /// The HTTP status code.
    pub status: u16,
    /// The address that finally answered, after any redirect the client
    /// followed. A response from any address other than the one asked for
    /// is refused, because the key directory and agent card drafts forbid
    /// redirects, and so is a response whose address is empty or cannot be
    /// read, so a client must fill this in.
    pub url: String,
    /// The response headers as `(name, value)` pairs. A value that isn't
    /// ASCII is given too, as one character for each byte, so that a
    /// signature covering it is not checked against the other lines alone.
    pub headers: Vec<(String, String)>,
    /// The body, or as much of it as the client read.
    pub body: Vec<u8>,
}

impl HttpResponse {
    /// The values of the named header joined with `, `, or `None` where the
    /// response does not carry it. Names are matched without regard to case.
    pub fn header(&self, name: &str) -> Option<String> {
        let values: Vec<&str> = self
            .headers
            .iter()
            .filter(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
            .collect();
        if values.is_empty() {
            None
        } else {
            Some(values.join(", "))
        }
    }
}

/// Why a request got no response. Its module is private, so only this crate
/// can say that a fetch was not started.
#[derive(Debug, Clone)]
pub struct HttpFailure {
    /// The readable reason.
    pub reason: String,
    /// Whether the client could not start the host name lookup, so nothing
    /// was asked of the address and its failure isn't remembered.
    pub not_started: bool,
    /// Whether the keys were not asked for, because their address is one the
    /// element doesn't fetch or holds the keys itself, or because no time was
    /// left.
    pub not_tried: bool,
}

impl HttpFailure {
    /// The failure of an address nothing was asked of.
    pub(crate) fn not_tried(reason: &str) -> Self {
        HttpFailure {
            not_tried: true,
            ..reason.into()
        }
    }

    /// The level the failure is logged at. Only a fetch that was tried is a
    /// warning. One that was not can come with every request, so it is debug,
    /// as a fetch refused at its own limit is.
    pub(crate) fn level(&self) -> log::Level {
        if self.not_started || self.not_tried {
            log::Level::Debug
        } else {
            log::Level::Warn
        }
    }
}

impl From<String> for HttpFailure {
    fn from(reason: String) -> Self {
        HttpFailure {
            reason,
            not_started: false,
            not_tried: false,
        }
    }
}

impl From<&str> for HttpFailure {
    fn from(reason: &str) -> Self {
        reason.to_owned().into()
    }
}

/// Sends the GET requests the element makes.
///
/// Implementations must be `Send + Sync`, because one element serves many
/// requests at once and fetches on threads of its own.
pub trait HttpClient: Send + Sync {
    /// Send `request` and return the response for any response received,
    /// whatever its status. Return `Err` with a readable reason only where
    /// no response was received, such as a connection failure or a timeout.
    fn get(&self, request: &HttpRequest<'_>) -> Result<HttpResponse, String>;

    /// Send `request` as [`HttpClient::get`] does, and say whether a failed
    /// fetch was not started, which the built-in client knows.
    #[doc(hidden)]
    fn get_or_failure(&self, request: &HttpRequest<'_>) -> Result<HttpResponse, HttpFailure> {
        self.get(request).map_err(HttpFailure::from)
    }
}

#[cfg(feature = "reqwest-client")]
pub use reqwest_client::ReqwestClient;

#[cfg(all(test, feature = "reqwest-client"))]
pub(crate) use reqwest_client::{checked_addresses, Lookup};

#[cfg(feature = "reqwest-client")]
mod reqwest_client {
    use std::future::Future;
    use std::io::Read;
    use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
    use std::pin::Pin;
    use std::sync::atomic::AtomicUsize;
    use std::sync::{Arc, Mutex};
    use std::task::{Context, Poll, Waker};

    use reqwest::dns::{Addrs, Name, Resolve, Resolving};

    use super::{HttpClient, HttpFailure, HttpRequest, HttpResponse};
    use crate::address::{is_refused, REFUSED_ADDRESS};
    use crate::constants::MAXIMUM_LOOKUPS_RUNNING;
    use crate::pending::{lock, Place};

    /// Looks a host name up, giving its addresses.
    pub(crate) type Lookup = dyn Fn(&str) -> std::io::Result<Vec<IpAddr>> + Send + Sync;

    /// Starts a thread that does the work given, or drops it and gives the
    /// error where no thread can be had.
    pub(crate) type StartThread = fn(Box<dyn FnOnce() + Send>) -> std::io::Result<()>;

    /// The built-in [`HttpClient`], backed by a blocking reqwest client that
    /// follows no redirects, because the address fetched is chosen by
    /// whoever sent the request and a redirect would move the fetch
    /// somewhere the checks made before it never saw.
    ///
    /// It resolves each host name itself, once, checks every address it
    /// gets, and connects only to an address that passed. It reads no proxy
    /// from the environment, so the address it connects to is the one it
    /// checked. Where no address passes, the fetch fails with the reason
    /// "the address may not be fetched", and where the name has no address,
    /// with the reason "the host name has no address".
    ///
    /// Compiled only with the `reqwest-client` feature.
    #[derive(Debug, Clone)]
    pub struct ReqwestClient {
        client: reqwest::blocking::Client,
    }

    impl ReqwestClient {
        /// Create a client.
        pub fn new() -> Result<Self, String> {
            Self::with_lookup(Arc::new(system_lookup))
        }

        /// Create a client that looks host names up with `lookup`.
        pub(crate) fn with_lookup(lookup: Arc<Lookup>) -> Result<Self, String> {
            Self::with_threads(lookup, start_lookup_thread)
        }

        /// Create a client that looks host names up with `lookup`, on the
        /// threads `start_thread` starts.
        pub(crate) fn with_threads(
            lookup: Arc<Lookup>,
            start_thread: StartThread,
        ) -> Result<Self, String> {
            let client = reqwest::blocking::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .no_proxy()
                .dns_resolver(Arc::new(CheckedResolver {
                    lookup,
                    start_thread,
                    running: Arc::new(AtomicUsize::new(0)),
                }))
                .build()
                .map_err(|error| format!("the HTTP client could not be built: {error}"))?;
            Ok(ReqwestClient { client })
        }
    }

    /// The error and each error under it, so a reason such as the refused
    /// address one reaches the log.
    fn describe(error: &dyn std::error::Error) -> String {
        let mut text = error.to_string();
        let mut source = error.source();
        while let Some(cause) = source {
            text.push_str(": ");
            text.push_str(&cause.to_string());
            source = cause.source();
        }
        text
    }

    type BoxedError = Box<dyn std::error::Error + Send + Sync>;

    /// The error of a host name lookup that could not start, which holds the
    /// reason.
    #[derive(Debug)]
    struct LookupNotStarted(String);

    impl std::fmt::Display for LookupNotStarted {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "the host name lookup could not start: {}", self.0)
        }
    }

    impl std::error::Error for LookupNotStarted {}

    /// The error of a host name with no address that may be fetched.
    #[derive(Debug)]
    struct AddressRefused;

    impl std::fmt::Display for AddressRefused {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str(REFUSED_ADDRESS)
        }
    }

    impl std::error::Error for AddressRefused {}

    /// Whether an error under this one is an `E`.
    fn is_caused_by<E: std::error::Error + 'static>(error: &reqwest::Error) -> bool {
        let mut source = std::error::Error::source(error);
        while let Some(cause) = source {
            if cause.is::<E>() {
                return true;
            }
            source = cause.source();
        }
        false
    }

    /// The system's own lookup of a host name.
    fn system_lookup(host: &str) -> std::io::Result<Vec<IpAddr>> {
        Ok((host, 0)
            .to_socket_addrs()?
            .map(|address| address.ip())
            .collect())
    }

    /// Starts a lookup's thread.
    fn start_lookup_thread(work: Box<dyn FnOnce() + Send>) -> std::io::Result<()> {
        std::thread::Builder::new()
            .name("fiftyone-agent-signature-lookup".to_owned())
            .spawn(work)
            .map(|_| ())
    }

    /// Resolves a host name once and gives the client only the addresses
    /// that passed the checks, in the order the lookup gave them. The lookup
    /// runs on a thread of its own, so the client's thread, which drives
    /// every fetch, goes on with the others while it runs. The fetch's time
    /// limit covers its wait for the lookup. The lookup itself can run for
    /// longer, so no more than `MAXIMUM_LOOKUPS_RUNNING` run at once.
    struct CheckedResolver {
        lookup: Arc<Lookup>,
        start_thread: StartThread,
        /// The lookups running now.
        running: Arc<AtomicUsize>,
    }

    impl Resolve for CheckedResolver {
        fn resolve(&self, name: Name) -> Resolving {
            let checked = CheckedLookup::start(
                Arc::clone(&self.lookup),
                self.start_thread,
                &self.running,
                name.as_str().to_owned(),
            );
            Box::pin(async move {
                let addresses = checked.await?;
                let addrs: Addrs = Box::new(
                    addresses
                        .into_iter()
                        .map(|address| SocketAddr::new(address, 0)),
                );
                Ok(addrs)
            })
        }
    }

    /// What a lookup on its own thread has found, and the task waiting on it.
    type LookupState = (Option<Result<Vec<IpAddr>, BoxedError>>, Option<Waker>);

    /// The checked addresses of a host, looked up on a thread of its own and
    /// given to the task that waits on them.
    struct CheckedLookup {
        state: Arc<Mutex<LookupState>>,
    }

    impl CheckedLookup {
        /// Start the lookup of `host`, or give the reason it can't start,
        /// where too many are running or no thread can be had.
        fn start(
            lookup: Arc<Lookup>,
            start_thread: StartThread,
            running: &Arc<AtomicUsize>,
            host: String,
        ) -> Self {
            let state: Arc<Mutex<LookupState>> = Arc::new(Mutex::new((None, None)));
            let Some(place) = Place::claim(running, MAXIMUM_LOOKUPS_RUNNING) else {
                let reason = format!("{MAXIMUM_LOOKUPS_RUNNING} lookups were already running");
                lock(&state).0 = Some(Err(LookupNotStarted(reason).into()));
                return CheckedLookup { state };
            };
            let lookup_thread = LookupThread {
                state: Arc::clone(&state),
                found: Err("the host name lookup did not complete".into()),
                _place: place,
            };
            let started = start_thread(Box::new(move || {
                let mut lookup_thread = lookup_thread;
                lookup_thread.found = checked_addresses(&*lookup, &host);
            }));
            if let Err(error) = started {
                // The guard went with the work and gave the place back. This
                // takes the place of the error it left.
                lock(&state).0 = Some(Err(LookupNotStarted(error.to_string()).into()));
            }
            CheckedLookup { state }
        }
    }

    /// Held by a lookup's thread. When the thread ends, whether the lookup
    /// returned or a panic unwound it, it gives what was found to the waiting task and
    /// then gives the lookup's place back.
    struct LookupThread {
        state: Arc<Mutex<LookupState>>,
        /// What the lookup found, being an error until it returns.
        found: Result<Vec<IpAddr>, BoxedError>,
        _place: Place,
    }

    impl Drop for LookupThread {
        fn drop(&mut self) {
            let found = std::mem::replace(&mut self.found, Ok(Vec::new()));
            let waker = {
                let mut state = lock(&self.state);
                state.0 = Some(found);
                state.1.take()
            };
            if let Some(waker) = waker {
                waker.wake();
            }
        }
    }

    impl Future for CheckedLookup {
        type Output = Result<Vec<IpAddr>, BoxedError>;

        fn poll(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
            let mut state = lock(&self.state);
            match state.0.take() {
                Some(found) => Poll::Ready(found),
                None => {
                    state.1 = Some(context.waker().clone());
                    Poll::Pending
                }
            }
        }
    }

    /// The addresses of `host` the element connects to. An IPv4 address the
    /// lookup gives in its IPv4-mapped form, as it does for one read from the
    /// hosts file, is checked and connected to as the IPv4 address. Gives
    /// the refused address reason where none passes, and a reason of its own
    /// where the lookup finds no address at all.
    pub(crate) fn checked_addresses(
        lookup: &Lookup,
        host: &str,
    ) -> Result<Vec<IpAddr>, BoxedError> {
        let found = lookup(host)?;
        if found.is_empty() {
            return Err("the host name has no address".into());
        }
        let passed: Vec<IpAddr> = found
            .into_iter()
            .map(|address| address.to_canonical())
            .filter(|address| !is_refused(*address))
            .collect();
        if passed.is_empty() {
            Err(AddressRefused.into())
        } else {
            Ok(passed)
        }
    }

    impl HttpClient for ReqwestClient {
        fn get(&self, request: &HttpRequest<'_>) -> Result<HttpResponse, String> {
            self.get_or_failure(request)
                .map_err(|failure| failure.reason)
        }

        fn get_or_failure(&self, request: &HttpRequest<'_>) -> Result<HttpResponse, HttpFailure> {
            let response = self
                .client
                .get(request.url)
                .header(reqwest::header::ACCEPT, request.accept)
                .header(reqwest::header::USER_AGENT, request.user_agent)
                .timeout(request.timeout)
                .send()
                .map_err(|error| HttpFailure {
                    reason: describe(&error),
                    not_started: is_caused_by::<LookupNotStarted>(&error),
                    not_tried: is_caused_by::<AddressRefused>(&error),
                })?;
            let status = response.status().as_u16();
            let url = response.url().to_string();
            let headers = response
                .headers()
                .iter()
                .map(|(name, value)| {
                    let value = value.as_bytes().iter().copied().map(char::from).collect();
                    (name.as_str().to_owned(), value)
                })
                .collect();
            // One byte beyond the limit is enough to tell a body that is too
            // long from one that is not.
            let limit = u64::try_from(request.max_response_bytes)
                .unwrap_or(u64::MAX)
                .saturating_add(1);
            let mut body = Vec::new();
            response
                .take(limit)
                .read_to_end(&mut body)
                .map_err(|error| error.to_string())?;
            Ok(HttpResponse {
                status,
                url,
                headers,
                body,
            })
        }
    }
}

#[cfg(all(test, feature = "reqwest-client"))]
mod tests {
    use std::io::{Read, Write};
    use std::net::IpAddr;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use super::*;
    use crate::constants::{MAXIMUM_FETCHES_RUNNING, MAXIMUM_LOOKUPS_RUNNING};

    fn addresses(list: &[&str]) -> Vec<IpAddr> {
        list.iter()
            .map(|address| address.parse().unwrap())
            .collect()
    }

    /// The checked addresses, or the reason there is none.
    fn checked(lookup: &Lookup, host: &str) -> Result<Vec<IpAddr>, String> {
        checked_addresses(lookup, host).map_err(|error| error.to_string())
    }

    fn fixed(list: &'static [&'static str]) -> impl Fn(&str) -> std::io::Result<Vec<IpAddr>> {
        move |_| Ok(addresses(list))
    }

    /// A name that resolves only to addresses the element doesn't connect
    /// to gives the refused address reason.
    #[test]
    fn a_name_with_only_refused_addresses_is_refused() {
        for list in [
            &["127.0.0.1"][..],
            &["10.0.0.1", "192.168.1.1", "169.254.169.254"][..],
            &["::1", "fd00::1", "fe80::1"][..],
            &["198.18.0.1", "0.0.0.1", "224.0.0.1", "192.0.2.1"][..],
            &["::ffff:127.0.0.1", "64:ff9b::a00:1", "2002:c0a8:101::"][..],
        ] {
            let lookup = move |_: &str| Ok(addresses(list));
            assert_eq!(
                checked(&lookup, "agent.example"),
                Err("the address may not be fetched".to_owned()),
                "{list:?}"
            );
        }
    }

    /// A lookup that finds no address, and one that fails, each give their
    /// own reason rather than the refused address one.
    #[test]
    fn a_name_with_no_address_gives_its_own_reason() {
        assert_eq!(
            checked(&fixed(&[]), "agent.example"),
            Err("the host name has no address".to_owned())
        );
        let failing = |_: &str| Err(std::io::Error::other("the lookup failed"));
        assert_eq!(
            checked(&failing, "agent.example"),
            Err("the lookup failed".to_owned())
        );
    }

    /// Only the addresses that pass are given, in the order the lookup gave
    /// them, and an IPv4-mapped address is given as the IPv4 address.
    #[test]
    fn only_the_addresses_that_pass_are_given() {
        assert_eq!(
            checked(
                &fixed(&["127.0.0.1", "8.8.8.8", "10.0.0.1", "1.1.1.1"]),
                "agent.example"
            ),
            Ok(addresses(&["8.8.8.8", "1.1.1.1"]))
        );
        assert_eq!(
            checked(&fixed(&["::ffff:8.8.8.8"]), "agent.example"),
            Ok(addresses(&["8.8.8.8"]))
        );
    }

    /// The built-in client looks a name up once, through its own lookup,
    /// and where no address passes it connects to nothing. An address
    /// written as an IP address isn't looked up.
    #[test]
    fn the_built_in_client_connects_only_to_a_checked_address() {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let port = server.server_addr().to_ip().unwrap().port();
        let lookups = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&lookups);
        let lookup: Arc<Lookup> = Arc::new(move |_: &str| {
            counted.fetch_add(1, Ordering::SeqCst);
            Ok(addresses(&["127.0.0.1"]))
        });
        let client = ReqwestClient::with_lookup(lookup).unwrap();
        let get = |url: &str| {
            client.get(&HttpRequest {
                url,
                accept: "application/json",
                user_agent: "test",
                timeout: Duration::from_secs(5),
                max_response_bytes: 1024,
            })
        };
        let refused = get(&format!("http://agent.example:{port}/keys"));
        assert!(
            refused
                .as_ref()
                .is_err_and(|reason| reason.contains("the address may not be fetched")),
            "{refused:?}"
        );
        assert_eq!(lookups.load(Ordering::SeqCst), 1);
        assert!(server
            .recv_timeout(Duration::from_millis(200))
            .unwrap()
            .is_none());
        let answered = std::thread::spawn(move || {
            let request = server.recv().unwrap();
            request
                .respond(tiny_http::Response::from_string("{}"))
                .unwrap();
        });
        let direct = get(&format!("http://127.0.0.1:{port}/keys"));
        assert_eq!(direct.map(|response| response.status), Ok(200));
        answered.join().unwrap();
        assert_eq!(lookups.load(Ordering::SeqCst), 1);
    }

    /// The built-in client says a name was not tried where none of its
    /// addresses may be fetched, and only then, over HTTPS and over HTTP.
    #[test]
    fn a_name_with_only_refused_addresses_is_not_tried() {
        for scheme in ["https", "http"] {
            let url = format!("{scheme}://agent.example:9/keys");
            for (list, not_tried) in [(&["10.0.0.1"] as &[&str], true), (&[], false)] {
                let client = ReqwestClient::with_lookup(Arc::new(fixed(list))).unwrap();
                let failed = failure_at(&client, &url, Duration::from_secs(5));
                assert_eq!(failed.not_tried, not_tried, "{url}: {failed:?}");
                assert!(!failed.not_started, "{url}: {failed:?}");
            }
        }
    }

    /// A header sent twice keeps both lines where one isn't ASCII, as one
    /// character for each byte.
    #[test]
    fn a_header_line_outside_ascii_is_kept() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let answered = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                stream.read_exact(&mut byte).unwrap();
                request.extend(byte);
            }
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\
                      X-Test: covered\r\nX-Test: caf\xe9\r\n\r\n",
                )
                .unwrap();
        });
        let response = ReqwestClient::new().unwrap().get(&HttpRequest {
            url: &format!("http://127.0.0.1:{port}/keys"),
            accept: "application/json",
            user_agent: "test",
            timeout: Duration::from_secs(5),
            max_response_bytes: 1024,
        });
        answered.join().unwrap();
        assert_eq!(
            response.unwrap().header("x-test").as_deref(),
            Some("covered, caf\u{e9}")
        );
    }

    /// A lookup that takes two seconds doesn't hold up another fetch the
    /// same client makes meanwhile, which is answered at once.
    #[test]
    fn a_slow_lookup_does_not_delay_another_fetch() {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let port = server.server_addr().to_ip().unwrap().port();
        let lookup: Arc<Lookup> = Arc::new(|host: &str| {
            if host == "slow.example" {
                std::thread::sleep(Duration::from_secs(2));
            }
            Ok(addresses(&["127.0.0.1"]))
        });
        let client = Arc::new(ReqwestClient::with_lookup(lookup).unwrap());
        let get = |client: &ReqwestClient, url: &str| {
            client.get(&HttpRequest {
                url,
                accept: "application/json",
                user_agent: "test",
                timeout: Duration::from_secs(5),
                max_response_bytes: 1024,
            })
        };
        let slow_client = Arc::clone(&client);
        let slow = std::thread::spawn(move || {
            get(&slow_client, &format!("http://slow.example:{port}/keys"))
        });
        std::thread::sleep(Duration::from_millis(200));
        let answered = std::thread::spawn(move || {
            let request = server.recv().unwrap();
            request
                .respond(tiny_http::Response::from_string("{}"))
                .unwrap();
        });
        let started = Instant::now();
        let direct = get(&client, &format!("http://127.0.0.1:{port}/keys"));
        let took = started.elapsed();
        assert_eq!(direct.map(|response| response.status), Ok(200));
        assert!(
            took < Duration::from_secs(1),
            "the second fetch took {took:?} while the slow lookup ran"
        );
        answered.join().unwrap();
        let slow = slow.join().unwrap();
        assert!(
            slow.as_ref()
                .is_err_and(|reason| reason.contains("the address may not be fetched")),
            "{slow:?}"
        );
    }

    /// A client whose lookups all wait until the flag is true, the number of
    /// lookups started, and the flag.
    fn holding_client() -> (Arc<ReqwestClient>, Arc<AtomicUsize>, Arc<AtomicBool>) {
        let started = Arc::new(AtomicUsize::new(0));
        let open = Arc::new(AtomicBool::new(false));
        let (counted, opened) = (Arc::clone(&started), Arc::clone(&open));
        let lookup: Arc<Lookup> = Arc::new(move |_: &str| {
            counted.fetch_add(1, Ordering::SeqCst);
            // The limit keeps a failed test from leaving threads behind.
            let limit = Instant::now() + Duration::from_secs(120);
            while !opened.load(Ordering::SeqCst) && Instant::now() < limit {
                std::thread::sleep(Duration::from_millis(10));
            }
            Ok(addresses(&["127.0.0.1"]))
        });
        let client = Arc::new(ReqwestClient::with_lookup(lookup).unwrap());
        (client, started, open)
    }

    /// Why a fetch from the host fails.
    fn failure(client: &ReqwestClient, host: &str, timeout: Duration) -> HttpFailure {
        failure_at(client, &format!("http://{host}:9/keys"), timeout)
    }

    /// Why a fetch of the address fails.
    fn failure_at(client: &ReqwestClient, url: &str, timeout: Duration) -> HttpFailure {
        client
            .get_or_failure(&HttpRequest {
                url,
                accept: "application/json",
                user_agent: "test",
                timeout,
                max_response_bytes: 1024,
            })
            .map(|response| response.status)
            .expect_err("the fetch should fail")
    }

    /// A lookup keeps its place until its thread ends, however long ago its
    /// fetch timed out. No more run at once than the limit, a fetch past it
    /// is refused with a reason of its own, and one made after the lookups
    /// end is looked up.
    #[test]
    fn no_more_lookups_run_at_once_than_the_limit() {
        let (client, started, open) = holding_client();
        let deadline = Instant::now() + Duration::from_secs(60);
        // Each round is as many fetches as one element runs at once, and
        // every one times out while its lookup is held.
        while started.load(Ordering::SeqCst) < MAXIMUM_LOOKUPS_RUNNING {
            assert!(Instant::now() < deadline, "the limit was never reached");
            let fetches: Vec<_> = (0..MAXIMUM_FETCHES_RUNNING)
                .map(|index| {
                    let client = Arc::clone(&client);
                    std::thread::spawn(move || {
                        let host = format!("held{index}.example");
                        failure(&client, &host, Duration::from_millis(200))
                    })
                })
                .collect();
            for fetch in fetches {
                fetch.join().unwrap();
            }
        }
        for _ in 0..10 {
            let refused = failure(&client, "beyond.example", Duration::from_secs(30));
            assert!(refused.not_started, "{refused:?}");
            assert!(
                refused.reason.contains("256 lookups were already running"),
                "{refused:?}"
            );
        }
        assert_eq!(started.load(Ordering::SeqCst), MAXIMUM_LOOKUPS_RUNNING);

        open.store(true, Ordering::SeqCst);
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let failed = failure(&client, "after.example", Duration::from_secs(30));
            if failed.reason.contains("the address may not be fetched") {
                assert!(!failed.not_started, "{failed:?}");
                break;
            }
            assert!(Instant::now() < deadline, "{failed:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// A lookup that panics gives its fetch an error at once, rather than
    /// leaving it to wait for its whole time limit.
    #[test]
    fn a_lookup_that_panics_fails_its_fetch() {
        let lookup: Arc<Lookup> = Arc::new(|_: &str| panic!("the lookup panicked, as intended"));
        let client = ReqwestClient::with_lookup(lookup).unwrap();
        let failed = failure(&client, "agent.example", Duration::from_secs(10));
        assert!(
            failed
                .reason
                .contains("the host name lookup did not complete"),
            "{failed:?}"
        );
    }

    /// A lookup whose thread can't start fails its fetch as not started and
    /// gives its place back, so more fetches than the limit get the same
    /// reason and not the limit's.
    #[test]
    fn a_lookup_whose_thread_cannot_start_gives_its_place_back() {
        let lookup: Arc<Lookup> = Arc::new(|_: &str| panic!("no lookup should run"));
        let client = ReqwestClient::with_threads(lookup, |work| {
            drop(work);
            Err(std::io::Error::other("no thread can be had"))
        })
        .unwrap();
        for _ in 0..=MAXIMUM_LOOKUPS_RUNNING {
            let failed = failure(&client, "agent.example", Duration::from_secs(30));
            assert!(failed.not_started, "{failed:?}");
            assert!(failed.reason.contains("no thread can be had"), "{failed:?}");
        }
    }
}
