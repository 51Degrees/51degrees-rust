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
pub(crate) use reqwest_client::{
    checked_addresses, clients_built, connect, first_to_connect, Attempt, Chosen, Lookup,
};

#[cfg(feature = "reqwest-client")]
mod reqwest_client {
    use std::collections::HashMap;
    use std::future::Future;
    use std::io::Read;
    use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
    use std::pin::Pin;
    use std::sync::atomic::AtomicUsize;
    use std::sync::{Arc, Condvar, Mutex, PoisonError};
    use std::task::{Context, Poll, Waker};
    use std::time::{Duration, Instant};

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

    /// Says whether an address may not be fetched.
    pub(crate) type Refuses = fn(IpAddr) -> bool;

    /// Opens a TCP connection to an address within the time given, and closes
    /// it.
    pub(crate) type Attempt = dyn Fn(SocketAddr, Duration) -> std::io::Result<()> + Send + Sync;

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
    /// Where several addresses pass, it tries them in the order the lookup
    /// gave them. Each gets an equal share of the time left among the
    /// addresses still to try, for its TCP connection, and the last gets all
    /// that is left. The first that takes a connection is closed again, and
    /// the request is then sent to that address, over a connection of its own.
    /// That connection has all the time that is left, because reqwest's time
    /// limit is for the whole request. Where it can't be made, the addresses
    /// after it are tried in the same way.
    ///
    /// It holds two reqwest clients, each with a thread of its own, from when
    /// it is created. One sends the request where a host has one address, or
    /// the URL holds the address, and the other sends it to the address chosen
    /// from several. A fetch creates neither.
    ///
    /// Compiled only with the `reqwest-client` feature.
    #[derive(Clone)]
    pub struct ReqwestClient {
        client: reqwest::blocking::Client,
        /// Sends each request to the address `chosen` holds for its host.
        chosen_client: reqwest::blocking::Client,
        chosen: Chosen,
        attempt: Arc<Attempt>,
    }

