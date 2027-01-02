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

//! The key directory cache.
//!
//! The cache is bounded, because a sender chooses the `Signature-Agent`
//! value and could otherwise fill memory. Requests never queue behind a
//! fetch: the first request for a directory starts one fetch on a thread of
//! its own, every request that arrives while it runs waits on that same
//! fetch for at most the wait budget, and a request whose budget runs out
//! reports Timeout whilst the fetch carries on for the next request.
//!
//! Once it is full, the cache drops an address that has given no keys before
//! one that has, while those are over a tenth of its size, and then goes by the
//! address used least recently, as `SiteQueue` describes. It ages entries
//! itself, so a stale directory keeps answering whilst a fresh copy is
//! fetched. A failed fetch is remembered for the shorter negative lifetime, and
//! keys already held answer for at most one further lifetime whilst refreshes
//! keep failing, because taking a directory offline is how an agent withdraws a
//! stolen key. An entry's age is measured on a clock that setting the
//! system's time doesn't move.
//!
//! `FetchPlaces` says how many fetches run at once and start in a second. The
//! built-in client looks a host name up on another thread, which
//! `MAXIMUM_LOOKUPS_RUNNING` bounds.

use std::collections::HashMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Mutex, Weak};
use std::thread;
use std::time::{Duration, Instant};

use chrono::TimeDelta;
use fiftyone_pipeline_core::FlowData;

use crate::fetcher::{document_key, loggable, DirectoryEntry, Fetcher, PLACE_TAKEN};
use crate::pending::{lock, Ended, Pending};
use crate::request_text::RequestText;
use crate::signature_agent::SignatureAgentEntry;
use crate::sites::{site_of, FetchLimits, FetchPlaces, SiteQueue};

/// A fetch of one key directory that requests can wait on.
type PendingEntry = Pending<Arc<DirectoryEntry>>;

/// The name the fetch threads carry, so they can be told apart in a
/// debugger or a thread list.
const FETCH_THREAD_NAME: &str = "fiftyone-agent-signature-fetch";

/// The answer to a lookup.
pub(crate) enum Lookup {
    /// The directory, or the reason it could not be had.
    Resolved(Arc<DirectoryEntry>),
    /// The fetch had not finished when the wait budget ran out.
    Pending,
}

/// The periods the cache works to.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CacheTimes {
    pub(crate) lifetime: TimeDelta,
    pub(crate) negative_lifetime: TimeDelta,
    pub(crate) fetch_timeout: Duration,
}

/// The key directories, keyed on the member type and the key address.
pub(crate) struct DirectoryCache {
    shared: Arc<Shared>,
    fetcher: Arc<Fetcher>,
    times: CacheTimes,
}

/// What every slot and every fetch of one cache use. The two locks are never
/// held together.
struct Shared {
    slots: Mutex<Slots>,
    places: Mutex<FetchPlaces<Running>>,
}

/// What ends a fetch and settles it.
struct Running {
    loader: Arc<Loader>,
    ended: Arc<Ended>,
    pending: Arc<PendingEntry>,
}

impl Shared {
    /// Take a place for `fetch`, whose address is at `site`, ending another
    /// where that is needed. Gives `None` where the fetch may not start.
    fn take_place(
        self: &Arc<Self>,
        site: &Arc<str>,
        fetch: Running,
        now: Instant,
    ) -> Option<FetchPlace> {
        let (id, taken_from) = lock(&self.places).take(site, fetch, now)?;
        let place = FetchPlace {
            shared: Arc::clone(self),
            id,
        };
        if let Some(running) = taken_from {
            running.ended.end();
            let entry = DirectoryEntry::failed(None, PLACE_TAKEN);
            self.settle(&running.loader, &running.pending, entry);
        }
        Some(place)
    }

    /// Complete `pending` with `entry` and note what the slot of `loader` holds
    /// now, unless the fetch has been settled already.
    fn settle(&self, loader: &Loader, pending: &PendingEntry, entry: DirectoryEntry) {
        let kind = match entry.is_success() {
            true => Kind::WithKeys,
            false => Kind::WithoutKeys,
        };
        // Under the lock, so that a fetch started after this one is noted after
        // it too.
        let mut slots = lock(&self.slots);
        if pending.complete(Arc::new(entry)) {
            slots.put_in(loader, kind);
        }
    }
}

