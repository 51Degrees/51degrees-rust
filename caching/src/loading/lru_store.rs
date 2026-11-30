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

//! A store in process memory over the sharded LRU cache.

use std::convert::Infallible;
use std::hash::Hash;
use std::marker::PhantomData;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use super::clock::{self, Clock};
use super::entry::Entry;
use super::store::{Lookup, Store};
use crate::cache::{Cache, PutCache};
use crate::config::CacheBuilder;
use crate::lru::{LruCache, Weigher};
#[cfg(not(target_family = "wasm"))]
use crate::memory_budget::MemoryBudget;

/// The bytes an entry takes beyond its value: the key, the times and the
/// cache's own bookkeeping.
fn entry_overhead<K, V>() -> usize {
    std::mem::size_of::<K>() + std::mem::size_of::<Kept<V>>() + 32
}

/// A [`Store`] in process memory, the sharded [`LruCache`] with lifetimes.
///
/// It never holds more than its [size](LruStoreBuilder::size), on any number
/// of processors. The size is split between shards, no more of them than the
/// [concurrency](LruStoreBuilder::concurrency) and no more than the integer
/// square root of the size, with capacities that add up to the size exactly.
/// When an entry's shard is full it evicts the least recently used entry in
/// that shard, so the store can evict before it holds its size in all, down
/// to one shard's capacity when every key lands in one shard. It drops an
/// entry once the `keep_for` it was written with runs out. It
/// is the store of an [`LruLoadingCache`](crate::LruLoadingCache), and stands
/// in for a platform store in tests. It never makes callers wait.
///
/// A store can also be bounded by bytes, with a fixed
/// [limit](LruStoreBuilder::max_bytes) or, on native targets, a
/// `MemoryBudget` that follows the machine's memory,
/// so that copies in memory are evicted when memory comes under pressure.
/// Below a store on disk, an evicted entry is read back from there rather
/// than loaded from the source.
pub struct LruStore<K, V>
where
    K: Hash + Eq + Send + Sync,
    V: Clone + Send + Sync,
{
    cache: LruCache<K, Kept<V>>,
    clock: Arc<dyn Clock>,
    /// The fixed limit on bytes, which a budget never exceeds.
    #[cfg(not(target_family = "wasm"))]
    max_bytes: Option<usize>,
    #[cfg(not(target_family = "wasm"))]
    budget: Option<MemoryBudget>,
}

/// An entry and the time the store drops it.
#[derive(Clone)]
struct Kept<V> {
    entry: Entry<V>,
    until: Option<SystemTime>,
}

impl<K, V> LruStore<K, V>
where
    K: Hash + Eq + Clone + Send + Sync,
    V: Clone + Send + Sync,
{
    /// Starts building a store, with the [`CacheBuilder`] defaults.
    pub fn builder() -> LruStoreBuilder<K, V> {
        LruStoreBuilder {
            cache: CacheBuilder::new(),
            clock: None,
            weigher: None,
            max_bytes: None,
            #[cfg(not(target_family = "wasm"))]
            budget: None,
            types: PhantomData,
        }
    }

    /// The number of entries held, including any past their time that have
    /// not been read since.
    pub fn len(&self) -> usize {
        self.cache.len()
    }

    /// True when no entries are held.
    pub fn is_empty(&self) -> bool {
        self.cache.is_empty()
    }

    /// The most entries the store holds, the [size](LruStoreBuilder::size).
    pub fn capacity(&self) -> usize {
        self.cache.capacity()
    }

    /// The bytes the entries take, or zero for a store not bounded by bytes.
    pub fn bytes(&self) -> usize {
        self.cache.bytes()
    }

    /// The most bytes the store now holds, or `None` for a store not bounded
    /// by bytes.
    pub fn max_bytes(&self) -> Option<usize> {
        self.cache.max_bytes()
    }

    /// Reads the memory budget again when its period has passed, and evicts
    /// entries when it has fallen.
    #[cfg(not(target_family = "wasm"))]
    fn follow_budget(&self) {
        let Some(budget) = &self.budget else {
            return;
        };
        if let Some(bytes) = budget.bytes_if_due(self.cache.bytes()) {
            self.cache
                .set_max_bytes(self.max_bytes.map_or(bytes, |most| most.min(bytes)));
        }
    }
}

