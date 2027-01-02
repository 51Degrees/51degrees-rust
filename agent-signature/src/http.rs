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

use crate::pending::Ended;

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
    /// Whether the client could not start the host name lookup, or build what
    /// sends the request, so no request was sent and its failure isn't
    /// remembered.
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

    /// The failure of a fetch that did not start.
    pub(crate) fn not_started(reason: String) -> Self {
        HttpFailure {
            not_started: true,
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

    /// Send `request` as [`HttpClient::get_or_failure`] does, and return early
    /// where `ended` says so, which the built-in client can do.
    #[doc(hidden)]
    fn get_unless_ended(
        &self,
        request: &HttpRequest<'_>,
        _ended: &Ended,
    ) -> Result<HttpResponse, HttpFailure> {
        self.get_or_failure(request)
    }
}

#[cfg(feature = "reqwest-client")]
pub use reqwest_client::ReqwestClient;

#[cfg(all(test, feature = "reqwest-client"))]
pub(crate) use reqwest_client::{
    checked_addresses, connect, first_to_connect, for_tests, Attempt, Attempting, ChosenAddress,
    Lookup,
};

#[cfg(feature = "reqwest-client")]
mod reqwest_client {
    use std::future::{poll_fn, Future};
    use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
    use std::pin::Pin;
    use std::sync::atomic::AtomicUsize;
    use std::sync::{mpsc, Arc, Mutex};
    use std::task::{Context, Poll, Waker};
    use std::time::{Duration, Instant};

    use reqwest::dns::{Addrs, Name, Resolve, Resolving};
    use tokio::runtime::Handle;
    use tokio::sync::oneshot;

    use super::{HttpClient, HttpFailure, HttpRequest, HttpResponse};
    use crate::address::{is_refused, REFUSED_ADDRESS};
    use crate::constants::{MAXIMUM_LOOKUPS_RUNNING, MOST_FETCHES};
    use crate::dns;
    use crate::pending::{lock, Ended, Place};

    #[cfg(test)]
    use for_tests::now;

    /// Looks a host name up, giving its addresses.
    pub(crate) type Lookup = dyn Fn(&str) -> std::io::Result<Vec<IpAddr>> + Send + Sync;

    /// Starts a thread that does the work given, or drops it and gives the
    /// error where no thread can be had.
    pub(crate) type StartThread = fn(Box<dyn FnOnce() + Send>) -> std::io::Result<()>;

    /// Says whether an address may not be fetched.
    pub(crate) type Refuses = fn(IpAddr) -> bool;

    /// Opens a TCP connection to an address within the time given, and closes
    /// it.
    pub(crate) type Attempt = dyn Fn(SocketAddr, Duration) -> Attempting + Send + Sync;

    /// An attempt that is being made.
    pub(crate) type Attempting = Pin<Box<dyn Future<Output = std::io::Result<()>> + Send>>;

    /// Gives the DNS servers to ask.
    pub(crate) type Servers = fn() -> Vec<SocketAddr>;

    /// Whether the system checks a certificate itself here, which can ask for
    /// more about it and wait for an answer.
    const CHECK_CAN_WAIT: bool = cfg!(any(windows, target_vendor = "apple"));

    /// How long after its time limit work is still waited for, as it ends at
    /// that limit itself.
    const GRACE: Duration = Duration::from_secs(1);

    /// The thread that runs the requests of a client, which ends when this is
    /// dropped.
    pub(crate) struct Driver {
        handle: Handle,
        can_wait: bool,
        _stop: oneshot::Sender<()>,
    }

    /// Gives what work came to, or `None` where it is dropped first.
    struct Give<T>(mpsc::Sender<Option<T>>);

    impl<T> Drop for Give<T> {
        fn drop(&mut self) {
            let _ = self.0.send(None);
        }
    }

    impl Driver {
        /// `can_wait` is whether the work can hold its thread, which then
        /// leaves the other work to another thread.
        pub(crate) fn start(can_wait: bool) -> Result<Self, String> {
            let failed = |error| format!("the HTTP client could not be built: {error}");
            let mut builder = if can_wait {
                let mut builder = tokio::runtime::Builder::new_multi_thread();
                // Room for one from each fetch that any setting allows.
                builder
                    .worker_threads(1)
                    .max_blocking_threads(2 * MOST_FETCHES);
                builder
            } else {
                tokio::runtime::Builder::new_current_thread()
            };
            let runtime = builder.enable_io().enable_time().build().map_err(failed)?;
            let handle = runtime.handle().clone();
            let (stop, stopped) = oneshot::channel::<()>();
            std::thread::Builder::new()
                .name("fiftyone-agent-signature-client".to_owned())
                .spawn(move || {
                    let _ = runtime.block_on(stopped);
                    // A lookup's thread is not one of the runtime's, so there
                    // is nothing to wait for.
                    runtime.shutdown_background();
                })
                .map_err(failed)?;
            Ok(Driver {
                handle,
                can_wait,
                _stop: stop,
            })
        }

        /// Wait for `work`, which ends itself after `time`, and is dropped where
        /// `ended` ends the fetch. Gives `None` then, where it took longer, and
        /// where it panicked.
        pub(crate) fn run<T: Send + 'static>(
            &self,
            work: impl Future<Output = T> + Send + 'static,
            time: Duration,
            ended: &Ended,
        ) -> Option<T> {
            let (give, take) = mpsc::channel();
            let give = Give(give);
            let stopped = Give(give.0.clone());
            let work = async move {
                let _ = give.0.send(Some(work.await));
            };
            let task = if self.can_wait {
                let mut work = Box::pin(work);
                self.handle.spawn(poll_fn(move |context| {
                    tokio::task::block_in_place(|| work.as_mut().poll(context))
                }))
            } else {
                self.handle.spawn(work)
            };
            let abort = task.abort_handle();
            ended.when_ended(move || {
                abort.abort();
                drop(stopped);
            });
            take.recv_timeout(time.saturating_add(GRACE))
                .unwrap_or_else(|_| {
                    task.abort();
                    None
                })
        }
    }

    /// The built-in [`HttpClient`], backed by a reqwest client that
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
    /// that is left. The first connection an address takes is closed again, and
    /// the request is then sent to that address, over a connection of its own.
    /// At most eight addresses are tried, counting only those that pass.
    /// That connection has all the time that is left, because reqwest's time
    /// limit is for the whole request. Where it can't be made, the addresses
    /// after it are tried in the same way.
    ///
    /// One reqwest client sends the request where a host has one address, or
    /// the URL holds the address. A request to an address chosen from several is
    /// sent by a reqwest client that sends one at a time. A fetch takes that
    /// client once it has chosen the address, building one where none is idle,
    /// and gives it back when the request has its answer or has failed. It
    /// is kept for later fetches, so there are at most as many as requests that
    /// were being sent at once. One thread runs the requests of all of them, with
    /// more on Windows and macOS while certificates are checked. They end when
    /// this is dropped.
    ///
    /// Compiled only with the `reqwest-client` feature.
    #[derive(Clone)]
    pub struct ReqwestClient {
        client: reqwest::Client,
        driver: Arc<Driver>,
        /// The clients no request is using now, for the hosts with several
        /// addresses.
        idle: Arc<Mutex<Vec<AddressClient>>>,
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
            Self::with_threads(
                Arc::new(system_lookup),
                start_lookup_thread,
                dns::system_servers,
            )
        }

        /// Create a client that looks host names up with `lookup` alone.
        #[cfg(test)]
        pub(crate) fn with_lookup(lookup: Arc<Lookup>) -> Result<Self, String> {
            Self::with_threads(lookup, start_lookup_thread, Vec::new)
        }

        /// Create a client that looks host names up with `lookup`, on the
        /// threads `start_thread` starts, and past the limit asks the servers
        /// `lookup_servers` gives.
        pub(crate) fn with_threads(
            lookup: Arc<Lookup>,
            start_thread: StartThread,
            lookup_servers: Servers,
        ) -> Result<Self, String> {
            let resolver = CheckedResolver {
                lookup,
                start_thread,
                #[cfg(test)]
                refuses: is_refused,
                running: Arc::new(AtomicUsize::new(0)),
                servers: lookup_servers,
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
            lookup_servers: Servers,
        ) -> Result<Self, String> {
            let resolver = CheckedResolver {
                lookup,
                start_thread: start_lookup_thread,
                refuses,
                running: Arc::new(AtomicUsize::new(0)),
                servers: lookup_servers,
            };
            Self::with_resolver(resolver, attempt)
        }

        fn with_resolver(resolver: CheckedResolver, attempt: Arc<Attempt>) -> Result<Self, String> {
            Ok(ReqwestClient {
                client: build_client(resolver)?,
                driver: Arc::new(Driver::start(CHECK_CAN_WAIT)?),
                idle: Arc::default(),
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
            ended: &Ended,
        ) -> Result<Received, HttpFailure> {
            let time_left = || deadline.saturating_duration_since(now());
            let host = url.host_str().unwrap_or_default();
            let port = url.port_or_known_default().unwrap_or_default();
            let mut to_try = addresses;
            loop {
                let index = first_to_connect(to_try, time_left, |address, share| {
                    let attempt = (self.attempt)(SocketAddr::new(address, port), share);
                    self.driver
                        .run(attempt, share, ended)
                        .is_some_and(|made| made.is_ok())
                });
                let client = self.take_client()?;
                client.chosen.set(host, to_try[index]);
                let sent = self.receive(&client.client, request, time_left(), ended);
                self.give_back(client);
                to_try = &to_try[index + 1..];
                if to_try.is_empty() || !sent.as_ref().is_err_and(could_not_connect) {
                    return Ok(sent);
                }
            }
        }

        /// Send `request` with `client`, within `timeout`, and read what
        /// answers it.
        fn receive(
            &self,
            client: &reqwest::Client,
            request: &HttpRequest<'_>,
            timeout: Duration,
            ended: &Ended,
        ) -> Received {
            let sending = client
                .get(request.url)
                .header(reqwest::header::ACCEPT, request.accept)
                .header(reqwest::header::USER_AGENT, request.user_agent)
                .timeout(timeout);
            let limit = request.max_response_bytes;
            let receiving = async move {
                let response = sending.send().await.map_err(NotReceived::Failed)?;
                Ok(read(response, limit).await)
            };
            let received = self.driver.run(receiving, timeout, ended);
            received.unwrap_or(Err(NotReceived::Stopped))
        }

        /// An idle client, or a new one where none is idle.
        fn take_client(&self) -> Result<AddressClient, HttpFailure> {
            let idle = lock(&self.idle).pop();
            match idle {
                Some(client) => Ok(client),
                None => AddressClient::new().map_err(|reason| HttpFailure {
                    not_started: true,
                    ..reason.into()
                }),
            }
        }

        /// Keep `client` for a later request.
        fn give_back(&self, client: AddressClient) {
            lock(&self.idle).push(client);
        }

        /// How many clients are idle.
        #[cfg(test)]
        pub(crate) fn idle_clients(&self) -> usize {
            lock(&self.idle).len()
        }
    }

    /// A reqwest client that sends one request at a time, to the address it is
    /// given with the request.
    struct AddressClient {
        client: reqwest::Client,
        chosen: ChosenAddress,
    }

    impl AddressClient {
        fn new() -> Result<Self, String> {
            let chosen = ChosenAddress::default();
            let client = build_client(chosen.clone())?;
            Ok(AddressClient { client, chosen })
        }
    }

    /// The address a client connects to, and the host name it was chosen for.
    ///
    /// It is read and never used up, and is given only for the host it was set
    /// for, so every connection of one request goes to the same address.
    #[derive(Clone, Default)]
    pub(crate) struct ChosenAddress(Arc<Mutex<Option<(String, IpAddr)>>>);

    impl ChosenAddress {
        pub(crate) fn set(&self, host: &str, address: IpAddr) {
            *lock(&self.0) = Some((host.to_owned(), address));
        }
    }

    impl Resolve for ChosenAddress {
        fn resolve(&self, name: Name) -> Resolving {
            let addrs = match &*lock(&self.0) {
                Some((host, address)) if host == name.as_str() => {
                    Ok(Box::new(std::iter::once(SocketAddr::new(*address, 0))) as Addrs)
                }
                _ => Err("no address was chosen for the host name".into()),
            };
            Box::pin(std::future::ready(addrs))
        }
    }

    /// What a request got, being a response whose body may have failed, or why
    /// there is none.
    type Received = Result<Result<HttpResponse, String>, NotReceived>;

    /// Why a request got no response.
    enum NotReceived {
        Failed(reqwest::Error),
        /// The fetch was ended, or its work did not complete.
        Stopped,
    }

    /// The response with as much of its body as is needed. One byte beyond the
    /// limit is enough to tell a body that is too long from one that is not.
    async fn read(mut response: reqwest::Response, limit: usize) -> Result<HttpResponse, String> {
        let headers = response
            .headers()
            .iter()
            .map(|(name, value)| {
                let value = value.as_bytes().iter().copied().map(char::from).collect();
                (name.as_str().to_owned(), value)
            })
            .collect();
        let limit = limit.saturating_add(1);
        let mut body = Vec::new();
        while body.len() < limit {
            let Some(part) = response.chunk().await.map_err(|error| error.to_string())? else {
                break;
            };
            body.extend_from_slice(&part[..part.len().min(limit - body.len())]);
        }
        Ok(HttpResponse {
            status: response.status().as_u16(),
            url: response.url().to_string(),
            headers,
            body,
        })
    }

    /// Whether the TCP connection of a request could not be made. That is the
    /// one failure to connect that holds the system's own error. A failure of
    /// TLS holds an error of the TLS library or one that wraps the system's.
    fn could_not_connect(failure: &NotReceived) -> bool {
        let NotReceived::Failed(error) = failure else {
            return false;
        };
        error.is_connect()
            && cause::<std::io::Error>(error).is_some_and(|error| error.raw_os_error().is_some())
    }

    /// The clock the time limit is kept by.
    #[cfg(not(test))]
    fn now() -> Instant {
        Instant::now()
    }

    /// A client that sends the requests, with `resolver` for host names. No
    /// connection is kept for another request, so each one is made to the
    /// address chosen for it.
    fn build_client(resolver: impl Resolve + 'static) -> Result<reqwest::Client, String> {
        let builder = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .pool_max_idle_per_host(0)
            .dns_resolver(Arc::new(resolver));
        #[cfg(test)]
        let builder = for_tests::before_build(builder)?;
        builder
            .build()
            .map_err(|error| format!("the HTTP client could not be built: {error}"))
    }

    /// Opens a TCP connection to `address` within `share`, and closes it.
    pub(crate) fn connect(address: SocketAddr, share: Duration) -> Attempting {
        Box::pin(async move {
            let connecting = tokio::net::TcpStream::connect(address);
            tokio::time::timeout(share, connecting).await?.map(drop)
        })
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
    /// `MAXIMUM_LOOKUPS_RUNNING` run at once. Past that, the client's thread asks
    /// the DNS servers itself, where there are any.
    struct CheckedResolver {
        lookup: Arc<Lookup>,
        start_thread: StartThread,
        /// The check of each address, which only the tests can replace.
        #[cfg(test)]
        refuses: Refuses,
        /// The lookups running now.
        running: Arc<AtomicUsize>,
        servers: Servers,
    }

    impl Resolve for CheckedResolver {
        fn resolve(&self, name: Name) -> Resolving {
            #[cfg(test)]
            let refuses = self.refuses;
            #[cfg(not(test))]
            let refuses: Refuses = is_refused;
            let host = name.as_str().to_owned();
            let place = Place::claim(&self.running, MAXIMUM_LOOKUPS_RUNNING);
            let checked = place.map(|place| {
                CheckedLookup::start(
                    Arc::clone(&self.lookup),
                    self.start_thread,
                    refuses,
                    place,
                    host.clone(),
                )
            });
            let servers = self.servers;
            Box::pin(async move {
                let addresses = match checked {
                    Some(checked) => checked.await?,
                    None => ask_servers(&servers(), refuses, &host).await?,
                };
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

    /// The checked addresses of `host` that the DNS servers give. The system may
    /// know a name that they don't, so one they give none for is not
    /// remembered.
    async fn ask_servers(
        servers: &[SocketAddr],
        refuses: Refuses,
        host: &str,
    ) -> Result<Vec<IpAddr>, BoxedError> {
        if servers.is_empty() {
            let reason = format!("{MAXIMUM_LOOKUPS_RUNNING} lookups were already running");
            return Err(LookupNotStarted(reason).into());
        }
        let found = dns::resolve(host, servers)
            .await
            .map_err(|error| LookupNotStarted(error.to_string()))?;
        if found.is_empty() {
            return Err(LookupNotStarted("the host name has no address in DNS".to_owned()).into());
        }
        passed(found, refuses)
    }

    /// What a lookup on its own thread has found, and the task waiting on it.
    type LookupState = (Option<Result<Vec<IpAddr>, BoxedError>>, Option<Waker>);

    /// The checked addresses of a host, looked up on a thread of its own and
    /// given to the task that waits on them.
    struct CheckedLookup {
        state: Arc<Mutex<LookupState>>,
    }

    impl CheckedLookup {
        /// Start the lookup of `host`, or give the reason it can't start, where
        /// no thread can be had.
        fn start(
            lookup: Arc<Lookup>,
            start_thread: StartThread,
            refuses: Refuses,
            place: Place,
            host: String,
        ) -> Self {
            let state: Arc<Mutex<LookupState>> = Arc::new(Mutex::new((None, None)));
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

    /// The most addresses of one host a fetch tries to connect to.
    pub(crate) const MAXIMUM_ADDRESSES_TRIED: usize = 8;

    /// The first addresses of `host` that `refuses` lets through, at most
    /// [`MAXIMUM_ADDRESSES_TRIED`] of them. An IPv4 address the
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
        passed(found, refuses)
    }

    /// The first of `found` that `refuses` lets through, or the refused address
    /// reason where none passes.
    fn passed(found: Vec<IpAddr>, refuses: Refuses) -> Result<Vec<IpAddr>, BoxedError> {
        let passed: Vec<IpAddr> = found
            .into_iter()
            .map(|address| address.to_canonical())
            .filter(|address| !refuses(*address))
            .take(MAXIMUM_ADDRESSES_TRIED)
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
            self.get_unless_ended(request, &Ended::new())
        }

        fn get_unless_ended(
            &self,
            request: &HttpRequest<'_>,
            ended: &Ended,
        ) -> Result<HttpResponse, HttpFailure> {
            let started = now();
            let mut received = self.receive(&self.client, request, request.timeout, ended);
            let several = received.as_ref().err().and_then(|failure| {
                let NotReceived::Failed(error) = failure else {
                    return None;
                };
                let SeveralAddresses(addresses) = cause(error)?;
                Some((error.url()?.clone(), addresses.clone()))
            });
            if let Some((url, addresses)) = several {
                let deadline = started.checked_add(request.timeout).unwrap_or(started);
                received = self.send_to_first(request, &url, &addresses, deadline, ended)?;
            }
            match received {
                Ok(response) => response.map_err(HttpFailure::from),
                Err(NotReceived::Failed(error)) => Err(HttpFailure {
                    reason: describe(&error),
                    not_started: cause::<LookupNotStarted>(&error).is_some(),
                    not_tried: cause::<AddressRefused>(&error).is_some(),
                }),
                Err(NotReceived::Stopped) => Err("the request did not complete".into()),
            }
        }
    }

    /// What a test changes or counts, for its own thread alone.
    #[cfg(test)]
    pub(crate) mod for_tests {
        use std::cell::{Cell, RefCell};
        use std::time::{Duration, Instant};

        use reqwest::ClientBuilder;

        thread_local! {
            /// How many reqwest clients were built.
            pub(crate) static BUILT: Cell<usize> = const { Cell::new(0) };
            /// Whether no more can be built.
            pub(crate) static NO_MORE: Cell<bool> = const { Cell::new(false) };
            /// The one certificate a client built from now on trusts.
            pub(crate) static TRUSTED: RefCell<Option<reqwest::Certificate>> =
                const { RefCell::new(None) };
            /// How far the clock of the time limit was moved on.
            pub(crate) static MOVED: Cell<Duration> = const { Cell::new(Duration::ZERO) };
        }

        pub(super) fn now() -> Instant {
            Instant::now() + MOVED.get()
        }

        pub(super) fn before_build(builder: ClientBuilder) -> Result<ClientBuilder, String> {
            if NO_MORE.get() {
                return Err("no more clients in this test".to_owned());
            }
            BUILT.set(BUILT.get() + 1);
            Ok(match TRUSTED.with_borrow(Clone::clone) {
                Some(certificate) => builder.tls_certs_only([certificate]),
                None => builder,
            })
        }
    }
}

#[cfg(all(test, feature = "reqwest-client"))]
mod tests {
    use std::io::{Read, Write};
    use std::net::{IpAddr, SocketAddr};
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
    use std::sync::{mpsc, Arc};
    use std::time::{Duration, Instant};

    use super::reqwest_client::Driver;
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
            &["fec0::1", "feff::1"][..],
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

    /// At most eight addresses are given, the first that pass, and one that does
    /// not pass is not counted.
    #[test]
    fn at_most_eight_addresses_are_given() {
        let list = &[
            "10.0.0.1", "8.8.8.1", "8.8.8.2", "8.8.8.3", "8.8.8.4", "8.8.8.5", "8.8.8.6",
            "8.8.8.7", "8.8.8.8", "8.8.8.9",
        ];
        assert_eq!(
            checked(&fixed(list), "agent.example"),
            Ok(addresses(&list[1..9]))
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
        client_with(list, move |address, share| {
            let made = attempt(address, share);
            Box::pin(async move { made })
        })
    }

    /// The same with attempts that can take time.
    fn client_with(
        list: &'static [&'static str],
        attempt: impl Fn(SocketAddr, Duration) -> Attempting + Send + Sync + 'static,
    ) -> (ReqwestClient, Attempts) {
        let made = Attempts::default();
        let noted = Arc::clone(&made);
        let attempt: Arc<Attempt> = Arc::new(move |address, share| {
            noted.lock().unwrap().push((address, share));
            attempt(address, share)
        });
        let client =
            ReqwestClient::with_parts(Arc::new(fixed(list)), refused_in_tests, attempt, Vec::new)
                .unwrap();
        (client, made)
    }

    /// The addresses of the attempts made.
    fn tried(made: &Attempts) -> Vec<IpAddr> {
        let made = made.lock().unwrap();
        made.iter().map(|(address, _)| address.ip()).collect()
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
            if std::net::TcpStream::connect_timeout(&other, Duration::from_secs(10)).is_err() {
                return (listener, port);
            }
        }
    }

    /// The first connection `listener` takes. A limit ends a failed test, where
    /// nothing connects.
    fn accept(listener: &std::net::TcpListener) -> std::net::TcpStream {
        let limit = Duration::from_secs(30);
        let end = Instant::now() + limit;
        listener.set_nonblocking(true).unwrap();
        let stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error) => assert!(Instant::now() < end, "{error}"),
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        stream.set_nonblocking(false).unwrap();
        stream.set_read_timeout(Some(limit)).unwrap();
        stream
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
    /// reason a host with one address gives. The attempts move the clock and
    /// leave the request about half a second of the minute.
    #[test]
    fn a_host_whose_addresses_are_all_silent_fails_at_the_time_limit() {
        // It takes a connection and never answers.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let url = format!("http://agent.example:{port}/keys");
        let (one, _) = client_of(&["127.0.0.1"], refused);
        let expected = status(&one, &url, Duration::from_millis(500));
        assert!(
            expected
                .as_ref()
                .is_err_and(|reason| reason.contains("timed out")),
            "{expected:?}"
        );

        let (client, made) = client_of(
            &["192.0.2.1", "192.0.2.2", "127.0.0.1"],
            |address, share| {
                let took = if address.ip() == addresses(&["192.0.2.1"])[0] {
                    Duration::from_secs(59)
                } else {
                    share
                };
                for_tests::MOVED.set(for_tests::MOVED.get() + took);
                Err(std::io::ErrorKind::TimedOut.into())
            },
        );
        let started = Instant::now();
        let failed = status(&client, &url, Duration::from_secs(60));
        let took = started.elapsed();
        assert_eq!(failed, expected);
        assert_eq!(tried(&made), addresses(&["192.0.2.1", "192.0.2.2"]));
        // A request given the whole time limit would take the minute.
        assert!(took < Duration::from_secs(30), "{took:?}");
    }

    /// The lookup, the attempts, and the request have the one time limit, so the
    /// time the lookup took is not in the share of the first address.
    #[test]
    fn the_time_of_the_lookup_is_not_shared_out() {
        const LOOKUP: Duration = Duration::from_secs(1);
        let (port, answered) = answering(1);
        let shares = Arc::new(std::sync::Mutex::new(Vec::new()));
        let noted = Arc::clone(&shares);
        let client = ReqwestClient::with_parts(
            Arc::new(|_: &str| {
                std::thread::sleep(LOOKUP);
                Ok(addresses(&["127.0.0.1", "::1"]))
            }),
            refused_in_tests,
            Arc::new(move |_, share| {
                noted.lock().unwrap().push(share);
                Box::pin(async { Ok(()) })
            }),
            Vec::new,
        )
        .unwrap();
        let limit = Duration::from_secs(60);
        let url = format!("http://agent.example:{port}/keys");
        assert_eq!(status(&client, &url, limit), Ok(200));
        answered.join().unwrap();
        let shares = shares.lock().unwrap();
        assert_eq!(shares.len(), 1);
        assert!(shares[0] <= (limit - LOOKUP) / 2, "{shares:?}");
    }

    /// A host with one address, and an address written in the URL, are fetched
    /// with no attempt before the request.
    #[test]
    fn one_address_is_fetched_with_no_attempt() {
        let (port, answered) = answering(2);
        let (client, made) = client_of(&["127.0.0.1"], refused);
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
    /// first fetch builds the reqwest client that sends it, and the second uses
    /// that one again.
    #[test]
    fn every_fetch_tries_the_addresses_from_the_first() {
        let before = for_tests::BUILT.get();
        let (port, answered) = answering(2);
        let (client, made) = client_of(&["127.0.0.1", "::1"], taken);
        assert_eq!(for_tests::BUILT.get() - before, 1);
        let url = format!("http://agent.example:{port}/keys");
        for _ in 0..2 {
            assert_eq!(status(&client, &url, Duration::from_secs(30)), Ok(200));
            assert_eq!(for_tests::BUILT.get() - before, 2);
        }
        answered.join().unwrap();
        assert_eq!(tried(&made), addresses(&["127.0.0.1", "127.0.0.1"]));
    }

    /// Where the reqwest client of a fetch can't be built, no request is sent,
    /// and the fetch fails at once with a failure that isn't remembered.
    #[test]
    fn a_fetch_whose_client_cannot_be_built_is_not_started() {
        let (client, made) = client_of(&["127.0.0.1", "::1"], taken);
        for_tests::NO_MORE.set(true);
        let started = Instant::now();
        let failed = failure(&client, "agent.example", Duration::from_secs(60));
        assert!(started.elapsed() < Duration::from_secs(30));
        assert!(failed.not_started, "{failed:?}");
        assert!(
            failed.reason.contains("no more clients in this test"),
            "{failed:?}"
        );
        assert_eq!(tried(&made), addresses(&["127.0.0.1"]));
    }

    /// A fetch holds no reqwest client while it tries the addresses, neither
    /// before its request nor after one that could not connect.
    #[test]
    fn a_fetch_holds_no_client_while_it_tries_the_addresses() {
        let before = for_tests::BUILT.get();
        let (port, answered) = answering(2);
        let current = Arc::new(std::sync::OnceLock::<ReqwestClient>::new());
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let (client, _) = client_of(&["192.0.2.1", "::1", "127.0.0.1", "::1"], {
            let (current, seen) = (Arc::clone(&current), Arc::clone(&seen));
            move |address, _| {
                // Those built for hosts with several addresses, and how many of
                // them are idle.
                let built = for_tests::BUILT.get() - before - 1;
                let idle = current.get().unwrap().idle_clients();
                seen.lock().unwrap().push((built, idle));
                if address.ip() == addresses(&["192.0.2.1"])[0] {
                    return Err(std::io::ErrorKind::ConnectionRefused.into());
                }
                Ok(())
            }
        });
        assert!(current.set(client.clone()).is_ok());
        let url = format!("http://agent.example:{port}/keys");
        for expected in [[(0, 0), (0, 0), (1, 1)], [(1, 1), (1, 1), (1, 1)]] {
            assert_eq!(status(&client, &url, Duration::from_secs(60)), Ok(200));
            assert_eq!(std::mem::take(&mut *seen.lock().unwrap()), expected);
        }
        answered.join().unwrap();
    }

    /// With the client's own attempts, an address that refuses is passed over
    /// for the next one, which takes the attempt and then the request.
    #[test]
    fn a_refused_connection_is_followed_by_the_next_address() {
        let (port, answered) = answering(1);
        let (client, made) = client_with(&["::1", "127.0.0.1", "::1"], connect);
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
        let (client, made) =
            client_of(
                &["192.0.2.1", "::1", "127.0.0.1", "::1"],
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
                let mut stream = accept(&listener);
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

    /// The DER encoding of one value, as X.690 sets out.
    fn der(tag: u8, parts: &[&[u8]]) -> Vec<u8> {
        let body = parts.concat();
        let length = body.len().to_be_bytes();
        // The length takes as few bytes as hold it, after a count of them
        // where it is more than 127.
        let used = &length[length.iter().position(|byte| *byte != 0).unwrap()..];
        let mut value = vec![tag];
        if body.len() > 127 {
            value.push(0x80 | u8::try_from(used.len()).unwrap());
        }
        value.extend(used);
        value.extend(body);
        value
    }

    /// A key, as PKCS #8, and a certificate signed with it, for a host name.
    fn certificate_for(host: &str) -> (Vec<u8>, Vec<u8>) {
        use ring::signature::{EcdsaKeyPair, KeyPair, ECDSA_P256_SHA256_ASN1_SIGNING};
        let random = ring::rand::SystemRandom::new();
        let algorithm = &ECDSA_P256_SHA256_ASN1_SIGNING;
        let key = EcdsaKeyPair::generate_pkcs8(algorithm, &random).unwrap();
        let pair = EcdsaKeyPair::from_pkcs8(algorithm, key.as_ref(), &random).unwrap();

        let sequence = |parts: &[&[u8]]| der(0x30, parts);
        let ecdsa_with_sha256 = sequence(&[b"\x06\x08\x2a\x86\x48\xce\x3d\x04\x03\x02"]);
        let common_name = sequence(&[b"\x06\x03\x55\x04\x03", &der(0x0c, &[host.as_bytes()])]);
        let name = sequence(&[&der(0x31, &[&common_name])]);
        let public_key = sequence(&[
            &sequence(&[
                b"\x06\x07\x2a\x86\x48\xce\x3d\x02\x01",
                b"\x06\x08\x2a\x86\x48\xce\x3d\x03\x01\x07",
            ]),
            &der(0x03, &[&[0], pair.public_key().as_ref()]),
        ]);
        let host_names = der(0x04, &[&sequence(&[&der(0x82, &[host.as_bytes()])])]);
        let signed = sequence(&[
            &der(0xa0, &[b"\x02\x01\x02"]),
            b"\x02\x01\x01",
            &ecdsa_with_sha256,
            &name,
            &sequence(&[
                &der(0x17, &[b"200101000000Z"]),
                &der(0x18, &[b"21250101000000Z"]),
            ]),
            &name,
            &public_key,
            &der(
                0xa3,
                &[&sequence(&[&sequence(&[
                    b"\x06\x03\x55\x1d\x11",
                    &host_names,
                ])])],
            ),
        ]);
        let signature = pair.sign(&random, &signed).unwrap();
        let certificate = sequence(&[
            &signed,
            &ecdsa_with_sha256,
            &der(0x03, &[&[0], signature.as_ref()]),
        ]);
        (key.as_ref().to_vec(), certificate)
    }

    /// Over HTTPS, a request to an address chosen from several checks the
    /// certificate against the name in the URL, and sends that name to TLS and
    /// in the Host header. The system refuses a certificate that it doesn't trust.
    #[test]
    fn a_chosen_address_is_fetched_over_https_by_the_name_in_the_url() {
        for (certificate_name, trusted) in [
            ("agent.example", true),
            ("other.example", true),
            ("agent.example", false),
        ] {
            let answers = trusted && certificate_name == "agent.example";
            let (key, certificate) = certificate_for(certificate_name);
            let config = rustls::ServerConfig::builder_with_provider(Arc::new(
                rustls::crypto::aws_lc_rs::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![certificate.clone().into()],
                rustls::pki_types::PrivateKeyDer::Pkcs8(key.into()),
            )
            .unwrap();
            let (listener, port) = listener();
            // What TLS and the request say the host is, where one arrives.
            let served = std::thread::spawn(move || {
                let mut stream = accept(&listener);
                let mut tls = rustls::ServerConnection::new(Arc::new(config)).unwrap();
                let mut request = Vec::new();
                {
                    let mut secured = rustls::Stream::new(&mut tls, &mut stream);
                    while !request.ends_with(b"\r\n\r\n") {
                        let mut byte = [0];
                        secured.read_exact(&mut byte).ok()?;
                        request.extend(byte);
                    }
                    secured
                        .write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        )
                        .unwrap();
                }
                let request = String::from_utf8(request).unwrap().to_ascii_lowercase();
                let host = request.lines().find_map(|line| line.strip_prefix("host: "));
                Some((tls.server_name()?.to_owned(), host?.to_owned()))
            });

            for_tests::TRUSTED
                .set(trusted.then(|| reqwest::Certificate::from_der(&certificate).unwrap()));
            let (client, made) = client_of(&["::1", "127.0.0.1", "::1"], taken);
            let url = format!("https://agent.example:{port}/keys");
            let answer = status(&client, &url, Duration::from_secs(60));
            for_tests::TRUSTED.set(None);
            let served = served.join().unwrap();
            if answers {
                assert_eq!(answer, Ok(200));
                let host = format!("agent.example:{port}");
                assert_eq!(served, Some(("agent.example".to_owned(), host)));
            } else {
                assert!(
                    answer
                        .as_ref()
                        .is_err_and(|reason| reason.contains("certificate")),
                    "{answer:?}"
                );
                assert_eq!(served, None);
            }
            assert_eq!(tried(&made), addresses(&["::1", "127.0.0.1"]));
        }
    }

    /// The address set for a host is given each time it is asked for, and not
    /// for another host.
    #[test]
    fn a_chosen_address_is_not_used_up() {
        use std::task::{Context, Poll, Waker};

        use reqwest::dns::Resolve;

        let chosen = ChosenAddress::default();
        let ask = |host: &str| -> Option<Vec<IpAddr>> {
            let mut found = chosen.resolve(host.parse().unwrap());
            match found.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
                Poll::Ready(Ok(found)) => Some(found.map(|address| address.ip()).collect()),
                Poll::Ready(Err(_)) => None,
                Poll::Pending => panic!("the address should be there at once"),
            }
        };
        assert_eq!(ask("agent.example"), None);
        for address in addresses(&["192.0.2.1", "192.0.2.2"]) {
            chosen.set("agent.example", address);
            for _ in 0..3 {
                assert_eq!(ask("agent.example"), Some(vec![address]));
            }
            assert_eq!(ask("other.example"), None);
        }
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

    /// As many fetches as an element runs at once, each of another host, each
    /// have the address of their own host.
    #[test]
    fn fetches_at_the_same_time_each_reach_their_own_host() {
        let (port, answered) = answering(MAXIMUM_FETCHES_RUNNING);
        let (client, made) = client_of(&["127.0.0.1", "::1"], taken);
        let fetches: Vec<_> = (0..MAXIMUM_FETCHES_RUNNING)
            .map(|index| {
                let client = client.clone();
                let url = format!("http://agent{index}.example:{port}/keys");
                std::thread::spawn(move || status(&client, &url, Duration::from_secs(60)))
            })
            .collect();
        for fetch in fetches {
            assert_eq!(fetch.join().unwrap(), Ok(200));
        }
        answered.join().unwrap();
        assert_eq!(made.lock().unwrap().len(), MAXIMUM_FETCHES_RUNNING);
    }

    /// A fetch that ends at its time limit leaves the other fetches of the same
    /// host alone. Half of these have a time limit that ends before or as they
    /// connect, by what the others take, and the others always have an answer.
    #[test]
    fn a_fetch_that_ended_takes_no_address_of_another() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                std::thread::spawn(move || {
                    let mut request = [0; 1024];
                    let _ = stream.read(&mut request);
                    let _ = stream.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                });
            }
        });
        let (client, _) = client_of(&["127.0.0.1", "127.0.0.1"], taken);
        let url = format!("http://agent.example:{port}/keys");
        // The microseconds the last fetch with an answer took.
        let latest = Arc::new(AtomicU64::new(10_000));
        let threads: Vec<_> = (0..64_u64)
            .map(|thread| {
                let (client, url) = (client.clone(), url.clone());
                let latest = Arc::clone(&latest);
                std::thread::spawn(move || {
                    let short = thread % 2 == 0;
                    let mut failures = Vec::new();
                    for round in 0..150_u64 {
                        let limit = if short {
                            let part = 1 + (thread * 131 + round * 977) % 100;
                            Duration::from_micros(latest.load(Ordering::SeqCst) * part / 100)
                        } else {
                            Duration::from_secs(60)
                        };
                        let started = Instant::now();
                        let answer = status(&client, &url, limit);
                        if !short {
                            let took = started.elapsed().as_micros();
                            latest.store(u64::try_from(took).unwrap(), Ordering::SeqCst);
                        }
                        if !short && answer != Ok(200) {
                            failures.push(answer);
                        }
                    }
                    failures
                })
            })
            .collect();
        let failures: Vec<_> = threads
            .into_iter()
            .flat_map(|thread| thread.join().unwrap())
            .collect();
        assert!(
            failures.is_empty(),
            "{} of 4800 failed, the first with {:?}",
            failures.len(),
            failures[0]
        );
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

    /// A lookup that is held doesn't hold up another fetch the same client
    /// makes meanwhile, which is answered before the lookup ends.
    #[test]
    fn a_slow_lookup_does_not_delay_another_fetch() {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let port = server.server_addr().to_ip().unwrap().port();
        let (client, lookups, open) = holding_client();
        // Far longer than the fetches take, so it only ends a hang.
        let guard = Duration::from_secs(60);
        let get = move |client: &ReqwestClient, url: &str| {
            client.get(&HttpRequest {
                url,
                accept: "application/json",
                user_agent: "test",
                timeout: guard,
                max_response_bytes: 1024,
            })
        };
        let slow_client = Arc::clone(&client);
        let slow = std::thread::spawn(move || {
            get(&slow_client, &format!("http://slow.example:{port}/keys"))
        });
        let deadline = Instant::now() + guard;
        while lookups.load(Ordering::SeqCst) == 0 {
            assert!(Instant::now() < deadline, "the lookup never started");
            std::thread::sleep(Duration::from_millis(5));
        }
        let answered = std::thread::spawn(move || {
            let request = server.recv().unwrap();
            request
                .respond(tiny_http::Response::from_string("{}"))
                .unwrap();
        });
        let direct = get(&client, &format!("http://127.0.0.1:{port}/keys"));
        assert_eq!(direct.map(|response| response.status), Ok(200));
        assert!(!slow.is_finished(), "the held lookup ended first");
        answered.join().unwrap();
        open.store(true, Ordering::SeqCst);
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

    /// The DNS server of the next test.
    static DNS: std::sync::OnceLock<SocketAddr> = std::sync::OnceLock::new();

    /// Past the limit on lookups, a name is asked for from the DNS servers. Its
    /// address is checked as any other is, and a name they don't have is not
    /// remembered.
    #[test]
    fn a_name_past_the_limit_on_lookups_is_asked_for_from_the_dns_servers() {
        let (dns, _) = crate::dns::tests::server(|name, kind| {
            (name == "agent.example" && kind == 1).then_some(vec![127, 0, 0, 1])
        });
        DNS.set(dns).unwrap();
        let (hold, held) = std::sync::mpsc::channel::<()>();
        let held = std::sync::Mutex::new(held);
        let lookup: Arc<Lookup> = Arc::new(move |_: &str| {
            let _ = held.lock().map(|held| held.recv());
            Err(std::io::Error::other("held"))
        });
        let servers = || DNS.get().copied().into_iter().collect();
        let refuses = Arc::new(connect);
        let client =
            ReqwestClient::with_parts(Arc::clone(&lookup), refused_in_tests, refuses, servers)
                .unwrap();
        std::thread::scope(|scope| {
            for index in 0..MAXIMUM_LOOKUPS_RUNNING {
                let client = &client;
                scope.spawn(move || {
                    failure(client, &format!("a{index}.example"), Duration::from_secs(5))
                });
            }
        });
        let (port, answered) = answering(1);
        let url = format!("http://agent.example:{port}/keys");
        assert_eq!(status(&client, &url, Duration::from_secs(30)), Ok(200));
        answered.join().unwrap();
        let missing = failure(&client, "other.example", Duration::from_secs(30));
        assert!(missing.not_started, "{missing:?}");
        assert!(missing.reason.contains("no address in DNS"), "{missing:?}");
        drop(hold);
    }

    /// Each task has its own time limit, and another goes on beside one that
    /// uses its thread where `can_wait` is set.
    #[test]
    fn each_task_has_its_own_time_limit() {
        for can_wait in [true, false] {
            let driver = Driver::start(can_wait).unwrap();
            let (release, released) = mpsc::channel::<()>();
            let (began, beginning) = mpsc::channel();
            let busy = async move {
                began.send(()).unwrap();
                let _ = released.recv();
            };
            std::thread::scope(|scope| {
                let first = scope.spawn(|| driver.run(busy, Duration::ZERO, &Ended::new()));
                beginning.recv().unwrap();
                let other = async {
                    tokio::time::sleep(Duration::from_millis(1)).await;
                    7
                };
                let time = if can_wait { 60 } else { 0 };
                let given = driver.run(other, Duration::from_secs(time), &Ended::new());
                assert_eq!(given, can_wait.then_some(7));
                assert_eq!(first.join().unwrap(), None);
            });
            drop(release);
        }
    }

    /// A connection is closed after its fetch, so another fetch from the same
    /// host makes its own.
    #[test]
    fn a_connection_is_closed_after_its_fetch() {
        let (listener, port) = listener();
        let made = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&made);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                count.fetch_add(1, Ordering::SeqCst);
                std::thread::spawn(move || {
                    let mut request = [0; 1024];
                    while stream.read(&mut request).is_ok_and(|read| read > 0) {
                        let answer = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}";
                        let _ = stream.write_all(answer);
                    }
                });
            }
        });
        let (client, _) = client_of(&["127.0.0.1"], refused);
        let url = format!("http://agent.example:{port}/keys");
        for _ in 0..2 {
            assert_eq!(status(&client, &url, Duration::from_secs(30)), Ok(200));
        }
        assert_eq!(made.load(Ordering::SeqCst), 2);
    }

    /// A fetch that is ended returns at once, whatever it is waiting for, and
    /// its connection is closed.
    #[test]
    fn a_fetch_that_is_ended_returns_and_closes_its_connection() {
        let (listener, port) = listener();
        // Ends a fetch with `client` once `waiting` returns.
        let end_once = |client: ReqwestClient, waiting: &mut dyn FnMut()| {
            let ended = Arc::new(Ended::new());
            let ends = Arc::clone(&ended);
            let fetch = std::thread::spawn(move || {
                client.get_unless_ended(
                    &HttpRequest {
                        url: &format!("http://agent.example:{port}/keys"),
                        accept: "application/json",
                        user_agent: "test",
                        timeout: Duration::from_secs(600),
                        max_response_bytes: 1024,
                    },
                    &ended,
                )
            });
            waiting();
            assert!(!fetch.is_finished());
            ends.end();
            assert!(fetch.join().unwrap().is_err());
        };

        // This one waits for an answer to its request.
        let (client, _) = client_of(&["127.0.0.1"], refused);
        let mut connection = None;
        end_once(client, &mut || {
            let mut stream = accept(&listener);
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                stream.read_exact(&mut byte).unwrap();
                request.extend(byte);
            }
            assert!(request.starts_with(b"GET /keys"));
            connection = Some(stream);
        });
        let mut rest = Vec::new();
        assert_eq!(connection.unwrap().read_to_end(&mut rest).unwrap(), 0);

        // This one is still trying its first address.
        let (silent, made) = client_with(&["192.0.2.1", "127.0.0.1"], |_, _| {
            Box::pin(std::future::pending())
        });
        end_once(silent, &mut || {
            let limit = Instant::now() + Duration::from_secs(30);
            while tried(&made).is_empty() {
                assert!(Instant::now() < limit, "no address was tried");
                std::thread::sleep(Duration::from_millis(5));
            }
        });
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
        let client = ReqwestClient::with_threads(
            lookup,
            |work| {
                drop(work);
                Err(std::io::Error::other("no thread can be had"))
            },
            Vec::new,
        )
        .unwrap();
        for _ in 0..=MAXIMUM_LOOKUPS_RUNNING {
            let failed = failure(&client, "agent.example", Duration::from_secs(30));
            assert!(failed.not_started, "{failed:?}");
            assert!(failed.reason.contains("no thread can be had"), "{failed:?}");
        }
    }
}
