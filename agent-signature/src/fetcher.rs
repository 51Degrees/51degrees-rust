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

//! Fetches key directories, agent cards and registries, checking every
//! address before it is fetched and every response before it is used.

use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use chrono::TimeDelta;
use ring::digest;
use url::{Host, Position, Url};

use crate::address::is_refused;
use crate::constants::{
    AGENT_TYPE_CIMD, AGENT_TYPE_DIRECTORY, AGENT_TYPE_JWKS_URI, DIRECTORY_MEDIA_TYPE,
    JSON_MEDIA_TYPE, REGISTRY_MEDIA_TYPE, TAG_DIRECTORY,
};
use crate::element::{remember_once, LoggedKeys};
use crate::http::{HttpClient, HttpFailure, HttpRequest, HttpResponse};
use crate::keys::{AgentCard, KeyDirectory};
use crate::pending::Ended;
use crate::request_text::RequestText;
use crate::signature_base::{
    build_authority, build_signature_base, needs_another_form, trim_white_space, BaseFailure,
    ComponentResolver,
};
use crate::signature_input::{tagged_member, SignatureCandidate};
use crate::structured_field::{parse_dictionary, BareItem, Item, Member};
use crate::verify::{resolve_algorithm, verify};
use crate::Timer;

/// The status a directory, card or registry response must have.
const STATUS_OK: u16 = 200;

/// The content digest member this element checks.
const DIGEST_SHA_256: &str = "sha-256";

/// What one fetch of a key directory found.
#[derive(Debug)]
pub(crate) struct DirectoryEntry {
    /// The directory, present when the fetch succeeded.
    pub(crate) directory: Option<KeyDirectory>,
    /// The agent card the keys came from, for a member of type `cimd`.
    pub(crate) card: Option<AgentCard>,
    /// When the fetch finished, on the fetcher's timer, which the cache ages
    /// the entry from. Absent where the fetch could not start, and the entry
    /// is then old at once.
    pub(crate) fetched_at: Option<Instant>,
    /// Why the fetch failed.
    pub(crate) failure_reason: Option<String>,
    /// The `max-age` the response carried.
    pub(crate) max_age: Option<TimeDelta>,
}

impl DirectoryEntry {
    pub(crate) fn succeeded(
        directory: KeyDirectory,
        card: Option<AgentCard>,
        fetched_at: Instant,
        max_age: Option<TimeDelta>,
    ) -> Self {
        DirectoryEntry {
            directory: Some(directory),
            card,
            fetched_at: Some(fetched_at),
            failure_reason: None,
            max_age,
        }
    }

    /// A fetch that failed at `fetched_at`, or could not start where there is
    /// none.
    pub(crate) fn failed(fetched_at: Option<Instant>, reason: impl Into<String>) -> Self {
        DirectoryEntry {
            directory: None,
            card: None,
            fetched_at,
            failure_reason: Some(reason.into()),
            max_age: None,
        }
    }

    /// True when the directory was read.
    pub(crate) fn is_success(&self) -> bool {
        self.directory.is_some()
    }

    /// Whether the entry is younger than `limit` at `now`.
    pub(crate) fn is_younger_than(&self, limit: TimeDelta, now: Instant) -> bool {
        self.fetched_at.is_some_and(|fetched_at| {
            let age = now.saturating_duration_since(fetched_at);
            TimeDelta::from_std(age).is_ok_and(|age| age < limit)
        })
    }
}

/// Fetches and reads the documents an agent publishes.
pub(crate) struct Fetcher {
    client: Arc<dyn HttpClient>,
    timer: Timer,
    user_agent: String,
    max_response_bytes: usize,
    /// The documents whose failure was written as a warning, each as its
    /// `document_key`.
    failures_logged: Arc<Mutex<LoggedKeys>>,
    /// The same for the agent cards that registries list.
    card_failures_logged: Arc<Mutex<LoggedKeys>>,
    /// Whether a directory that could not be read is logged here.
    logs_failures: bool,
    /// The request the documents are fetched for, absent where the address is
    /// one the element was configured with or a registry lists.
    request: Option<RequestText>,
    /// Set once the element is gone, for the registries and their cards, whose
    /// failures are then at debug level.
    stopping: Option<Arc<AtomicBool>>,
    /// Ends the fetch early, where another can take its place.
    ended: Option<Arc<Ended>>,
}

/// Why a fetch was ended.
pub(crate) const PLACE_TAKEN: &str = "another fetch took its place";

impl Fetcher {
    pub(crate) fn new(client: Arc<dyn HttpClient>, max_response_bytes: usize) -> Self {
        Fetcher {
            client,
            timer: Arc::new(Instant::now),
            user_agent: format!(
                "51Degrees-Pipeline-AgentSignature/{}",
                env!("CARGO_PKG_VERSION")
            ),
            max_response_bytes,
            failures_logged: Arc::default(),
            card_failures_logged: Arc::default(),
            logs_failures: true,
            request: None,
            stopping: None,
            ended: None,
        }
    }

    /// The fetcher with what it fetches dated, and its warnings timed, with
    /// `timer`.
    pub(crate) fn with_timer(mut self, timer: Timer) -> Self {
        self.timer = timer;
        self
    }

    /// The time now, on the clock the entries are dated with.
    pub(crate) fn now(&self) -> Instant {
        (self.timer)()
    }

    /// The same fetcher for the check at start up, which logs its own result,
    /// so a failure is not logged here and its address can still be warned of.
    pub(crate) fn for_reachability_check(&self) -> Self {
        Fetcher {
            client: Arc::clone(&self.client),
            timer: Arc::clone(&self.timer),
            user_agent: self.user_agent.clone(),
            max_response_bytes: self.max_response_bytes,
            failures_logged: Arc::default(),
            card_failures_logged: Arc::default(),
            logs_failures: false,
            request: None,
            stopping: None,
            ended: None,
        }
    }