/// The place of one fetch, given back when it is dropped, which is when its
/// thread ends or could not be started.
struct FetchPlace {
    shared: Arc<Shared>,
    id: u64,
}

impl Drop for FetchPlace {
    fn drop(&mut self) {
        lock(&self.shared.places).give_back(self.id);
    }
}

/// The part of the cache that addresses without keys keep while the others are
/// dropped.
const WITHOUT_KEYS_PART: usize = 10;

/// Which queue of [`Slots`] a slot is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// It has given no keys.
    WithoutKeys,
    /// It has given none, and its fetch is running.
    Fetching,
    /// It has given keys.
    WithKeys,
}

/// A slot and where it is in the order they are dropped in.
struct Held {
    slot: Arc<Slot>,
    kind: Kind,
    used: u64,
}

/// The slots, and the order they are dropped in.
struct Slots {
    size: usize,
    by_key: HashMap<Arc<str>, Held>,
    /// One for each [`Kind`].
    queues: [SiteQueue; 3],
    /// How many times a slot has been used or moved.
    uses: u64,
}

impl Slots {
    fn new(size: usize) -> Self {
        let without_keys = size / WITHOUT_KEYS_PART / 2;
        Slots {
            size,
            by_key: HashMap::new(),
            queues: [without_keys, without_keys, size / 2]
                .map(|share| SiteQueue::new(share.max(1))),
            uses: 0,
        }
    }

    /// The slot with `key`, or the one `make` gives where there is none.
    fn get_or_add(&mut self, key: &str, make: impl FnOnce(Arc<str>) -> Slot) -> Arc<Slot> {
        if let Some(held) = self.by_key.get(key) {
            let slot = Arc::clone(&held.slot);
            let kind = held.kind;
            self.put_in(&slot.loader, kind);
            return slot;
        }
        let key: Arc<str> = key.into();
        let slot = Arc::new(make(Arc::clone(&key)));
        self.uses += 1;
        self.queues[Kind::WithoutKeys as usize].add(self.uses, &key, &slot.loader.site);
        let held = Held {
            slot: Arc::clone(&slot),
            kind: Kind::WithoutKeys,
            used: self.uses,
        };
        self.by_key.insert(Arc::clone(&key), held);
        while self.by_key.len() > self.size {
            let dropped = self.to_drop(&key);
            if let Some(held) = self.by_key.remove(&dropped) {
                self.queues[held.kind as usize].remove(held.used, &held.slot.loader.site);
            }
        }
        slot
    }

    /// The key to drop, which is the one just added only where it is the only
    /// one.
    fn to_drop(&self, added: &Arc<str>) -> Arc<str> {
        let [without_keys, fetching, with_keys] = &self.queues;
        let known = with_keys.first();
        let few = without_keys.len() + fetching.len() <= (self.size / WITHOUT_KEYS_PART).max(1);
        known
            .filter(|_| few)
            .or_else(|| {
                [without_keys.first(), fetching.first(), known]
                    .into_iter()
                    .flatten()
                    .find(|key| *key != added)
            })
            .unwrap_or(added)
            .clone()
    }

    /// Put the slot of `loader` last in the queue it now belongs in, unless it
    /// was dropped. One that has given keys stays with those.
    fn put_in(&mut self, loader: &Loader, kind: Kind) {
        let Some(held) = self.by_key.get_mut(&loader.key) else {
            return;
        };
        if !std::ptr::eq(&*held.slot.loader, loader) {
            return;
        }
        self.queues[held.kind as usize].remove(held.used, &loader.site);
        self.uses += 1;
        held.used = self.uses;
        if held.kind != Kind::WithKeys {
            held.kind = kind;
        }
        self.queues[held.kind as usize].add(self.uses, &loader.key, &loader.site);
    }
}

