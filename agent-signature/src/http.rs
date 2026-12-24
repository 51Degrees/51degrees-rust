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
    /// The response headers as `(name, value)` pairs.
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

/// Sends the GET requests the element makes.
///
/// Implementations must be `Send + Sync`, because one element serves many
/// requests at once and fetches on threads of its own.
pub trait HttpClient: Send + Sync {
    /// Send `request` and return the response for any response received,
    /// whatever its status. Return `Err` with a readable reason only where
    /// no response was received, such as a connection failure or a timeout.
    fn get(&self, request: &HttpRequest<'_>) -> Result<HttpResponse, String>;
}

#[cfg(feature = "reqwest-client")]
pub use reqwest_client::ReqwestClient;

#[cfg(all(test, feature = "reqwest-client"))]
pub(crate) use reqwest_client::{checked_addresses, Lookup};

#[cfg(feature = "reqwest-client")]
mod reqwest_client {
    use std::io::Read;
    use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
    use std::sync::Arc;

    use reqwest::dns::{Addrs, Name, Resolve, Resolving};

    use super::{HttpClient, HttpRequest, HttpResponse};
    use crate::address::{is_refused, REFUSED_ADDRESS};

    /// Looks a host name up, giving its addresses.
    pub(crate) type Lookup = dyn Fn(&str) -> std::io::Result<Vec<IpAddr>> + Send + Sync;

    /// The built-in [`HttpClient`], backed by a blocking reqwest client that
    /// follows no redirects, because the address fetched is chosen by
    /// whoever sent the request and a redirect would move the fetch
    /// somewhere the checks made before it never saw.
    ///
    /// It resolves each host name itself, once, checks every address it
    /// gets, and connects only to an address that passed. It reads no proxy
    /// from the environment, so the address it connects to is the one it
    /// checked. Where no address passes, the fetch fails with the reason
    /// "the address may not be fetched".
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
            let client = reqwest::blocking::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .no_proxy()
                .dns_resolver(Arc::new(CheckedResolver { lookup }))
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

    /// The system's own lookup of a host name.
    fn system_lookup(host: &str) -> std::io::Result<Vec<IpAddr>> {
        Ok((host, 0)
            .to_socket_addrs()?
            .map(|address| address.ip())
            .collect())
    }

    /// Resolves a host name once and gives the client only the addresses
    /// that passed the checks, in the order the lookup gave them.
    struct CheckedResolver {
        lookup: Arc<Lookup>,
    }

    impl Resolve for CheckedResolver {
        fn resolve(&self, name: Name) -> Resolving {
            let checked = checked_addresses(&*self.lookup, name.as_str());
            Box::pin(async move {
                let addresses =
                    checked.map_err(|reason| -> Box<dyn std::error::Error + Send + Sync> {
                        reason.into()
                    })?;
                let addrs: Addrs = Box::new(
                    addresses
                        .into_iter()
                        .map(|address| SocketAddr::new(address, 0)),
                );
                Ok(addrs)
            })
        }
    }

    /// The addresses of `host` the element connects to. An IPv4 address the
    /// lookup gives in its IPv4-mapped form, as it does for one read from the
    /// hosts file, is checked and connected to as the IPv4 address. Gives
    /// the refused address reason where none passes.
    pub(crate) fn checked_addresses(lookup: &Lookup, host: &str) -> Result<Vec<IpAddr>, String> {
        let found = lookup(host).map_err(|error| error.to_string())?;
        let passed: Vec<IpAddr> = found
            .into_iter()
            .map(|address| address.to_canonical())
            .filter(|address| !is_refused(*address))
            .collect();
        if passed.is_empty() {
            Err(REFUSED_ADDRESS.to_owned())
        } else {
            Ok(passed)
        }
    }

    impl HttpClient for ReqwestClient {
        fn get(&self, request: &HttpRequest<'_>) -> Result<HttpResponse, String> {
            let response = self
                .client
                .get(request.url)
                .header(reqwest::header::ACCEPT, request.accept)
                .header(reqwest::header::USER_AGENT, request.user_agent)
                .timeout(request.timeout)
                .send()
                .map_err(|error| describe(&error))?;
            let status = response.status().as_u16();
            let url = response.url().to_string();
            let headers = response
                .headers()
                .iter()
                .filter_map(|(name, value)| {
                    value
                        .to_str()
                        .ok()
                        .map(|value| (name.as_str().to_owned(), value.to_owned()))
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
    use std::net::IpAddr;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    use super::*;

    fn addresses(list: &[&str]) -> Vec<IpAddr> {
        list.iter()
            .map(|address| address.parse().unwrap())
            .collect()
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
                checked_addresses(&lookup, "agent.example"),
                Err("the address may not be fetched".to_owned()),
                "{list:?}"
            );
        }
    }

    /// Only the addresses that pass are given, in the order the lookup gave
    /// them, and an IPv4-mapped address is given as the IPv4 address.
    #[test]
    fn only_the_addresses_that_pass_are_given() {
        assert_eq!(
            checked_addresses(
                &fixed(&["127.0.0.1", "8.8.8.8", "10.0.0.1", "1.1.1.1"]),
                "agent.example"
            ),
            Ok(addresses(&["8.8.8.8", "1.1.1.1"]))
        );
        assert_eq!(
            checked_addresses(&fixed(&["::ffff:8.8.8.8"]), "agent.example"),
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
}