    /// The same fetcher for the registries and the cards they list, which are
    /// fetched with `client`. Once `stopping` is set, no failure is a warning.
    pub(crate) fn for_registries(
        &self,
        client: Arc<dyn HttpClient>,
        stopping: Arc<AtomicBool>,
    ) -> Self {
        Fetcher {
            client,
            stopping: Some(stopping),
            ..self.for_reachability_check()
        }
    }

    /// The same fetcher for the documents one request names, whose log
    /// entries are written as the elements of the request's pipeline give them.
    /// What has been warned of is shared with this one.
    pub(crate) fn for_request(&self, request: RequestText) -> Self {
        Fetcher {
            client: Arc::clone(&self.client),
            timer: Arc::clone(&self.timer),
            user_agent: self.user_agent.clone(),
            max_response_bytes: self.max_response_bytes,
            failures_logged: Arc::clone(&self.failures_logged),
            card_failures_logged: Arc::clone(&self.card_failures_logged),
            logs_failures: self.logs_failures,
            request: Some(request),
            stopping: self.stopping.clone(),
            ended: None,
        }
    }

    /// The same fetcher for one fetch, which `ended` ends early.
    pub(crate) fn ended_by(self, ended: Arc<Ended>) -> Self {
        Fetcher {
            ended: Some(ended),
            ..self
        }
    }

    /// `text` as a log entry of this fetcher has it. The elements are asked
    /// about it first, and then it is escaped and cut.
    fn written(&self, text: &str) -> String {
        match &self.request {
            Some(request) => loggable(&request.written(text)),
            None => loggable(text),
        }
    }

    /// The most read from one document.
    pub(crate) fn max_response_bytes(&self) -> usize {
        self.max_response_bytes
    }

    /// Fetch the keys at `url` for a member of type `agent_type`, abandoning
    /// the fetch at `deadline`. Never panics on what the response holds, and
    /// gives a failed entry for anything that goes wrong.
    pub(crate) fn fetch(&self, url: &str, agent_type: &str, deadline: Instant) -> DirectoryEntry {
        if !is_safe_url(url) {
            return self.failed(
                url,
                agent_type,
                HttpFailure::not_tried("the address may not be fetched"),
            );
        }
        if agent_type == AGENT_TYPE_CIMD {
            return self.fetch_card_and_keys(url, deadline);
        }
        self.fetch_directory(url, agent_type, None, deadline)
    }

    /// Read a directory the agent carried inline in a `data:` URI.
    pub(crate) fn read_inline(&self, url: &str, content: &[u8]) -> DirectoryEntry {
        let json = String::from_utf8_lossy(content);
        match KeyDirectory::parse_text(&json) {
            Some(directory) => {
                self.report_millisecond_times(url, &directory);
                DirectoryEntry::succeeded(directory, None, self.now(), None)
            }
            None => self.failed(
                url,
                AGENT_TYPE_DIRECTORY,
                HttpFailure::not_tried("the directory could not be read"),
            ),
        }
    }

    /// Fetch an agent card a registry lists, or `None` where it cannot be
    /// read. Its failure is logged as any other, but counted apart, so it
    /// never stands for that of the same card named by a request.
    pub(crate) fn fetch_card(&self, url: &str, deadline: Instant) -> Option<AgentCard> {
        self.read_card(url, self.send_configured(url, JSON_MEDIA_TYPE, deadline))
            .map_err(|failure| self.log_card_failure(url, &failure))
            .ok()
    }

    /// Logs an agent card a registry lists that could not be read.
    pub(crate) fn log_card_failure(&self, url: &str, failure: &HttpFailure) {
        log::log!(
            self.failure_level(&self.card_failures_logged, url, AGENT_TYPE_CIMD, failure),
            "The agent card at '{}' could not be read because {}. The signature status is \
             unaffected.",
            loggable_address(url),
            loggable(&failure.reason)
        );
    }

    /// Logs a registry of agent cards that could not be read.
    pub(crate) fn log_registry_failure(&self, url: &str, reason: &str) {
        log::log!(
            self.registry_level(),
            "The agent card registry at '{}' could not be read because {}. The signature status \
             is unaffected.",
            loggable_address(url),
            loggable(reason)
        );
    }

    /// Whether the element whose registries this fetches is gone.
    pub(crate) fn is_stopping(&self) -> bool {
        self.stopping
            .as_ref()
            .is_some_and(|stopping| stopping.load(Ordering::SeqCst))
    }

    /// The level of a line about a registry.
    pub(crate) fn registry_level(&self) -> log::Level {
        if self.is_stopping() {
            log::Level::Debug
        } else {
            log::Level::Warn
        }
    }

    /// Read an agent card from what was sent for it, or give the reason it
    /// cannot be read.
    fn read_card(
        &self,
        url: &str,
        sent: Result<HttpResponse, HttpFailure>,
    ) -> Result<AgentCard, HttpFailure> {
        let response = sent?;
        if response.status != STATUS_OK {
            return Err(format!("the response status was {}", response.status).into());
        }
        // The registry draft says a card is returned directly with a 200, so
        // a card reached through a redirect is not the card asked for.
        if was_redirected(&response, url) {
            return Err("the request was redirected".into());
        }
        let Some(body) = self.read_body(&response) else {
            return Err("the card was too long to read".into());
        };
        AgentCard::parse_text(&String::from_utf8_lossy(body), url)
            .ok_or_else(|| "the card could not be read".into())
    }