impl DirectoryCache {
    pub(crate) fn new(
        fetcher: Arc<Fetcher>,
        size: usize,
        times: CacheTimes,
        limits: FetchLimits,
    ) -> Self {
        DirectoryCache {
            shared: Arc::new(Shared {
                slots: Mutex::new(Slots::new(size.max(1))),
                places: Mutex::new(FetchPlaces::new(limits, fetcher.now())),
            }),
            fetcher,
            times,
        }
    }

    /// Find the directory for an agent, waiting for a fetch until
    /// `wait_end`, the end of the request's wait budget. `data` is the
    /// request's flow data, whose pipeline gives the text of a log entry.
    pub(crate) fn lookup(
        &self,
        agent: &SignatureAgentEntry,
        wait_end: Instant,
        data: &FlowData,
    ) -> Lookup {
        if let Some(inline) = &agent.inline_directory {
            // The agent carried the directory in the header itself, so there
            // is nothing to fetch and nothing to cache.
            let fetcher = self.fetcher.for_request(RequestText::new(data));
            return Lookup::Resolved(Arc::new(fetcher.read_inline(&agent.value, inline)));
        }
        let url = agent.key_url.as_deref().unwrap_or_default();
        let slot = self.slot(url, &agent.agent_type);
        match slot.resolve(&self.times, wait_end, data) {
            Some(entry) => Lookup::Resolved(entry),
            None => Lookup::Pending,
        }
    }

    /// The slot for an address. The key carries the member type as well as
    /// the address, because what a fetch does with the address depends on
    /// the type and the sender writes both, so a request naming another
    /// agent's address under the wrong type must not cache a failure that
    /// answers the real agent.
    fn slot(&self, url: &str, agent_type: &str) -> Arc<Slot> {
        let key = document_key(url, agent_type);
        lock(&self.shared.slots).get_or_add(&key, |key| Slot {
            loader: Arc::new(Loader {
                fetcher: Arc::clone(&self.fetcher),
                key,
                site: site_of(url),
                url: url.to_owned(),
                agent_type: agent_type.to_owned(),
                fetch_timeout: self.times.fetch_timeout,
                shared: Arc::downgrade(&self.shared),
            }),
            state: Mutex::new(SlotState::default()),
        })
    }
}

/// Fetches one directory on a thread of its own.
struct Loader {
    fetcher: Arc<Fetcher>,
    /// The key of its slot.
    key: Arc<str>,
    site: Arc<str>,
    url: String,
    agent_type: String,
    fetch_timeout: Duration,
    /// Weak because the cache holds the slots.
    shared: Weak<Shared>,
}

impl Loader {
    /// Start the fetch that completes `pending`. A fetch that cannot start,
    /// because too many have started or no thread can be had, completes it
    /// with a failure that has no date, so the entry counts as old at once and
    /// the next request tries again. `data` is the flow data of the request
    /// that starts it, which the log entries are about.
    fn start(self: &Arc<Self>, pending: &Arc<PendingEntry>, data: &FlowData) {
        // Worked out only where an entry is written.
        let logged_url = || loggable(&data.error_log_text(&self.url));
        let ended = Arc::new(Ended::new());
        let running = Running {
            loader: Arc::clone(self),
            ended: Arc::clone(&ended),
            pending: Arc::clone(pending),
        };
        let now = self.fetcher.now();
        let shared = self.shared.upgrade();
        let place = shared.and_then(|shared| shared.take_place(&self.site, running, now));
        let Some(place) = place else {
            // Completed before it is logged, so a logger that panics does not
            // leave it pending.
            pending.complete(Arc::new(DirectoryEntry::failed(
                None,
                "too many fetches have started",
            )));
            log::debug!(
                "The key directory at '{}' was not fetched because too many fetches \
                 have started.",
                logged_url()
            );
            return;
        };
        let loader = Arc::clone(self);
        let target = Arc::clone(pending);
        let request = RequestText::new(data);
        {
            // Unless it has been settled already.
            let mut slots = lock(&place.shared.slots);
            if pending.get().is_none() {
                slots.put_in(self, Kind::Fetching);
            }
        }
        let spawned = thread::Builder::new()
            .name(FETCH_THREAD_NAME.to_owned())
            .spawn(move || {
                let entry = loader.load(request, ended);
                place.shared.settle(&loader, &target, entry);
                drop(place);
            });
        if let Err(error) = spawned {
            if let Some(shared) = self.shared.upgrade() {
                lock(&shared.slots).put_in(self, Kind::WithoutKeys);
            }
            pending.complete(Arc::new(DirectoryEntry::failed(
                None,
                format!("the fetch could not be started: {error}"),
            )));
            log::debug!(
                "The key directory at '{}' was not fetched because the fetch could not be \
                 started: {error}.",
                logged_url()
            );
        }
    }

