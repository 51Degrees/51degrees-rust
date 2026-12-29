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

//! The registries of agent cards, each of which is read again, with the cards
//! it lists, an hour after it was last fetched.
//!
//! A signature that a card could match starts the reads that are due, so
//! nothing is fetched while none arrives. Each registry is read on a thread of
//! its own, and each fetch runs on another, because a client can't be stopped
//! and the read ends where one doesn't return.

use std::collections::{HashMap, HashSet};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::element::{deadline_after, BACKGROUND_THREAD_NAME};
use crate::fetcher::{loggable_address, Fetcher};
use crate::http::HttpFailure;
use crate::keys::AgentCard;
use crate::pending::{lock, Pending, Place};

/// How long a registry and a card are kept for, each from the end of its own
/// fetch.
pub(crate) const REGISTRY_LIFETIME: Duration = Duration::from_secs(60 * 60);

/// How long after its time limit a fetch may take to return, before it counts
/// as still running. A client that stops by itself returns at about the same
/// moment.
const CLIENT_GRACE: Duration = Duration::from_secs(1);

/// The registries of agent cards, in the order they were configured.
pub(crate) struct RegistrySet {
    fetcher: Arc<Fetcher>,
    fetch_timeout: Duration,
    /// Set once the element is gone, which ends every read.
    stopping: Arc<AtomicBool>,
    all: Vec<Registry>,
    /// What each registry gave, in the same order.
    states: Mutex<Vec<State>>,
    /// Told of each card that is added and each read that ends.
    changed: Condvar,
}

/// One registry.
struct Registry {
    url: String,
    /// The fetches of it and its cards that the client has not returned from,
    /// which are never more than one.
    fetching: Arc<AtomicUsize>,
}

#[derive(Default)]
struct State {
    /// When the last fetch of the registry ended, or when the last read
    /// started where it made none. Absent before the first read.
    fetched: Option<Instant>,
    /// Until when a request waits for a card of the read that is running,
    /// which is the first fetch timeout of the read. Absent where none runs.
    waited_until: Option<Instant>,
    /// The cards of the newest read, by the address of their keys.
    cards: HashMap<String, KeptCard>,
    /// Those of the read before it, while the newest runs.
    before: HashMap<String, KeptCard>,
}

/// A card and when its fetch ended.
struct KeptCard {
    card: Arc<AgentCard>,
    fetched: Instant,
}

impl RegistrySet {
    pub(crate) fn new(
        fetcher: Fetcher,
        urls: &[String],
        fetch_timeout: Duration,
        stopping: Arc<AtomicBool>,
    ) -> Self {
        RegistrySet {
            fetcher: Arc::new(fetcher),
            fetch_timeout,
            stopping,
            all: urls
                .iter()
                .map(|url| Registry {
                    url: url.clone(),
                    fetching: Arc::default(),
                })
                .collect(),
            states: Mutex::new(urls.iter().map(|_| State::default()).collect()),
            changed: Condvar::new(),
        }
    }

    /// Start a read of every registry that was never read, or whose last fetch
    /// ended an hour ago, unless one runs already. One whose thread can't be
    /// started is tried again by the next request.
    pub(crate) fn start_due(self: &Arc<Self>) {
        let mut not_started = Vec::new();
        {
            let mut states = lock(&self.states);
            let now = self.fetcher.now();
            for (index, state) in states.iter_mut().enumerate() {
                if state.waited_until.is_some()
                    || state.fetched.is_some_and(|time| in_its_hour(time, now))
                {
                    continue;
                }
                let set = Arc::clone(self);
                let spawned = thread::Builder::new()
                    .name(BACKGROUND_THREAD_NAME.to_owned())
                    .spawn(move || set.run(index));
                if let Err(error) = spawned {
                    not_started.push((index, error));
                    continue;
                }
                state.fetched = Some(now);
                state.waited_until = Some(deadline_after(self.fetch_timeout));
                state.before = std::mem::take(&mut state.cards);
            }
        }
        for (index, error) in not_started {
            log::debug!(
                "The read of the registry at '{}' could not be started: {error}.",
                loggable_address(&self.all[index].url)
            );
        }
    }

    /// Whether a read of any registry was ever started.
    #[cfg(test)]
    pub(crate) fn has_started(&self) -> bool {
        lock(&self.states)
            .iter()
            .any(|state| state.fetched.is_some())
    }

    /// The card for the keys at `key_url`, from the first registry that has
    /// one in its hour. Where none has, and a read runs, the request waits for
    /// the card until `wait_end`, the end of its wait budget, and only in the
    /// first fetch timeout of the read that started last. It then gets no card,
    /// because a card never changes whether a signature is valid.
    pub(crate) fn card(&self, key_url: &str, wait_end: Instant) -> Option<Arc<AgentCard>> {
        let mut states = lock(&self.states);
        loop {
            let now = self.fetcher.now();
            let kept = states.iter().find_map(|state| {
                [&state.cards, &state.before]
                    .into_iter()
                    .filter_map(|cards| cards.get(key_url))
                    .find(|kept| in_its_hour(kept.fetched, now))
            });
            if let Some(kept) = kept {
                return Some(Arc::clone(&kept.card));
            }
            let read_end = states.iter().filter_map(|state| state.waited_until).max()?;
            let left = read_end
                .min(wait_end)
                .saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            states = match self.changed.wait_timeout(states, left) {
                Ok((guard, _)) => guard,
                Err(poisoned) => poisoned.into_inner().0,
            };
        }
    }