    /// Fetch a registry of agent cards and return the card addresses it
    /// lists that pass the address checks.
    pub(crate) fn fetch_registry(&self, url: &str, deadline: Instant) -> Vec<String> {
        if !is_safe_url(url) {
            self.log_registry_failure(url, "the address may not be fetched");
            return Vec::new();
        }
        let response = match self.send_configured(url, REGISTRY_MEDIA_TYPE, deadline) {
            Ok(response) => response,
            Err(failure) => {
                self.log_registry_failure(url, &failure.reason);
                return Vec::new();
            }
        };
        if response.status != STATUS_OK {
            self.log_registry_failure(url, &format!("the response status was {}", response.status));
            return Vec::new();
        }
        match self.read_body(&response) {
            Some(body) => parse_registry(&String::from_utf8_lossy(body)),
            None => {
                self.log_registry_failure(url, "the registry was too long to read");
                Vec::new()
            }
        }
    }

    fn fetch_card_and_keys(&self, url: &str, deadline: Instant) -> DirectoryEntry {
        let card = match self.read_card(url, self.send(url, JSON_MEDIA_TYPE, deadline)) {
            Ok(card) => card,
            Err(mut failure) => {
                failure.reason = format!("the agent card could not be read: {}", failure.reason);
                return self.failed(url, AGENT_TYPE_CIMD, failure);
            }
        };
        if let Some(jwks) = card.jwks.clone() {
            return DirectoryEntry::succeeded(jwks, Some(card), self.now(), None);
        }
        let Some(jwks_uri) = card.jwks_uri.clone().filter(|uri| !uri.is_empty()) else {
            return self.failed(url, AGENT_TYPE_CIMD, "the agent card names no keys");
        };
        // The card was fetched because of a header the sender wrote, so the
        // address it names is checked as the header's own is.
        if !is_safe_url(&jwks_uri) {
            return self.failed(
                url,
                AGENT_TYPE_CIMD,
                HttpFailure::not_tried("the agent card names an address that may not be fetched"),
            );
        }
        self.fetch_directory(&jwks_uri, AGENT_TYPE_JWKS_URI, Some(card), deadline)
    }

    fn fetch_directory(
        &self,
        url: &str,
        agent_type: &str,
        card: Option<AgentCard>,
        deadline: Instant,
    ) -> DirectoryEntry {
        let response = match self.send(url, DIRECTORY_MEDIA_TYPE, deadline) {
            Ok(response) => response,
            Err(failure) => return self.failed(url, agent_type, failure),
        };
        if response.status != STATUS_OK {
            return self.failed(
                url,
                agent_type,
                format!("the response status was {}", response.status),
            );
        }
        // The well known path is what ties a key set to a domain, so a
        // response from anywhere else is not the document asked for.
        if was_redirected(&response, url) {
            return self.failed(url, agent_type, "the request was redirected");
        }
        let media_type = media_type(&response);
        if !is_acceptable_media_type(media_type.as_deref(), agent_type) {
            return self.failed(
                url,
                agent_type,
                format!(
                    "the media type was {}",
                    media_type.as_deref().unwrap_or("absent")
                ),
            );
        }
        let Some(body) = self.read_body(&response) else {
            return self.failed(url, agent_type, "the document was too long to read");
        };
        let Some(directory) = KeyDirectory::parse_text(&String::from_utf8_lossy(body)) else {
            return self.failed(url, agent_type, "the directory could not be read");
        };
        self.report_millisecond_times(url, &directory);
        if let Err(reason) = verify_response_signature(url, &response, body, &directory) {
            return self.failed(url, agent_type, reason);
        }
        DirectoryEntry::succeeded(directory, card, self.now(), max_age(&response))
    }

    fn send(
        &self,
        url: &str,
        accept: &str,
        deadline: Instant,
    ) -> Result<HttpResponse, HttpFailure> {
        let timeout = deadline.saturating_duration_since(Instant::now());
        if timeout.is_zero() {
            return Err(HttpFailure::not_tried("the fetch timed out"));
        }
        let request = HttpRequest {
            url,
            accept,
            user_agent: &self.user_agent,
            timeout,
            max_response_bytes: self.max_response_bytes,
        };
        let Some(ended) = &self.ended else {
            return self.client.get_or_failure(&request);
        };
        let sent = match ended.is_ended() {
            false => self.client.get_unless_ended(&request, ended),
            true => Err(PLACE_TAKEN.into()),
        };
        // Nothing is known of the address of a fetch that was ended.
        sent.map_err(|failure| match ended.is_ended() {
            false => failure,
            true => HttpFailure::not_started(PLACE_TAKEN.to_owned()),
        })
    }

    /// Send for a registry or an agent card it lists. A reason the client
    /// gives is as `configured_reason` writes it.
    fn send_configured(
        &self,
        url: &str,
        accept: &str,
        deadline: Instant,
    ) -> Result<HttpResponse, HttpFailure> {
        self.send(url, accept, deadline).map_err(|failure| {
            let reason = configured_reason(&failure.reason, url);
            HttpFailure { reason, ..failure }
        })
    }