    impl std::fmt::Debug for ReqwestClient {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("ReqwestClient")
                .field("client", &self.client)
                .finish_non_exhaustive()
        }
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
            let resolver = CheckedResolver {
                lookup,
                start_thread,
                #[cfg(test)]
                refuses: is_refused,
                running: Arc::new(AtomicUsize::new(0)),
            };
            Self::with_resolver(resolver, Arc::new(connect))
        }

        /// Create a client whose address check and attempts are the ones
        /// given, so the tests can connect to a local address.
        #[cfg(test)]
        pub(crate) fn with_parts(
            lookup: Arc<Lookup>,
            refuses: Refuses,
            attempt: Arc<Attempt>,
        ) -> Result<Self, String> {
            let resolver = CheckedResolver {
                lookup,
                start_thread: start_lookup_thread,
                refuses,
                running: Arc::new(AtomicUsize::new(0)),
            };
            Self::with_resolver(resolver, attempt)
        }

        fn with_resolver(resolver: CheckedResolver, attempt: Arc<Attempt>) -> Result<Self, String> {
            let chosen = Chosen::default();
            Ok(ReqwestClient {
                client: build_client(resolver, |builder| builder)?,
                // No connection is kept for another request, so that each one
                // is made to the address chosen for it.
                chosen_client: build_client(chosen.clone(), |builder| {
                    builder.pool_max_idle_per_host(0)
                })?,
                chosen,
                attempt,
            })
        }

        /// Send `request`, whose URL is `url`, to the first of `addresses` that
        /// takes a connection, by `deadline`.
        fn send_to_first(
            &self,
            request: &HttpRequest<'_>,
            url: &reqwest::Url,
            addresses: &[IpAddr],
            deadline: Instant,
        ) -> Result<reqwest::Result<reqwest::blocking::Response>, HttpFailure> {
            let time_left = || deadline.saturating_duration_since(Instant::now());
            let host = url.host_str().unwrap_or_default();
            let port = url.port_or_known_default().unwrap_or_default();
            let mut to_try = addresses;
            loop {
                let index = first_to_connect(to_try, time_left, |address, share| {
                    (self.attempt)(SocketAddr::new(address, port), share).is_ok()
                });
                let held = self
                    .chosen
                    .hold(host, to_try[index], time_left())
                    .ok_or("the request timed out")?;
                let sent = send(&self.chosen_client, request, time_left());
                drop(held);
                to_try = &to_try[index + 1..];
                if to_try.is_empty() || !sent.as_ref().is_err_and(could_not_connect) {
                    return Ok(sent);
                }
            }
        }
    }

    /// Send `request` with `client`, within `timeout`.
    fn send(
        client: &reqwest::blocking::Client,
        request: &HttpRequest<'_>,
        timeout: Duration,
    ) -> reqwest::Result<reqwest::blocking::Response> {
        client
            .get(request.url)
            .header(reqwest::header::ACCEPT, request.accept)
            .header(reqwest::header::USER_AGENT, request.user_agent)
            .timeout(timeout)
            .send()
    }

    /// Whether the TCP connection of a request could not be made. That is the
    /// one failure to connect that holds the system's own error. A failure of
    /// TLS holds an error of the TLS library or one that wraps the system's.
    fn could_not_connect(error: &reqwest::Error) -> bool {
        error.is_connect()
            && cause::<std::io::Error>(error).is_some_and(|error| error.raw_os_error().is_some())
    }

    #[cfg(test)]
    thread_local! {
        static CLIENTS_BUILT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// How many reqwest clients this thread has built.
    #[cfg(test)]
    pub(crate) fn clients_built() -> usize {
        CLIENTS_BUILT.get()
    }

    /// A client that sends the requests, with `resolver` for host names and
    /// what `more` sets.
    fn build_client(
        resolver: impl Resolve + 'static,
        more: fn(reqwest::blocking::ClientBuilder) -> reqwest::blocking::ClientBuilder,
    ) -> Result<reqwest::blocking::Client, String> {
        #[cfg(test)]
        CLIENTS_BUILT.set(CLIENTS_BUILT.get() + 1);
        let builder = reqwest::blocking::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .dns_resolver(Arc::new(resolver));
        more(builder)
            .build()
            .map_err(|error| format!("the HTTP client could not be built: {error}"))
    }

    /// Opens a TCP connection to `address` within `share`, and closes it.
    pub(crate) fn connect(address: SocketAddr, share: Duration) -> std::io::Result<()> {
        TcpStream::connect_timeout(&address, share).map(drop)
    }

    /// The index of the first of `addresses`, in order, that takes a connection
    /// in its share of the time left, which `time_left` gives. A share is the
    /// time left divided by the addresses still to try. The last address is
    /// given without an attempt, because the request to it has all the time
    /// that is left. There must be at least one address.
    pub(crate) fn first_to_connect(
        addresses: &[IpAddr],
        time_left: impl Fn() -> Duration,
        mut connects: impl FnMut(IpAddr, Duration) -> bool,
    ) -> usize {
        let last = addresses.len() - 1;
        (0..last)
            .find(|index| {
                let to_try = u32::try_from(addresses.len() - index).unwrap_or(u32::MAX);
                connects(addresses[*index], time_left() / to_try)
            })
            .unwrap_or(last)
    }

    /// The addresses chosen for the requests about to connect, by host name. A
    /// resolver is told only the host name, and two requests for one host may
    /// have different addresses, so a host has one here at a time. A request
    /// for the same host waits until the one before has taken its own, which it
    /// does as it starts to connect.
    #[derive(Clone, Default)]
    pub(crate) struct Chosen(Arc<ChosenState>);

    #[derive(Default)]
    struct ChosenState {
        addresses: Mutex<HashMap<String, Arc<IpAddr>>>,
        /// Told when an address is taken.
        taken: Condvar,
    }

    impl Chosen {
        /// Holds `address` for the next connection to `host`, until it is taken
        /// or what this gives is dropped. Waits for up to `timeout` while the
        /// host has another, and gives `None` where it still has.
        pub(crate) fn hold(
            &self,
            host: &str,
            address: IpAddr,
            timeout: Duration,
        ) -> Option<HeldAddress> {
            let (mut addresses, waited) = self
                .0
                .taken
                .wait_timeout_while(lock(&self.0.addresses), timeout, |addresses| {
                    addresses.contains_key(host)
                })
                .unwrap_or_else(PoisonError::into_inner);
            if waited.timed_out() {
                return None;
            }
            let address = Arc::new(address);
            addresses.insert(host.to_owned(), Arc::clone(&address));
            Some(HeldAddress {
                chosen: self.clone(),
                host: host.to_owned(),
                address,
            })
        }

        /// Takes the address held for `host`.
        pub(crate) fn take(&self, host: &str) -> Option<IpAddr> {
            let address = lock(&self.0.addresses).remove(host)?;
            self.0.taken.notify_all();
            Some(*address)
        }
    }

    impl Resolve for Chosen {
        fn resolve(&self, name: Name) -> Resolving {
            let addrs = self
                .take(name.as_str())
                .map(|address| Box::new(std::iter::once(SocketAddr::new(address, 0))) as Addrs)
                .ok_or_else(|| "no address was chosen for the host name".into());
            Box::pin(std::future::ready(addrs))
        }
    }

    /// An address held for a request, given up when this is dropped.
    pub(crate) struct HeldAddress {
        chosen: Chosen,
        host: String,
        address: Arc<IpAddr>,
    }

    impl Drop for HeldAddress {
        fn drop(&mut self) {
            let mut addresses = lock(&self.chosen.0.addresses);
            // Once it is taken, the host may have the address of another.
            if addresses
                .get(&self.host)
                .is_some_and(|address| Arc::ptr_eq(address, &self.address))
            {
                addresses.remove(&self.host);
                self.chosen.0.taken.notify_all();
            }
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

    /// How the resolver gives back the addresses of a host with more than one
    /// that passed, so that they are tried before the request is sent. It never
    /// leaves the client.
    #[derive(Debug)]
    struct SeveralAddresses(Vec<IpAddr>);

    impl std::fmt::Display for SeveralAddresses {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("the host name has several addresses")
        }
    }

    impl std::error::Error for SeveralAddresses {}

    /// The error under this one that is an `E`, where there is one.
    fn cause<E: std::error::Error + 'static>(error: &reqwest::Error) -> Option<&E> {
        let mut source = std::error::Error::source(error);
        while let Some(cause) = source {
            if let Some(found) = cause.downcast_ref::<E>() {
                return Some(found);
            }
            source = cause.source();
        }
        None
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

    /// Resolves a host name once and gives the client the address that passed
    /// the checks. Where more than one did, it gives `SeveralAddresses`, in the
    /// order the lookup gave them. The lookup runs on a thread of its own, so
    /// the client's thread, which drives every fetch, goes on with the others
    /// while it runs. The fetch's time limit covers its wait for the lookup.
    /// The lookup itself can run for longer, so no more than
    /// `MAXIMUM_LOOKUPS_RUNNING` run at once.
    struct CheckedResolver {
        lookup: Arc<Lookup>,
        start_thread: StartThread,
        /// The check of each address, which only the tests can replace.
        #[cfg(test)]
        refuses: Refuses,
        /// The lookups running now.
        running: Arc<AtomicUsize>,
    }

    impl Resolve for CheckedResolver {
        fn resolve(&self, name: Name) -> Resolving {
            #[cfg(test)]
            let refuses = self.refuses;
            #[cfg(not(test))]
            let refuses: Refuses = is_refused;
            let checked = CheckedLookup::start(
                Arc::clone(&self.lookup),
                self.start_thread,
                refuses,
                &self.running,
                name.as_str().to_owned(),
            );
            Box::pin(async move {
                let addresses = checked.await?;
                if addresses.len() > 1 {
                    return Err(SeveralAddresses(addresses).into());
                }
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
            refuses: Refuses,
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
                lookup_thread.found = checked_addresses(&*lookup, refuses, &host);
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

    /// The addresses of `host` that `refuses` lets through. An IPv4 address the
    /// lookup gives in its IPv4-mapped form, as it does for one read from the
    /// hosts file, is checked and connected to as the IPv4 address. Gives
    /// the refused address reason where none passes, and a reason of its own
    /// where the lookup finds no address at all.
    pub(crate) fn checked_addresses(
        lookup: &Lookup,
        refuses: Refuses,
        host: &str,
    ) -> Result<Vec<IpAddr>, BoxedError> {
        let found = lookup(host)?;
        if found.is_empty() {
            return Err("the host name has no address".into());
        }
        let passed: Vec<IpAddr> = found
            .into_iter()
            .map(|address| address.to_canonical())
            .filter(|address| !refuses(*address))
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
            let started = Instant::now();
            let mut sent = send(&self.client, request, request.timeout);
            let several = sent.as_ref().err().and_then(|error| {
                let SeveralAddresses(addresses) = cause(error)?;
                Some((error.url()?.clone(), addresses.clone()))
            });
            if let Some((url, addresses)) = several {
                let deadline = started.checked_add(request.timeout).unwrap_or(started);
                sent = self.send_to_first(request, &url, &addresses, deadline)?;
            }
            let response = sent.map_err(|error| HttpFailure {
                reason: describe(&error),
                not_started: cause::<LookupNotStarted>(&error).is_some(),
                not_tried: cause::<AddressRefused>(&error).is_some(),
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
    use std::net::{IpAddr, SocketAddr};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use super::*;
    use crate::address::is_refused;
    use crate::constants::{MAXIMUM_FETCHES_RUNNING, MAXIMUM_LOOKUPS_RUNNING};

    fn addresses(list: &[&str]) -> Vec<IpAddr> {
        list.iter()
            .map(|address| address.parse().unwrap())
            .collect()
    }

    /// The checked addresses, or the reason there is none.
    fn checked(lookup: &Lookup, host: &str) -> Result<Vec<IpAddr>, String> {
        checked_addresses(lookup, is_refused, host).map_err(|error| error.to_string())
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

    /// The attempts made on `list` with six seconds left, each as its address
    /// and its share in milliseconds, and the address chosen. `takes` says how
    /// long an attempt takes and whether it connects, given its share.
    fn attempts(
        list: &[IpAddr],
        takes: impl Fn(&str, Duration) -> (Duration, bool),
    ) -> (Vec<(String, u128)>, String) {
        let left = std::cell::Cell::new(Duration::from_secs(6));
        let mut made = Vec::new();
        let chosen = first_to_connect(
            list,
            || left.get(),
            |address, share| {
                made.push((address.to_string(), share.as_millis()));
                let (took, connects) = takes(&address.to_string(), share);
                left.set(left.get() - took);
                connects
            },
        );
        (made, list[chosen].to_string())
    }

    /// Each address gets an equal share of the time left among those still to
    /// try, in the order given. One that takes no connection uses its share,
    /// one that refuses at once leaves its time to the others, and the last is
    /// chosen without an attempt.
    #[test]
    fn each_address_gets_an_equal_share_of_the_time_left() {
        let three = addresses(&["192.0.2.1", "2001:db8::2", "192.0.2.3"]);
        let silent = |_: &str, share| (share, false);
        let made = |list: &[(&str, u128)]| -> Vec<(String, u128)> {
            list.iter()
                .map(|(address, share)| ((*address).to_owned(), *share))
                .collect()
        };
        assert_eq!(
            attempts(&three, silent),
            (
                made(&[("192.0.2.1", 2000), ("2001:db8::2", 2000)]),
                "192.0.2.3".to_owned()
            )
        );
        let first_refuses = |address: &str, share| match address {
            "192.0.2.1" => (Duration::ZERO, false),
            _ => (share, false),
        };
        assert_eq!(
            attempts(&three, first_refuses),
            (
                made(&[("192.0.2.1", 2000), ("2001:db8::2", 3000)]),
                "192.0.2.3".to_owned()
            )
        );
        let second_connects = |address: &str, share| match address {
            "192.0.2.1" => (share, false),
            _ => (Duration::ZERO, true),
        };
        assert_eq!(
            attempts(&three, second_connects),
            (
                made(&[("192.0.2.1", 2000), ("2001:db8::2", 2000)]),
                "2001:db8::2".to_owned()
            )
        );
        assert_eq!(
            attempts(&three[..1], silent),
            (made(&[]), "192.0.2.1".to_owned())
        );
    }

    /// An address that may not be fetched is not tried and has no share.
    #[test]
    fn an_address_that_may_not_be_fetched_has_no_share() {
        let list = fixed(&["10.0.0.1", "8.8.8.8", "127.0.0.1", "1.1.1.1"]);
        let passed = checked(&list, "agent.example").unwrap();
        assert_eq!(
            attempts(&passed, |_, share| (share, false)),
            (vec![("8.8.8.8".to_owned(), 3000)], "1.1.1.1".to_owned())
        );
    }

    /// The attempts a client made, each as its address and its share.
    type Attempts = Arc<std::sync::Mutex<Vec<(SocketAddr, Duration)>>>;

    /// The address check, with the machine's own addresses and those of RFC
    /// 5737's 192.0.2.0/24, which no host has, let through.
    fn refused_in_tests(address: IpAddr) -> bool {
        let let_through = address.is_loopback()
            || matches!(address, IpAddr::V4(address) if address.octets()[..3] == [192, 0, 2]);
        !let_through && is_refused(address)
    }

    /// A client whose host names have the addresses of `list`, and the attempts
    /// it makes, each of which `attempt` does.
    fn client_of(
        list: &'static [&'static str],
        attempt: impl Fn(SocketAddr, Duration) -> std::io::Result<()> + Send + Sync + 'static,
    ) -> (ReqwestClient, Attempts) {
        let made = Attempts::default();
        let noted = Arc::clone(&made);
        let attempt: Arc<Attempt> = Arc::new(move |address, share| {
            noted.lock().unwrap().push((address, share));
            attempt(address, share)
        });
        let client =
            ReqwestClient::with_parts(Arc::new(fixed(list)), refused_in_tests, attempt).unwrap();
        (client, made)
    }

    /// The addresses of the attempts made.
    fn tried(made: &Attempts) -> Vec<IpAddr> {
        let made = made.lock().unwrap();
        made.iter().map(|(address, _)| address.ip()).collect()
    }

    /// An attempt no one answers.
    fn silent(_: SocketAddr, share: Duration) -> std::io::Result<()> {
        std::thread::sleep(share);
        Err(std::io::ErrorKind::TimedOut.into())
    }

    /// An attempt that fails at once.
    fn refused(_: SocketAddr, _: Duration) -> std::io::Result<()> {
        Err(std::io::ErrorKind::ConnectionRefused.into())
    }

    /// An attempt that connects.
    fn taken(_: SocketAddr, _: Duration) -> std::io::Result<()> {
        Ok(())
    }

    /// A listener on 127.0.0.1 at a port where nothing listens on ::1. A
    /// connection to ::1 at that port is refused, or fails as well where the
    /// machine has no IPv6.
    fn listener() -> (std::net::TcpListener, u16) {
        loop {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let other = SocketAddr::new("::1".parse().unwrap(), port);
            if connect(other, Duration::from_secs(10)).is_err() {
                return (listener, port);
            }
        }
    }

    /// A local server that answers `count` requests with `{}`, and its port.
    fn answering(count: usize) -> (u16, std::thread::JoinHandle<()>) {
        let (listener, port) = listener();
        let server = tiny_http::Server::from_listener(listener, None).unwrap();
        let answered = std::thread::spawn(move || {
            for _ in 0..count {
                let request = server.recv().unwrap();
                request
                    .respond(tiny_http::Response::from_string("{}"))
                    .unwrap();
            }
        });
        (port, answered)
    }

    /// The status of a fetch, or why it failed.
    fn status(client: &ReqwestClient, url: &str, timeout: Duration) -> Result<u16, String> {
        client
            .get(&HttpRequest {
                url,
                accept: "application/json",
                user_agent: "test",
                timeout,
                max_response_bytes: 1024,
            })
            .map(|response| response.status)
    }

    /// Where the first address of a host takes no connection, the request goes
    /// to the second. An address that may not be fetched is not tried and has
    /// no share.
    #[test]
    fn the_next_address_is_fetched_where_the_first_takes_no_connection() {
        for list in [
            &["192.0.2.1", "127.0.0.1"][..],
            &["10.0.0.1", "192.0.2.1", "169.254.169.254", "127.0.0.1"][..],
        ] {
            let (port, answered) = answering(1);
            let (client, made) = client_of(list, refused);
            let limit = Duration::from_secs(60);
            let url = format!("http://agent.example:{port}/keys");
            assert_eq!(status(&client, &url, limit), Ok(200), "{list:?}");
            answered.join().unwrap();
            let made = made.lock().unwrap();
            assert_eq!(made.len(), 1, "{made:?}");
            assert_eq!(
                made[0].0,
                SocketAddr::new("192.0.2.1".parse().unwrap(), port)
            );
            // Half of what the lookup left. A third or a quarter would be at
            // most 20 seconds.
            assert!(made[0].1 <= limit / 2, "{made:?}");
            assert!(made[0].1 > limit / 3, "{made:?}");
        }
    }

    /// Where no address answers, the fetch ends at its time limit with the
    /// reason a host with one address gives.
    #[test]
    fn a_host_whose_addresses_are_all_silent_fails_at_the_time_limit() {
        // It takes a connection and never answers.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let url = format!("http://agent.example:{port}/keys");
        let limit = Duration::from_secs(4);
        let (one, _) = client_of(&["127.0.0.1"], silent);
        let expected = status(&one, &url, Duration::from_secs(1));
        assert!(
            expected
                .as_ref()
                .is_err_and(|reason| reason.contains("timed out")),
            "{expected:?}"
        );

        let (client, made) = client_of(&["192.0.2.1", "192.0.2.2", "127.0.0.1"], silent);
        let started = Instant::now();
        let failed = status(&client, &url, limit);
        let took = started.elapsed();
        assert_eq!(failed, expected);
        assert_eq!(made.lock().unwrap().len(), 2);
        assert!(took >= limit, "{took:?}");
        // A request given the whole time limit after the two attempts would
        // end at more than six and a half seconds. The fetch was measured to
        // end within a quarter of a second of its limit on Linux.
        assert!(took < limit + Duration::from_secs(2), "{took:?}");
    }

    /// A host with one address, and an address written in the URL, are fetched
    /// with no attempt before the request.
    #[test]
    fn one_address_is_fetched_with_no_attempt() {
        let (port, answered) = answering(2);
        let (client, made) = client_of(&["127.0.0.1"], silent);
        for host in ["agent.example", "127.0.0.1"] {
            let url = format!("http://{host}:{port}/keys");
            assert_eq!(
                status(&client, &url, Duration::from_secs(30)),
                Ok(200),
                "{host}"
            );
        }
        answered.join().unwrap();
        assert!(made.lock().unwrap().is_empty());
    }

    /// Every fetch of a host with several addresses tries them again, from the
    /// first, and the request goes to the one that took the connection. The
    /// client creates its two reqwest clients once, and a fetch creates none.
    #[test]
    fn every_fetch_tries_the_addresses_from_the_first() {
        let before = clients_built();
        let (port, answered) = answering(2);
        let (client, made) = client_of(&["127.0.0.1", "192.0.2.2"], taken);
        assert_eq!(clients_built() - before, 2);
        let url = format!("http://agent.example:{port}/keys");
        for _ in 0..2 {
            assert_eq!(status(&client, &url, Duration::from_secs(30)), Ok(200));
        }
        answered.join().unwrap();
        assert_eq!(tried(&made), addresses(&["127.0.0.1", "127.0.0.1"]));
        assert_eq!(clients_built() - before, 2);
    }

    /// With the client's own attempts, an address that refuses is passed over
    /// for the next one, which takes the attempt and then the request.
    #[test]
    fn a_refused_connection_is_followed_by_the_next_address() {
        let (port, answered) = answering(1);
        let (client, made) = client_of(&["::1", "127.0.0.1", "192.0.2.3"], connect);
        let url = format!("http://agent.example:{port}/keys");
        assert_eq!(status(&client, &url, Duration::from_secs(30)), Ok(200));
        answered.join().unwrap();
        assert_eq!(tried(&made), addresses(&["::1", "127.0.0.1"]));
    }

    /// Where an address takes the attempt and then refuses the request's own
    /// connection, the addresses after it are tried, and the one before it is
    /// not tried again.
    #[test]
    fn a_request_that_cannot_connect_goes_to_the_next_address() {
        let (port, answered) = answering(1);
        let (client, made) = client_of(
            &["192.0.2.1", "::1", "127.0.0.1", "192.0.2.3"],
            |address, _| match address.ip() {
                IpAddr::V4(address) if !address.is_loopback() => {
                    Err(std::io::ErrorKind::ConnectionRefused.into())
                }
                _ => Ok(()),
            },
        );
        let url = format!("http://agent.example:{port}/keys");
        assert_eq!(status(&client, &url, Duration::from_secs(60)), Ok(200));
        answered.join().unwrap();
        assert_eq!(tried(&made), addresses(&["192.0.2.1", "::1", "127.0.0.1"]));
    }

    /// Over HTTPS, a request that can't connect goes to the next address as
    /// well, and TLS is given the name in the URL. Where TLS fails, whether the
    /// connection ends or is reset, no other address is tried.
    #[test]
    fn a_failure_of_tls_is_not_followed_by_the_next_address() {
        for reset in [false, true] {
            let (listener, port) = listener();
            let accepted = std::thread::spawn(move || {
                // The limit ends a failed test, where nothing connects.
                let limit = Instant::now() + Duration::from_secs(30);
                listener.set_nonblocking(true).unwrap();
                let mut stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(error) => assert!(Instant::now() < limit, "{error}"),
                    }
                    std::thread::sleep(Duration::from_millis(5));
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(30)))
                    .unwrap();
                // A TLS record's header ends with the length of what follows.
                let mut header = [0; 5];
                stream.read_exact(&mut header).unwrap();
                let length = usize::from(u16::from_be_bytes([header[3], header[4]]));
                // A connection closed with something unread is reset.
                let mut hello = vec![0; length - usize::from(reset)];
                stream.read_exact(&mut hello).unwrap();
                drop(stream);
                (listener, hello)
            });
            let (client, made) = client_of(&["::1", "127.0.0.1", "127.0.0.1"], taken);
            let url = format!("https://agent.example:{port}/keys");
            let failed = status(&client, &url, Duration::from_secs(60));
            assert!(
                failed
                    .as_ref()
                    .is_err_and(|reason| !reason.contains("timed out")),
                "{failed:?}"
            );
            let (listener, hello) = accepted.join().unwrap();
            // The byte left unread to reset the connection can be the name's.
            let name = b"agent.example";
            assert!(reset || hello.windows(name.len()).any(|part| part == name));
            assert_eq!(tried(&made), addresses(&["::1", "127.0.0.1"]));
            let another = listener.accept().map(|_| ());
            assert_eq!(
                another.map_err(|error| error.kind()),
                Err(std::io::ErrorKind::WouldBlock)
            );
        }
    }

    /// A host has one chosen address at a time, which its next connection
    /// takes, and another waits its turn. An address given up leaves the one
    /// that followed it alone.
    #[test]
    fn a_host_has_one_chosen_address_at_a_time() {
        let chosen = Chosen::default();
        let list = addresses(&["192.0.2.1", "192.0.2.2", "192.0.2.3"]);
        let short = Duration::from_millis(50);
        let first = chosen.hold("agent.example", list[0], short).unwrap();
        assert!(chosen.hold("agent.example", list[1], short).is_none());
        let other = chosen.hold("other.example", list[2], short).unwrap();

        let waiting = {
            let (chosen, address) = (chosen.clone(), list[1]);
            std::thread::spawn(move || {
                chosen.hold("agent.example", address, Duration::from_secs(60))
            })
        };
        assert_eq!(chosen.take("agent.example"), Some(list[0]));
        let second = waiting.join().unwrap().unwrap();
        drop(first);
        assert_eq!(chosen.take("agent.example"), Some(list[1]));
        assert_eq!(chosen.take("agent.example"), None);
        drop(second);

        drop(other);
        assert_eq!(chosen.take("other.example"), None);
    }

    /// Each request to an address chosen from several is made over a connection
    /// of its own, and not over the one of the fetch before, which may be to
    /// another address.
    #[test]
    fn a_connection_is_not_kept_for_another_chosen_address() {
        let (listener, port) = listener();
        let server = tiny_http::Server::from_listener(listener, None).unwrap();
        let answered = std::thread::spawn(move || {
            let request = server.recv().unwrap();
            request
                .respond(tiny_http::Response::from_string("{}"))
                .unwrap();
            server
        });
        let attempts = AtomicUsize::new(0);
        let (client, _) = client_of(&["127.0.0.1", "::1"], move |_, _| {
            match attempts.fetch_add(1, Ordering::SeqCst) {
                0 => Ok(()),
                _ => Err(std::io::ErrorKind::ConnectionRefused.into()),
            }
        });
        let url = format!("http://agent.example:{port}/keys");
        assert_eq!(status(&client, &url, Duration::from_secs(30)), Ok(200));
        let server = answered.join().unwrap();
        // Nothing listens on ::1, and the first connection is still open.
        let second = status(&client, &url, Duration::from_secs(10));
        assert!(
            second
                .as_ref()
                .is_err_and(|reason| !reason.contains("timed out")),
            "{second:?}"
        );
        drop(server);
    }

    /// As many fetches of one host as an element runs at once each reach it.
    #[test]
    fn fetches_of_one_host_at_the_same_time_each_reach_it() {
        let (port, answered) = answering(MAXIMUM_FETCHES_RUNNING);
        let (client, made) = client_of(&["127.0.0.1", "192.0.2.2"], taken);
        let fetches: Vec<_> = (0..MAXIMUM_FETCHES_RUNNING)
            .map(|_| {
                let client = client.clone();
                let url = format!("http://agent.example:{port}/keys");
                std::thread::spawn(move || status(&client, &url, Duration::from_secs(60)))
            })
            .collect();
        for fetch in fetches {
            assert_eq!(fetch.join().unwrap(), Ok(200));
        }
        answered.join().unwrap();
        assert_eq!(made.lock().unwrap().len(), MAXIMUM_FETCHES_RUNNING);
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