impl<K, V> Store<K, V> for LruStore<K, V>
where
    K: Hash + Eq + Clone + Send + Sync,
    V: Clone + Send + Sync,
{
    type Reservation = Infallible;

    async fn get(&self, key: &K) -> Lookup<V, Infallible> {
        // Reading marks the entry most recently used. The clock is read
        // only for an entry with a time to be dropped at.
        match self.cache.get(key) {
            Some(kept) if kept.until.is_none_or(|until| self.clock.now() < until) => {
                Lookup::Hit(kept.entry)
            }
            Some(_) => {
                self.cache.remove(key);
                Lookup::Miss
            }
            None => Lookup::Miss,
        }
    }

    async fn try_get(&self, key: &K) -> Option<Entry<V>> {
        // The cache checks the entry is still fresh, so the time it would
        // be dropped at is left to `get`, and the clock is not read here.
        self.cache.get(key).map(|kept| kept.entry)
    }

    async fn put(&self, key: &K, entry: &Entry<V>, keep_for: Option<Duration>) {
        let now = self.clock.now();
        let kept = Kept {
            entry: entry.clone(),
            until: keep_for.and_then(|keep_for| now.checked_add(keep_for)),
        };
        self.cache.put(key.clone(), kept);
        #[cfg(not(target_family = "wasm"))]
        self.follow_budget();
    }

    async fn remove(&self, key: &K) {
        self.cache.remove(key);
    }
}

/// Builds an [`LruStore`].
pub struct LruStoreBuilder<K, V> {
    cache: CacheBuilder,
    clock: Option<Arc<dyn Clock>>,
    weigher: Option<Weigher<K, Kept<V>>>,
    max_bytes: Option<usize>,
    #[cfg(not(target_family = "wasm"))]
    budget: Option<MemoryBudget>,
    types: PhantomData<fn(K) -> V>,
}

impl<K, V> LruStoreBuilder<K, V>
where
    K: Hash + Eq + Clone + Send + Sync,
    V: Clone + Send + Sync,
{
    /// The most entries the store holds, on any number of processors.
    /// Defaults to [`DEFAULT_SIZE`](crate::DEFAULT_SIZE), and a size of zero
    /// is taken as one. The shards' capacities add up to it exactly. A full
    /// shard evicts its own least recently used entry, so the store can
    /// evict before it holds the size in all.
    pub fn size(mut self, size: usize) -> Self {
        self.cache = self.cache.size(size);
        self
    }

    /// The most shards the entries are split into, each with its own lock.
    /// Defaults to the number of processors. There are never more shards than
    /// the integer square root of the size, so each holds at least that many
    /// entries and a key just used is not evicted as soon as another key
    /// lands in its shard. 16 entries on 128 processors make 4 shards of 4.
    pub fn concurrency(mut self, concurrency: usize) -> Self {
        self.cache = self.cache.concurrency(concurrency);
        self
    }

    /// The clock that decides when entries are dropped. Defaults to the
    /// system clock, which `wasm32-unknown-unknown` does not have.
    pub fn clock(mut self, clock: Arc<dyn Clock>) -> Self {
        self.clock = Some(clock);
        self
    }

    /// Builds the store.
    ///
    /// # Panics
    ///
    /// On `wasm32-unknown-unknown` when no [clock](Self::clock) was given.
    pub fn build(self) -> LruStore<K, V> {
        let mut cache = self.cache.build();
        if let Some(weigher) = self.weigher {
            cache = cache.with_weigher(weigher);
        }
        let most = self.max_bytes;
        #[cfg(not(target_family = "wasm"))]
        let most = match &self.budget {
            Some(budget) => {
                let bytes = budget.bytes_for(0);
                Some(most.map_or(bytes, |most| most.min(bytes)))
            }
            None => most,
        };
        if let Some(most) = most {
            cache.set_max_bytes(most);
        }
        LruStore {
            cache,
            clock: clock::given_or_system(self.clock),
            #[cfg(not(target_family = "wasm"))]
            max_bytes: self.max_bytes,
            #[cfg(not(target_family = "wasm"))]
            budget: self.budget,
        }
    }
}