    /// The body, or `None` where it is longer than the limit, whether the
    /// response declared the length or not.
    fn read_body<'a>(&self, response: &'a HttpResponse) -> Option<&'a [u8]> {
        let declared = response
            .header("content-length")
            .and_then(|length| length.trim().parse::<u64>().ok());
        let limit = u64::try_from(self.max_response_bytes).unwrap_or(u64::MAX);
        if declared.is_some_and(|length| length > limit)
            || response.body.len() > self.max_response_bytes
        {
            return None;
        }
        Some(&response.body)
    }

    /// The entry for a fetch that failed, which is remembered for the
    /// negative cache lifetime. One whose host name lookup could not start
    /// has no date, so the next request tries again.
    pub(crate) fn failed(
        &self,
        url: &str,
        agent_type: &str,
        failure: impl Into<HttpFailure>,
    ) -> DirectoryEntry {
        let failure = failure.into();
        if self.logs_failures {
            log::log!(
                self.failure_level(&self.failures_logged, url, agent_type, &failure),
                "The key directory at '{}' could not be read because {}. The request reports \
                 the Unverified status, which is not evidence against the agent.",
                self.written(url),
                self.written(&failure.reason)
            );
        }
        let HttpFailure {
            reason,
            not_started,
            ..
        } = failure;
        let fetched_at = (!not_started).then(|| self.now());
        DirectoryEntry::failed(fetched_at, reason)
    }

    /// The level a failure is logged at. The first failure of a fetch that was
    /// tried is a warning for each address and type, for as many as `logged`
    /// remembers, and every other is debug, so the number of warnings in each
    /// `WARNINGS_RESET_MINUTES` is bounded. An address nothing was
    /// asked of is not remembered.
    fn failure_level(
        &self,
        logged: &Mutex<LoggedKeys>,
        url: &str,
        agent_type: &str,
        failure: &HttpFailure,
    ) -> log::Level {
        if self.is_stopping() {
            return log::Level::Debug;
        }
        let level = failure.level();
        let key = document_key(url, agent_type);
        if level == log::Level::Warn && !remember_once(logged, &key, (self.timer)()) {
            return log::Level::Debug;
        }
        level
    }

    fn report_millisecond_times(&self, url: &str, directory: &KeyDirectory) {
        if directory.times_were_in_milliseconds {
            log::debug!(
                "The key directory at '{}' carried key times in milliseconds where the \
                 standard uses seconds, so the times were divided by 1,000.",
                self.written(url)
            );
        }
    }
}

/// What a document is remembered by, being the type it is fetched as and its
/// address, so one type of document never stands for another at its address.
pub(crate) fn document_key(url: &str, agent_type: &str) -> String {
    format!("{agent_type} {url}")
}

/// The card addresses a registry lists, one to a line, where a `#` starts a
/// comment and blank lines are skipped. A line that fails the address checks
/// is dropped, because the lines are whatever the registry served.
pub(crate) fn parse_registry(text: &str) -> Vec<String> {
    text.split('\n')
        .map(|line| line.split('#').next().unwrap_or_default().trim())
        .filter(|line| !line.is_empty() && is_safe_url(line))
        .map(str::to_owned)
        .collect()
}

/// Whether an address may be fetched. It must be HTTPS with no user
/// information, and a host written as an IP address must be one the element
/// connects to, as `address::is_refused` decides. The built-in client checks
/// a host name's addresses when it resolves the name. A client supplied to
/// the builder resolves names itself and is responsible for that check.
pub(crate) fn is_safe_url(url: &str) -> bool {
    let Some(parsed) = parse_https_without_user_info(url) else {
        return false;
    };
    match parsed.host() {
        Some(Host::Domain(_)) => true,
        Some(Host::Ipv4(address)) => !is_refused(IpAddr::V4(address)),
        Some(Host::Ipv6(address)) => !is_refused(IpAddr::V6(address)),
        None => false,
    }
}

/// Whether an address is HTTPS with no user information, which the
/// specification asks of every address fetched, a registry's included.
pub(crate) fn is_https_without_user_info(url: &str) -> bool {
    parse_https_without_user_info(url).is_some()
}

/// The address, where it is HTTPS and carries no user information. Anything
/// before an '@' in the authority names a user rather than a host, and is a
/// well worn way of writing an address that reads as one host and connects
/// to another.
fn parse_https_without_user_info(url: &str) -> Option<Url> {
    let parsed = Url::parse(url).ok()?;
    (parsed.scheme() == "https" && parsed.username().is_empty() && parsed.password().is_none())
        .then_some(parsed)
}

/// Whether the response came from an address other than the one asked for.
/// An address that is empty or cannot be read counts as another address, so
/// a client that does not say where its answer came from is never trusted.
fn was_redirected(response: &HttpResponse, url: &str) -> bool {
    match (Url::parse(url), Url::parse(&response.url)) {
        (Ok(mut asked), Ok(mut answered)) => {
            asked.set_fragment(None);
            answered.set_fragment(None);
            asked != answered
        }
        _ => true,
    }
}

/// The media type of the response, without its parameters.
fn media_type(response: &HttpResponse) -> Option<String> {
    response.header("content-type").map(|value| {
        value
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .to_owned()
    })
}

/// A directory must carry the directory media type. A set of keys named
/// directly is an ordinary JSON document, so plain JSON is accepted for it.
fn is_acceptable_media_type(media_type: Option<&str>, agent_type: &str) -> bool {
    let Some(media_type) = media_type else {
        return false;
    };
    media_type.eq_ignore_ascii_case(DIRECTORY_MEDIA_TYPE)
        || (agent_type == AGENT_TYPE_JWKS_URI && media_type.eq_ignore_ascii_case(JSON_MEDIA_TYPE))
}

/// The `max-age` of a `Cache-Control` header.
fn max_age(response: &HttpResponse) -> Option<TimeDelta> {
    response
        .header("cache-control")?
        .split(',')
        .filter_map(|directive| {
            let (name, value) = directive.trim().split_once('=')?;
            if !name.trim().eq_ignore_ascii_case("max-age") {
                return None;
            }
            value.trim().trim_matches('"').parse::<u32>().ok()
        })
        .next()
        .and_then(|seconds| TimeDelta::try_seconds(i64::from(seconds)))
}