    /// Fetch the directory. Anything at all that goes wrong becomes an entry
    /// saying the directory could not be had, which reads as Unverified
    /// rather than as evidence against the agent.
    fn load(&self, request: RequestText, ended: Arc<Ended>) -> DirectoryEntry {
        let fetcher = self.fetcher.for_request(request).ended_by(ended);
        let started = Instant::now();
        let deadline = started.checked_add(self.fetch_timeout).unwrap_or(started);
        catch_unwind(AssertUnwindSafe(|| {
            fetcher.fetch(&self.url, &self.agent_type, deadline)
        }))
        .unwrap_or_else(|_| {
            let reason = "the fetch did not complete";
            // The logger may be what panicked, and may again for this line.
            catch_unwind(AssertUnwindSafe(|| {
                fetcher.failed(&self.url, &self.agent_type, reason)
            }))
            .unwrap_or_else(|_| DirectoryEntry::failed(Some(self.fetcher.now()), reason))
        })
    }
}

/// What the cache holds for one address.
struct Slot {
    loader: Arc<Loader>,
    state: Mutex<SlotState>,
}

#[derive(Default)]
struct SlotState {
    /// The latest fetch, finished or not, absent until the first request.
    current: Option<Arc<PendingEntry>>,
    /// The last fetch that read the directory, which answers whilst a
    /// refresh runs or keeps failing.
    last_success: Option<Arc<DirectoryEntry>>,
}

impl Slot {
    /// The directory to answer with, or `None` where the fetch had not
    /// finished by `wait_end`.
    fn resolve(
        &self,
        times: &CacheTimes,
        wait_end: Instant,
        data: &FlowData,
    ) -> Option<Arc<DirectoryEntry>> {
        let (current, started) = self.current_or_start(data);
        // A fetch this request started answers it, however soon it finished
        // and however short its answer is kept.
        if started {
            return self.wait(&current, times, wait_end);
        }
        let Some(entry) = current.get() else {
            return self.wait(&current, times, wait_end);
        };
        self.remember(&entry);
        let limit = if entry.is_success() {
            shorter(times.lifetime, entry.max_age)
        } else {
            times.negative_lifetime
        };
        if entry.is_younger_than(limit, self.loader.fetcher.now()) {
            return Some(self.answer(entry, times));
        }
        self.start_refresh(&current, data);
        // Answer from keys already held, while they are less than two
        // lifetimes old, as the fresh copy is fetched. A directory that fails
        // to resolve must not throw away a key already held, and older keys
        // wait for that copy.
        if let Some(known) = self.usable_known(times) {
            return Some(known);
        }
        let (latest, _) = self.current_or_start(data);
        self.wait(&latest, times, wait_end)
    }

    fn wait(
        &self,
        pending: &Arc<PendingEntry>,
        times: &CacheTimes,
        wait_end: Instant,
    ) -> Option<Arc<DirectoryEntry>> {
        // Keys already held answer at once, which serves every request that
        // arrives whilst a refresh of a stale directory runs.
        if let Some(known) = self.usable_known(times) {
            return Some(known);
        }
        let entry = pending.wait(wait_end.saturating_duration_since(Instant::now()))?;
        self.remember(&entry);
        Some(self.answer(entry, times))
    }

    fn answer(&self, entry: Arc<DirectoryEntry>, times: &CacheTimes) -> Arc<DirectoryEntry> {
        if entry.is_success() {
            return entry;
        }
        self.usable_known(times).unwrap_or(entry)
    }

    /// The keys last read, where they are less than two lifetimes old.
    fn usable_known(&self, times: &CacheTimes) -> Option<Arc<DirectoryEntry>> {
        let known = lock(&self.state).last_success.clone()?;
        let limit = times.lifetime.checked_add(&times.lifetime)?;
        known
            .is_younger_than(limit, self.loader.fetcher.now())
            .then_some(known)
    }