impl<K, V> LruStoreBuilder<K, V>
where
    K: Hash + Eq + Clone + Send + Sync + 'static,
    V: Clone + Send + Sync + 'static,
{
    /// How many bytes a value takes, for a store bounded by bytes. The store
    /// adds what each entry takes beyond its value. Without it, a store
    /// bounded by bytes counts only that, which suits values of one fixed
    /// size.
    ///
    /// ```
    /// use fiftyone_caching::LruStore;
    ///
    /// let store = LruStore::<String, Vec<u8>>::builder()
    ///     .weigh(|value: &Vec<u8>| value.len())
    ///     .max_bytes(64 * 1024 * 1024)
    ///     .build();
    /// assert!(store.max_bytes().is_some());
    /// ```
    pub fn weigh(mut self, weigh: impl Fn(&V) -> usize + Send + Sync + 'static) -> Self {
        let overhead = entry_overhead::<K, V>();
        self.weigher = Some(Arc::new(move |_: &K, kept: &Kept<V>| {
            weigh(&kept.entry.value).saturating_add(overhead)
        }));
        self
    }

    /// The most bytes the entries take. Once over it, the least recently
    /// used entries are evicted.
    pub fn max_bytes(mut self, max_bytes: usize) -> Self {
        self.max_bytes = Some(max_bytes);
        self.counting_bytes()
    }

    /// Bounds the entries by a budget that follows the machine's memory, so
    /// the store evicts entries when memory comes under pressure. A
    /// [`max_bytes`](Self::max_bytes) given too is never exceeded. Native
    /// targets only.
    #[cfg(not(target_family = "wasm"))]
    pub fn memory_budget(mut self, budget: MemoryBudget) -> Self {
        self.budget = Some(budget);
        self.counting_bytes()
    }

    /// Counts what each entry takes beyond its value when no
    /// [weigher](Self::weigh) was given.
    fn counting_bytes(mut self) -> Self {
        if self.weigher.is_none() {
            let overhead = entry_overhead::<K, V>();
            self.weigher = Some(Arc::new(move |_: &K, _: &Kept<V>| overhead));
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The result of a future the store gives, which never waits.
    fn now_or_never<T>(future: impl std::future::Future<Output = T>) -> T {
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        match std::pin::pin!(future).poll(&mut context) {
            std::task::Poll::Ready(value) => value,
            std::task::Poll::Pending => panic!("the store waited"),
        }
    }

    /// A clock that stays at one time, since `wasm32-unknown-unknown` has
    /// no system clock.
    struct Stopped;

    impl Clock for Stopped {
        fn now(&self) -> SystemTime {
            SystemTime::UNIX_EPOCH
        }
    }

    fn store(size: usize) -> LruStoreBuilder<u64, u64> {
        LruStore::builder().size(size).clock(Arc::new(Stopped))
    }

    fn entry(value: u64) -> Entry<u64> {
        Entry {
            value,
            written: SystemTime::UNIX_EPOCH,
            expires: None,
            renewed: SystemTime::UNIX_EPOCH,
        }
    }

    /// The size is the most entries held whatever the shards asked for,
    /// including one per processor on a machine with many.
    #[test]
    fn the_store_never_holds_more_than_its_size() {
        for size in [1, 2, 3, 16, 100, 10_000] {
            for concurrency in [1, 4, 128] {
                let store = store(size).concurrency(concurrency).build();
                assert_eq!(store.capacity(), size, "size {size} on {concurrency}");
                for key in 0..size as u64 * 3 {
                    now_or_never(store.put(&key, &entry(key), None));
                    assert!(
                        store.len() <= size,
                        "{} held by size {size} on {concurrency}",
                        store.len()
                    );
                }
            }
        }
    }

    #[test]
    fn the_size_holds_on_the_default_concurrency() {
        let store = store(16).build();
        assert_eq!(store.capacity(), 16);
        for key in 0..1_000 {
            now_or_never(store.put(&key, &entry(key), None));
        }
        assert!(store.len() <= 16, "{}", store.len());
    }
}