/// Check a key directory response's `Content-Digest`, and the signature it
/// carries under the directory tag with the key in the body its `keyid`
/// names. A readable `sha-256` digest is checked whenever the header is
/// there. The signature is checked where a `Signature-Input` that can be read
/// has an inner list member under the directory tag, so a response with no
/// `Signature-Input`, one that can't be read, or one signed only under
/// another tag is accepted, as the directory draft only recommends the
/// signature. Under the directory tag, a `Signature` header or member that
/// can't be read is a signature that can't be checked, so the response fails.
fn verify_response_signature(
    url: &str,
    response: &HttpResponse,
    body: &[u8],
    directory: &KeyDirectory,
) -> Result<(), String> {
    if let Some(digest_header) = response.header("content-digest") {
        if digest_differs(&digest_header, body) {
            return Err("the content digest did not match the body".to_owned());
        }
    }
    let Some(input) = response
        .header("signature-input")
        .and_then(|header| parse_dictionary(&header))
    else {
        return Ok(());
    };
    let Some((label, member)) = tagged_member(&input, TAG_DIRECTORY) else {
        return Ok(());
    };
    let signature = response
        .header("signature")
        .and_then(|header| parse_dictionary(&header));
    let candidate = SignatureCandidate::pair(
        member,
        signature
            .as_ref()
            .and_then(|signature| signature.get(label)),
    )
    .ok_or_else(|| "the response signature could not be read".to_owned())?;
    let candidate = &candidate;
    let resolver = ResponseResolver {
        authority: request_authority(url),
        response,
    };
    let base = build_signature_base(
        &candidate.covered_components,
        &candidate.signature_params,
        &resolver,
    )
    .map_err(|failure| match failure {
        BaseFailure::Unavailable => {
            "a covered component of the response signature could not be rebuilt".to_owned()
        }
        BaseFailure::TooLarge => {
            "the response signature base would hold more than 64 KB".to_owned()
        }
    })?;
    let key = directory
        .find_key(candidate.key_id.as_deref().unwrap_or_default())
        .ok_or_else(|| {
            "the response signature named a key the directory does not hold".to_owned()
        })?;
    let algorithm = resolve_algorithm(key, candidate.algorithm.as_deref());
    if !algorithm.supported || !verify(&algorithm.name, key, base.as_bytes(), &candidate.signature)
    {
        return Err("the response signature did not check out".to_owned());
    }
    Ok(())
}

/// Whether a `Content-Digest` header's `sha-256` member differs from the
/// body's digest. Only SHA-256 is checked, because that is what the directory
/// draft uses. A header or a `sha-256` member that can't be read, or a digest
/// of any other kind, is not evidence against the response.
fn digest_differs(header: &str, body: &[u8]) -> bool {
    let Some(dictionary) = parse_dictionary(header) else {
        return false;
    };
    let Some(Member::Item(Item {
        value: BareItem::Bytes(expected),
        ..
    })) = dictionary.get(DIGEST_SHA_256)
    else {
        return false;
    };
    digest::digest(&digest::SHA256, body).as_ref() != expected.as_slice()
}

/// The `@authority` of the request that fetched the directory.
fn request_authority(url: &str) -> Option<String> {
    let parsed = Url::parse(url).ok()?;
    let host = parsed.host_str()?;
    let authority = match parsed.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    };
    build_authority(&authority, Some(parsed.scheme()))
}

/// Finds the components of a key directory response signature.
struct ResponseResolver<'a> {
    authority: Option<String>,
    response: &'a HttpResponse,
}

impl ComponentResolver for ResponseResolver<'_> {
    fn resolve(&self, name: &str, component: &Item) -> Option<String> {
        if needs_another_form(component) {
            return None;
        }
        if name == "@authority" {
            // The directory draft has the response signature cover the
            // authority of the request, written with ';req'.
            component.parameter("req")?;
            return self.authority.clone();
        }
        // A request header or any other derived component, which this
        // element does not carry back from the request it sent.
        if name.starts_with('@') || component.parameter("req").is_some() {
            return None;
        }
        // The member a key names would have to be written again, which this
        // element does for a component of the request alone.
        if component.parameter("key").is_some() {
            return None;
        }
        self.response
            .header(name)
            .map(|value| trim_white_space(&value).to_owned())
    }
}

/// The most characters of an address, or of any other text a sender or a
/// server chose, that a log line holds.
const MAXIMUM_LOGGED_CHARACTERS: usize = 200;

/// Text a sender or a server chose, as a log line holds it. A character that
/// doesn't print is written as an escape, so the line stays one line, and so
/// is a single quote, which ends the address in the line. A backslash is
/// written as two, so an escape reads apart from the same characters sent as
/// text. The text ends, with three dots, before the first character or escape
/// that would take it past `MAXIMUM_LOGGED_CHARACTERS`, so no escape is cut in
/// two.
pub(crate) fn loggable(text: &str) -> String {
    let mut cleaned = String::new();
    let mut length = 0;
    for character in text.chars() {
        let written = match character {
            '\\' => "\\\\".to_owned(),
            '"' => character.to_string(),
            _ if character.escape_debug().len() == 1 => character.to_string(),
            _ => match u32::from(character) {
                code @ 0..=0xff => format!("\\x{code:02x}"),
                code @ 0x100..=0xffff => format!("\\u{code:04x}"),
                code => format!("\\U{code:08x}"),
            },
        };
        length += written.chars().count();
        if length > MAXIMUM_LOGGED_CHARACTERS {
            cleaned.push_str("...");
            break;
        }
        cleaned.push_str(&written);
    }
    cleaned
}

/// The address of a registry or an agent card as a log line holds it, which is
/// without its user information, query, and fragment.
pub(crate) fn loggable_address(address: &str) -> String {
    loggable(&shown_address(address))
}