    fn remember(&self, entry: &Arc<DirectoryEntry>) {
        if entry.is_success() {
            lock(&self.state).last_success = Some(Arc::clone(entry));
        }
    }

    /// The current fetch, starting the first one where there is none, and
    /// whether this call started it. The thread is started after the lock is
    /// let go.
    fn current_or_start(&self, data: &FlowData) -> (Arc<PendingEntry>, bool) {
        let (pending, start) = {
            let mut state = lock(&self.state);
            match &state.current {
                Some(current) => (Arc::clone(current), false),
                None => {
                    let pending = Arc::new(PendingEntry::default());
                    state.current = Some(Arc::clone(&pending));
                    (pending, true)
                }
            }
        };
        if start {
            self.loader.start(&pending, data);
        }
        (pending, start)
    }

    /// Start a fresh fetch in place of `observed`, unless another request
    /// already has.
    fn start_refresh(&self, observed: &Arc<PendingEntry>, data: &FlowData) {
        let fresh = {
            let mut state = lock(&self.state);
            match &state.current {
                Some(current) if Arc::ptr_eq(current, observed) => {
                    let pending = Arc::new(PendingEntry::default());
                    state.current = Some(Arc::clone(&pending));
                    Some(pending)
                }
                _ => None,
            }
        };
        if let Some(pending) = fresh {
            self.loader.start(&pending, data);
        }
    }
}

/// The shorter of the configured lifetime and the response's `max-age`.
fn shorter(lifetime: TimeDelta, max_age: Option<TimeDelta>) -> TimeDelta {
    match max_age {
        Some(max_age) if max_age < lifetime => max_age,
        _ => lifetime,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::constants::AGENT_TYPE_JWKS_URI;
    use crate::http::{HttpClient, HttpRequest, HttpResponse};

    /// A client that is never asked for anything.
    struct Unused;

    impl HttpClient for Unused {
        fn get(&self, _: &HttpRequest<'_>) -> Result<HttpResponse, String> {
            Err("not used".to_owned())
        }
    }

    /// A directory that has given keys is kept while addresses that have given
    /// none come and go, and so is one whose fetch is running.
    #[test]
    fn addresses_without_keys_are_dropped_first() {
        for size in [10, 20] {
            addresses_without_keys_are_dropped_first_of(size);
        }
    }

    fn addresses_without_keys_are_dropped_first_of(size: usize) {
        let times = CacheTimes {
            lifetime: TimeDelta::hours(1),
            negative_lifetime: TimeDelta::hours(1),
            fetch_timeout: Duration::from_secs(1),
        };
        let limits = FetchLimits {
            running: 1,
            per_second: 1,
        };
        let fetcher = Arc::new(Fetcher::new(Arc::new(Unused), 1024));
        let cache = DirectoryCache::new(fetcher, size, times, limits);
        let slot = |name: &str| cache.slot(&format!("https://{name}.test/k"), AGENT_TYPE_JWKS_URI);
        let put_in = |slot: &Slot, kind| lock(&cache.shared.slots).put_in(&slot.loader, kind);
        let (good, running, gone) = (slot("good"), slot("running"), slot("gone"));
        put_in(&good, Kind::WithKeys);
        put_in(&running, Kind::Fetching);
        for index in 0..100 {
            let name = format!("z{index}");
            let added = slot(&name);
            assert!(Arc::ptr_eq(&added, &slot(&name)), "{size}, {name}");
        }
        assert!(Arc::ptr_eq(&good, &slot("good")));
        assert!(Arc::ptr_eq(&running, &slot("running")));
        // One that was dropped is not put back when its fetch finishes.
        put_in(&gone, Kind::WithKeys);
        let slots = lock(&cache.shared.slots);
        assert_eq!(slots.by_key.len(), size);
        assert_eq!(slots.queues.iter().map(SiteQueue::len).sum::<usize>(), size);
        assert_eq!(slots.queues[Kind::WithKeys as usize].len(), 1);
    }
}