    /// Read a registry, and have only the cards it gave used from then on.
    fn run(&self, index: usize) {
        let read = catch_unwind(AssertUnwindSafe(|| self.read(index)));
        {
            let state = &mut lock(&self.states)[index];
            state.waited_until = None;
            state.before = HashMap::new();
        }
        self.changed.notify_all();
        if read.is_err() {
            self.fetcher
                .log_registry_failure(&self.all[index].url, "the read did not complete");
        }
    }

    /// Read a registry and the cards it lists, one after another, each within
    /// a fetch timeout of its own, so one that fails leaves the ones after it to
    /// be read. The read goes on to the end of the list, however long that
    /// takes, and ends early only where the element is gone or the client has
    /// not returned from a fetch. A warning then says why, unless the element is
    /// gone, and one says how many cards could not be read. An address that is
    /// listed again is fetched once and counts once.
    fn read(&self, index: usize) {
        let registry = &self.all[index];
        let url = &registry.url;
        if let Some(reason) = self.why_the_read_ends(registry) {
            self.fetcher.log_registry_failure(url, reason);
            return;
        }
        let mut listed = self.fetch(
            registry,
            url,
            Fetcher::fetch_registry,
            |fetcher, failure| {
                fetcher.log_registry_failure(url, &failure.reason);
            },
        );
        lock(&self.states)[index].fetched = Some(self.fetcher.now());
        let mut seen = HashSet::new();
        listed.retain(|card_url| seen.insert(card_url.clone()));
        let mut unread = listed.len();
        let mut ended = None;
        for card_url in &listed {
            ended = self.why_the_read_ends(registry);
            if ended.is_some() {
                break;
            }
            let card = self.fetch(
                registry,
                card_url,
                Fetcher::fetch_card,
                |fetcher, failure| {
                    fetcher.log_card_failure(card_url, &failure);
                },
            );
            let Some(card) = card else {
                continue;
            };
            unread -= 1;
            self.add(index, card);
        }
        // The registry itself, or its last card, may be the fetch that the
        // client does not return from.
        ended = ended.or_else(|| self.why_the_read_ends(registry));
        if let Some(reason) = ended.filter(|_| !self.fetcher.is_stopping()) {
            log::warn!(
                "The read of the registry at '{}' ended early because {reason}.",
                loggable_address(url)
            );
        }
        if unread > 0 {
            log::log!(
                self.fetcher.registry_level(),
                "{unread} of the {} agent cards in the registry at '{}' could not be read.",
                listed.len(),
                loggable_address(url)
            );
        }
    }

    /// Why nothing more is fetched, or `None` where the read goes on.
    fn why_the_read_ends(&self, registry: &Registry) -> Option<&'static str> {
        if self.stopping.load(Ordering::SeqCst) {
            Some("the element was closed before it was read")
        } else if registry.fetching.load(Ordering::SeqCst) > 0 {
            Some("an earlier fetch was still running")
        } else {
            None
        }
    }

    /// Fetch `url` with `work` on a thread of its own, within one fetch
    /// timeout. Gives what `work` gives where it fails too, once `failed` has
    /// logged a fetch that could not start or that panicked. Where the client
    /// has not returned a second after the time limit, the fetch keeps the
    /// registry's one place.
    fn fetch<T: Clone + Default + Send + 'static>(
        &self,
        registry: &Registry,
        url: &str,
        work: fn(&Fetcher, &str, Instant) -> T,
        failed: impl FnOnce(&Fetcher, HttpFailure),
    ) -> T {
        let Some(place) = Place::claim(&registry.fetching, 1) else {
            return T::default();
        };
        let pending = Arc::new(Pending::<Option<T>>::default());
        let target = Arc::clone(&pending);
        let fetcher = Arc::clone(&self.fetcher);
        let address = url.to_owned();
        let deadline = deadline_after(self.fetch_timeout);
        let spawned = thread::Builder::new()
            .name(BACKGROUND_THREAD_NAME.to_owned())
            .spawn(move || {
                let found = catch_unwind(AssertUnwindSafe(|| work(&fetcher, &address, deadline)));
                // Given back first, so the next fetch finds it.
                drop(place);
                target.complete(found.ok());
            });
        let limit = self.fetch_timeout.saturating_add(CLIENT_GRACE);
        let failure = match spawned.map(|_| pending.wait(limit)) {
            Ok(Some(Some(found))) => return found,
            // The read says that the fetch is still running.
            Ok(None) => return T::default(),
            Ok(Some(None)) => "the fetch did not complete".into(),
            Err(error) => {
                HttpFailure::not_started(format!("the fetch could not be started: {error}"))
            }
        };
        failed(&self.fetcher, failure);
        T::default()
    }

    /// Have the card used, whose fetch ended now. Where the registry lists
    /// another before it for the same keys, that one stands.
    fn add(&self, index: usize, card: AgentCard) {
        let Some(key_url) = card.jwks_uri.clone().filter(|uri| !uri.is_empty()) else {
            return;
        };
        let first = {
            let mut states = lock(&self.states);
            let cards = &mut states[index].cards;
            let first = cards.get(&key_url).map(|kept| Arc::clone(&kept.card));
            if first.is_none() {
                let kept = KeptCard {
                    card: Arc::new(card.clone()),
                    fetched: self.fetcher.now(),
                };
                cards.insert(key_url, kept);
            }
            first
        };
        match first {
            None => self.changed.notify_all(),
            Some(first) => log::debug!(
                "The agent card at '{}' is ignored, because the agent card at '{}' names the \
                 same keys and was read first.",
                loggable_address(&card.client_id),
                loggable_address(&first.client_id)
            ),
        }
    }
}

/// Whether less than an hour has passed at `now` since `time`.
fn in_its_hour(time: Instant, now: Instant) -> bool {
    now.saturating_duration_since(time) < REGISTRY_LIFETIME
}

#[cfg(test)]
#[path = "registries_tests.rs"]
mod tests;