/// The reason a client gives for a request to a registry or an agent card at
/// `address`, without the address. reqwest gives it at the end of its error,
/// and that part is left out. Another client can write it in any form, so a
/// reason that could have it is replaced.
fn configured_reason(reason: &str, address: &str) -> String {
    let mut written = reason.to_owned();
    if let Ok(mut parsed) = Url::parse(address) {
        written = written.replace(&format!(" for url ({parsed})"), "");
        parsed.set_fragment(None);
        written = written.replace(&format!(" for url ({parsed})"), "");
    }
    let mut hidden = address.split(['?', '#']).skip(1);
    if written.contains("://")
        || written.contains(['?', '#', '@'])
        || hidden.any(|part| !part.is_empty() && written.contains(part))
    {
        return "the HTTP client failed".to_owned();
    }
    written
}

/// An address without its user information, query, and fragment. One that is
/// no address, and has an `@`, is given as no more than its scheme.
fn shown_address(address: &str) -> String {
    if let Ok(parsed) = Url::parse(address) {
        if parsed.has_host() && matches!(parsed.scheme(), "http" | "https") {
            let host = &parsed[Position::BeforeHost..Position::AfterPath];
            return format!("{}://{host}", parsed.scheme());
        }
    }
    if address.contains('@') {
        return match address.split_once("://") {
            Some((scheme, _))
                if Url::parse(&format!("{scheme}://host"))
                    .is_ok_and(|parsed| parsed.scheme().eq_ignore_ascii_case(scheme)) =>
            {
                format!("{scheme}://...")
            }
            _ => "...".to_owned(),
        };
    }
    let cut = address.split(['?', '#']).next();
    cut.unwrap_or_default().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;

    #[test]
    fn only_https_addresses_outside_private_ranges_may_be_fetched() {
        for url in [
            "https://agent.example/keys",
            "https://8.8.8.8/keys",
            "https://[2001:4860:4860::8888]/keys",
            "https://192.0.0.9/keys",
            "https://[2001:3::1]/keys",
            "https://[64:ff9b::808:808]/keys",
        ] {
            assert!(is_safe_url(url), "{url}");
        }
        for url in [
            "http://agent.example/keys",
            "https://user@agent.example/keys",
            "https://127.0.0.1/keys",
            "https://127.1/keys",
            "https://2130706433/keys",
            "https://10.0.0.1/keys",
            "https://172.16.0.1/keys",
            "https://192.168.1.1/keys",
            "https://169.254.169.254/keys",
            "https://100.64.0.1/keys",
            "https://0.0.0.0/keys",
            "https://[::1]/keys",
            "https://[fec0::1]/keys",
            "https://[feff::1]/keys",
            "https://[::]/keys",
            "https://[fe80::1]/keys",
            "https://[fd00::1]/keys",
            "https://[::ffff:10.0.0.1]/keys",
            "https://0.1.2.3/keys",
            "https://198.18.0.1/keys",
            "https://192.0.2.1/keys",
            "https://203.0.113.1/keys",
            "https://240.0.0.1/keys",
            "https://255.255.255.255/keys",
            "https://224.0.0.1/keys",
            "https://[ff02::1]/keys",
            "https://[2001:db8::1]/keys",
            "https://[::127.0.0.1]/keys",
            "https://[64:ff9b::7f00:1]/keys",
            "https://[2002:7f00:1::]/keys",
            "not an address",
        ] {
            assert!(!is_safe_url(url), "{url}");
        }
    }

    #[test]
    fn a_registry_lists_one_safe_card_address_to_a_line() {
        let text = "# cards\nhttps://a.example/card\n\n  https://b.example/card # b\r\n\
                    http://c.example/card\nhttps://10.0.0.1/card\n";
        assert_eq!(
            parse_registry(text),
            ["https://a.example/card", "https://b.example/card"]
        );
    }

    #[test]
    fn the_shorter_max_age_is_read_from_cache_control() {
        let response = HttpResponse {
            headers: vec![("Cache-Control".to_owned(), "public, max-age=600".to_owned())],
            ..HttpResponse::default()
        };
        assert_eq!(max_age(&response), TimeDelta::try_seconds(600));
    }

    #[test]
    fn the_directory_response_signature_base_is_the_one_the_vector_records() {
        let vectors: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/fixtures/web_bot_auth_directory_response_v1.json"
        ))
        .unwrap();
        let vector = &vectors[0];
        let url = vector["request"]["target_url"].as_str().unwrap();
        let body = vector["response"]["body"].as_str().unwrap();
        let response = HttpResponse {
            status: STATUS_OK,
            url: url.to_owned(),
            headers: vector["response"]["headers"]
                .as_object()
                .unwrap()
                .iter()
                .map(|(name, value)| (name.clone(), value.as_str().unwrap().to_owned()))
                .collect(),
            body: body.as_bytes().to_vec(),
        };
        let directory = KeyDirectory::parse_text(body).unwrap();
        assert_eq!(
            verify_response_signature(url, &response, body.as_bytes(), &directory),
            Ok(())
        );
        let input = parse_dictionary(&response.header("signature-input").unwrap()).unwrap();
        let signature = parse_dictionary(&response.header("signature").unwrap()).unwrap();
        let candidate = SignatureCandidate::build_all(&input, &signature)
            .unwrap()
            .remove(0);
        let resolver = ResponseResolver {
            authority: request_authority(url),
            response: &response,
        };
        let base = build_signature_base(
            &candidate.covered_components,
            &candidate.signature_params,
            &resolver,
        );
        assert_eq!(base.ok().as_deref(), vector["signature_base"].as_str());
    }
    /// A response built from the published signed directory response, with
    /// each header the edit names replaced, or left out where its value is
    /// `None`.
    fn vector_response(body: &str, edits: &[(&str, Option<String>)]) -> (String, HttpResponse) {
        let vectors: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/fixtures/web_bot_auth_directory_response_v1.json"
        ))
        .unwrap();
        let vector = &vectors[0];
        let url = vector["request"]["target_url"].as_str().unwrap().to_owned();
        let mut headers: Vec<(String, String)> = vector["response"]["headers"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(name, value)| {
                (
                    name.to_ascii_lowercase(),
                    value.as_str().unwrap().to_owned(),
                )
            })
            .collect();
        for (name, value) in edits {
            headers.retain(|(header, _)| header != name);
            if let Some(value) = value {
                headers.push(((*name).to_owned(), value.clone()));
            }
        }
        let response = HttpResponse {
            status: STATUS_OK,
            url: url.clone(),
            headers,
            body: body.as_bytes().to_vec(),
        };
        (url, response)
    }

    /// A `Signature-Input` and `Signature` pair under the directory tag, made
    /// with the test key over the request's authority alone.
    fn signed_over_the_authority(url: &str) -> (String, String) {
        let authority = request_authority(url).unwrap();
        signed_over(&[("\"@authority\";req", &authority)])
    }

    /// The same pair over components given as their identifier and value.
    fn signed_over(components: &[(&str, &str)]) -> (String, String) {
        let identifiers: Vec<&str> = components.iter().map(|(name, _)| *name).collect();
        let params = format!(
            "({});created=1735689600;keyid=\"{}\";alg=\"ed25519\";expires=4889289600;\
             tag=\"{TAG_DIRECTORY}\"",
            identifiers.join(" "),
            fiftyone_agent_signature_test_helpers::ED25519_THUMBPRINT
        );
        let mut base = String::new();
        for (identifier, value) in components {
            base.push_str(&format!("{identifier}: {value}\n"));
        }
        base.push_str(&format!("\"@signature-params\": {params}"));
        let pair = ring::signature::Ed25519KeyPair::from_seed_unchecked(
            &fiftyone_agent_signature_test_helpers::ED25519_SEED,
        )
        .unwrap();
        let signature =
            base64::engine::general_purpose::STANDARD.encode(pair.sign(base.as_bytes()));
        (
            format!("binding0={params}"),
            format!("binding0=:{signature}:"),
        )
    }

    /// Checks a response signed over `component` and the authority, where the
    /// component's value is the header as sent.
    fn check_signed_over(component: &str, value: &str) -> Result<(), String> {
        let (url, _) = vector_response("", &[]);
        let authority = request_authority(&url).unwrap();
        let (input, signature) =
            signed_over(&[("\"@authority\";req;x", &authority), (component, value)]);
        let (url, response) = vector_response(
            "",
            &[
                ("content-digest", None),
                ("x-test", Some("a=1, b=2".to_owned())),
                ("signature-input", Some(input)),
                ("signature", Some(signature)),
            ],
        );
        let directory = KeyDirectory::parse_text(
            &fiftyone_agent_signature_test_helpers::test_key_directory(None),
        )
        .unwrap();
        verify_response_signature(&url, &response, b"", &directory)
    }

    /// A component of a directory response's signature carrying `sf`, `bs`,
    /// or `tr` can't be rebuilt, though the response is signed over the value
    /// the component has without the parameter.
    #[test]
    fn a_response_component_with_sf_bs_or_tr_cannot_be_rebuilt() {
        let (url, _) = vector_response("", &[]);
        let authority = request_authority(&url).unwrap();
        for (component, value) in [
            ("\"@authority\";req", authority.as_str()),
            ("\"x-test\"", "a=1, b=2"),
        ] {
            for (parameter, accepted) in
                [("", true), (";sf", false), (";bs", false), (";tr", false)]
            {
                let identifier = format!("{component}{parameter}");
                let result = check_signed_over(&identifier, value);
                assert_eq!(result.is_ok(), accepted, "{identifier}: {result:?}");
            }
        }
    }

    /// A header covered with `key` in a directory response's signature can't
    /// be rebuilt, whether the response is signed over the whole header or
    /// over the member.
    #[test]
    fn a_response_component_with_a_key_cannot_be_rebuilt() {
        assert_eq!(check_signed_over("\"x-test\"", "a=1, b=2"), Ok(()));
        for value in ["a=1, b=2", "1"] {
            let result = check_signed_over("\"x-test\";key=\"a\"", value);
            assert!(
                result
                    .as_ref()
                    .is_err_and(|reason| reason.contains("could not be rebuilt")),
                "{value}: {result:?}"
            );
        }
    }

    /// A key directory response is checked against its `Content-Digest`
    /// whenever it carries one, and against its signature where a readable
    /// `Signature-Input` has a member under the directory tag. A
    /// `Signature-Input` that can't be read is no signature, so the response
    /// is accepted. Under the directory tag, a `Signature` header or member
    /// that can't be read fails the response. A `Content-Digest` that can't
    /// be read is not evidence against the response, and the signature is still
    /// checked. A tagged member that isn't an inner list is skipped, and the
    /// first tagged inner list alone decides.
    #[test]
    fn the_response_signature_and_digest_follow_their_rules() {
        let vectors: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/fixtures/web_bot_auth_directory_response_v1.json"
        ))
        .unwrap();
        let published = vectors[0]["response"]["body"].as_str().unwrap().to_owned();
        let changed = published.replacen("sig", "enc", 1);
        let input = vectors[0]["response"]["headers"]["Signature-Input"]
            .as_str()
            .unwrap()
            .to_owned();
        let signature = vectors[0]["response"]["headers"]["Signature"]
            .as_str()
            .unwrap()
            .to_owned();
        let url = vectors[0]["request"]["target_url"].as_str().unwrap();
        let (good_input, good_signature) = signed_over_the_authority(url);
        // A signature of the right form that isn't the one made.
        let bad_signature = format!("binding0=:{}:", "A".repeat(86) + "==");
        // The good pair under a second label.
        let second_input = good_input.replacen("binding0=", "binding1=", 1);
        let second_signature = good_signature.replacen("binding0=", "binding1=", 1);
        let none = None::<String>;
        type Edits<'a> = Vec<(&'a str, Option<String>)>;
        let cases: Vec<(&str, &str, Edits, bool)> = vec![
            (
                "an unreadable Signature-Input",
                &changed,
                vec![
                    ("content-digest", none.clone()),
                    ("signature-input", Some(format!("{input}, ("))),
                ],
                true,
            ),
            (
                "Signature alone",
                &changed,
                vec![
                    ("content-digest", none.clone()),
                    ("signature-input", none.clone()),
                ],
                true,
            ),
            (
                "a tagged Signature-Input alone",
                &changed,
                vec![
                    ("content-digest", none.clone()),
                    ("signature", none.clone()),
                ],
                false,
            ),
            (
                "an unreadable Signature",
                &changed,
                vec![
                    ("content-digest", none.clone()),
                    ("signature", Some("(".to_owned())),
                ],
                false,
            ),
            (
                "no Signature member for the tagged label",
                &changed,
                vec![
                    ("content-digest", none.clone()),
                    (
                        "signature",
                        Some(signature.replacen("binding0=", "other=", 1)),
                    ),
                ],
                false,
            ),
            (
                "an unreadable Signature under another tag",
                &changed,
                vec![
                    ("content-digest", none.clone()),
                    (
                        "signature-input",
                        Some(input.replacen(TAG_DIRECTORY, "other", 1)),
                    ),
                    ("signature", Some("(".to_owned())),
                ],
                true,
            ),
            (
                "an unreadable Content-Digest under a good signature",
                &published,
                vec![
                    ("content-digest", Some("(".to_owned())),
                    ("signature-input", Some(good_input.clone())),
                    ("signature", Some(good_signature.clone())),
                ],
                true,
            ),
            (
                "an unreadable Content-Digest under a bad signature",
                &published,
                vec![
                    ("content-digest", Some("(".to_owned())),
                    ("signature-input", Some(good_input.clone())),
                    ("signature", Some(bad_signature.clone())),
                ],
                false,
            ),
            (
                "a Signature member that is not a byte sequence",
                &published,
                vec![
                    ("signature-input", Some(good_input.clone())),
                    ("signature", Some("binding0=\"text\"".to_owned())),
                ],
                false,
            ),
            (
                "a tagged member that is not an inner list, alone",
                &published,
                vec![
                    (
                        "signature-input",
                        Some(format!("binding0=?1;tag=\"{TAG_DIRECTORY}\"")),
                    ),
                    ("signature", Some(bad_signature.clone())),
                ],
                true,
            ),
            (
                "a tagged member that is not an inner list, then a good one",
                &published,
                vec![
                    (
                        "signature-input",
                        Some(format!("other=?1;tag=\"{TAG_DIRECTORY}\", {good_input}")),
                    ),
                    ("signature", Some(good_signature.clone())),
                ],
                true,
            ),
            (
                "a tagged member that is not an inner list, then a bad one",
                &published,
                vec![
                    (
                        "signature-input",
                        Some(format!("other=?1;tag=\"{TAG_DIRECTORY}\", {good_input}")),
                    ),
                    ("signature", Some(bad_signature.clone())),
                ],
                false,
            ),
            (
                "a bad tagged member, then a good one",
                &published,
                vec![
                    (
                        "signature-input",
                        Some(format!("{good_input}, {second_input}")),
                    ),
                    (
                        "signature",
                        Some(format!("{bad_signature}, {second_signature}")),
                    ),
                ],
                false,
            ),
            (
                "a good tagged member, then a bad one",
                &published,
                vec![
                    (
                        "signature-input",
                        Some(format!("{second_input}, {good_input}")),
                    ),
                    (
                        "signature",
                        Some(format!("{second_signature}, {bad_signature}")),
                    ),
                ],
                true,
            ),
            (
                "a digest that differs with no signature",
                &changed,
                vec![
                    ("signature-input", none.clone()),
                    ("signature", none.clone()),
                ],
                false,
            ),
            (
                "a digest that matches with no signature",
                &published,
                vec![
                    ("signature-input", none.clone()),
                    ("signature", none.clone()),
                ],
                true,
            ),
        ];
        for (name, body, edits, accepted) in cases {
            let (url, response) = vector_response(body, &edits);
            let directory = KeyDirectory::parse_text(&published).unwrap();
            let result = verify_response_signature(&url, &response, body.as_bytes(), &directory);
            assert_eq!(result.is_ok(), accepted, "{name}: {result:?}");
        }
    }

    /// Spaces and tabs around a directory response's header are not part of
    /// the value its signature covers, and a no-break space is.
    #[test]
    fn only_spaces_and_tabs_are_trimmed_from_a_response_header() {
        let response = HttpResponse {
            headers: vec![("X-Test".to_owned(), " \tcovered\u{a0}\t ".to_owned())],
            ..HttpResponse::default()
        };
        let resolver = ResponseResolver {
            authority: None,
            response: &response,
        };
        let component = crate::structured_field::parse_item("\"x-test\"").unwrap();
        assert_eq!(
            resolver.resolve("x-test", &component).as_deref(),
            Some("covered\u{a0}")
        );
    }
}
