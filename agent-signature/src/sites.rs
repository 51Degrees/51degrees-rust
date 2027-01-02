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

//! The places that key directory fetches take while they run, shared between
//! the sites their addresses are at, and the order the cache drops its
//! directories in.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;
use std::time::{Duration, Instant};

use url::{Host, Url};

/// How long a fetch runs before one from any site may take its place.
pub(crate) const FAIR_FETCH_TIME: Duration = Duration::from_millis(250);

/// The site of every host that is written as an IP address.
const ADDRESS_SITE: &str = "address";

/// What comes before a country's ending where names are registered.
const SECOND_LABELS: [&str; 18] = [
    "ac", "co", "com", "edu", "go", "gob", "gouv", "gov", "ltd", "me", "mil", "ne", "net", "nom",
    "or", "org", "plc", "sch",
];

/// The site that an address belongs to, which is the end of its host name.
/// That is the last two labels, or the last three where it ends as `co.uk`
/// does. It goes by the shape of the name.
pub(crate) fn site_of(url: &str) -> Arc<str> {
    let parsed = Url::parse(url).ok();
    let name = match parsed.as_ref().and_then(Url::host) {
        Some(Host::Domain(name)) => name.strip_suffix('.').unwrap_or(name),
        Some(_) => ADDRESS_SITE,
        None => "",
    };
    let labels: Vec<&str> = name.split('.').collect();
    let count = labels.len();
    let keep = match labels[..] {
        [_, .., second, last] if last.len() == 2 && SECOND_LABELS.contains(&second) => 3,
        _ => 2,
    };
    labels[count.saturating_sub(keep)..].join(".").into()
}

/// How many fetches run at once, and how many start in a second.
#[derive(Debug, Clone, Copy)]
pub(crate) struct FetchLimits {
    pub(crate) running: usize,
    pub(crate) per_second: usize,
}

/// The place of one fetch while it runs, with what ends that fetch.
struct Taken<T> {
    id: u64,
    site: Arc<str>,
    since: Instant,
    fetch: T,
}

/// The places that key directory fetches take while they run.
///
/// Once every place is taken, a new fetch takes the place of one that is
/// running, which is ended. Where another site has more than its share of the
/// places, that is the oldest fetch of the site with the most. Otherwise it is
/// the oldest fetch of all, once that has had a fair time to finish.
///
/// As many fetches as there are places may start together, and after that a set
/// number start in each second. Once fewer than half of them are left, a site
/// that has had more than its share of a second's starts waits for the next
/// second.
///
/// A fetch that is ended keeps its thread until the client returns, so there
/// are never more threads than twice the number of places.
pub(crate) struct FetchPlaces<T> {
    limits: FetchLimits,
    /// How many places one site has before another site's fetch takes one.
    share: usize,
    /// How many fetches one site starts in a second before others go first, of
    /// a second's starts or of half of the places, whichever is fewer.
    starts_share: usize,
    /// The oldest first.
    taken: Vec<Taken<T>>,
    next_id: u64,
    /// The fetches whose thread has not ended.
    threads: usize,
    /// How many fetches could start at `starts_at`.
    starts: f64,
    starts_at: Instant,
    /// What each site has started since `second_at`.
    starts_by_site: HashMap<Arc<str>, usize>,
    second_at: Instant,
}

impl<T> FetchPlaces<T> {
    pub(crate) fn new(limits: FetchLimits, now: Instant) -> Self {
        FetchPlaces {
            limits,
            share: (limits.running / 8).max(4),
            starts_share: (limits.per_second.min(limits.running / 2) / 8).max(1),
            taken: Vec::new(),
            next_id: 0,
            threads: 0,
            starts: count(limits.running),
            starts_at: now,
            starts_by_site: HashMap::new(),
            second_at: now,
        }
    }

    /// Take a place for `fetch`, whose address is at `site`. Gives the number
    /// of the place and the fetch that must be ended for it, or `None` where
    /// the fetch may not start.
    pub(crate) fn take(
        &mut self,
        site: &Arc<str>,
        fetch: T,
        now: Instant,
    ) -> Option<(u64, Option<T>)> {
        if !self.may_start(site, now) || self.threads >= 2 * self.limits.running {
            return None;
        }
        let ended = if self.taken.len() < self.limits.running {
            None
        } else {
            let index = self.to_end(site, now)?;
            Some(self.taken.remove(index).fetch)
        };
        let id = self.next_id;
        self.next_id += 1;
        self.threads += 1;
        self.taken.push(Taken {
            id,
            site: Arc::clone(site),
            since: now,
            fetch,
        });
        self.starts -= 1.0;
        *self.starts_by_site.entry(Arc::clone(site)).or_default() += 1;
        Some((id, ended))
    }

    /// Note that the thread of the fetch in place `id` has ended, which gives
    /// back the place unless another fetch took it.
    pub(crate) fn give_back(&mut self, id: u64) {
        self.threads -= 1;
        self.taken.retain(|taken| taken.id != id);
    }

    /// Whether a fetch of `site` may start by how many already have.
    fn may_start(&mut self, site: &Arc<str>, now: Instant) -> bool {
        let most = count(self.limits.running);
        let since = now.saturating_duration_since(self.starts_at);
        self.starts = (self.starts + since.as_secs_f64() * count(self.limits.per_second)).min(most);
        self.starts_at = now;
        if now.saturating_duration_since(self.second_at) >= Duration::from_secs(1) {
            self.second_at = now;
            self.starts_by_site.clear();
        }
        let of_site = self.starts_by_site.get(site).copied().unwrap_or_default();
        self.starts >= 1.0 && (self.starts >= most / 2.0 || of_site < self.starts_share)
    }

    /// The index of the fetch whose place one of `site` takes, or `None` where
    /// it can take none.
    fn to_end(&self, site: &Arc<str>, now: Instant) -> Option<usize> {
        let mut counts: HashMap<&Arc<str>, usize> = HashMap::new();
        for taken in &self.taken {
            *counts.entry(&taken.site).or_default() += 1;
        }
        let (largest, most) = counts.into_iter().max_by_key(|(_, count)| *count)?;
        // A site's own fetches don't end each other before their fair time.
        if most > self.share && largest != site {
            return self.taken.iter().position(|taken| taken.site == *largest);
        }
        let oldest = self.taken.first()?;
        (now.saturating_duration_since(oldest.since) >= FAIR_FETCH_TIME).then_some(0)
    }
}

/// A number of fetches as the count of starts holds it.
fn count(fetches: usize) -> f64 {
    f64::from(u32::try_from(fetches).unwrap_or(u32::MAX))
}

/// The keys of one kind in the cache, for it to choose the next one to drop.
/// That is the one used least recently, of the site with the most where a site
/// has more than its share.
#[derive(Default)]
pub(crate) struct SiteQueue {
    share: usize,
    /// Every key by when it was used, which is a number that only goes up.
    all: BTreeMap<u64, Arc<str>>,
    /// The same for each site.
    sites: HashMap<Arc<str>, BTreeMap<u64, Arc<str>>>,
    /// The number of keys of each site.
    sizes: BTreeSet<(usize, Arc<str>)>,
}

impl SiteQueue {
    pub(crate) fn new(share: usize) -> Self {
        SiteQueue {
            share,
            ..SiteQueue::default()
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.all.len()
    }

    /// Put `key` in the queue, used at `used`.
    pub(crate) fn add(&mut self, used: u64, key: &Arc<str>, site: &Arc<str>) {
        self.all.insert(used, Arc::clone(key));
        let of_site = self.sites.entry(Arc::clone(site)).or_default();
        of_site.insert(used, Arc::clone(key));
        let size = of_site.len();
        self.sizes.remove(&(size - 1, Arc::clone(site)));
        self.sizes.insert((size, Arc::clone(site)));
    }

    /// Take the key used at `used` out of the queue.
    pub(crate) fn remove(&mut self, used: u64, site: &Arc<str>) {
        self.all.remove(&used);
        let Some(of_site) = self.sites.get_mut(site) else {
            return;
        };
        self.sizes.remove(&(of_site.len(), Arc::clone(site)));
        of_site.remove(&used);
        if of_site.is_empty() {
            self.sites.remove(site);
        } else {
            self.sizes.insert((of_site.len(), Arc::clone(site)));
        }
    }

    /// The key to drop first, or `None` where there is none.
    pub(crate) fn first(&self) -> Option<&Arc<str>> {
        let of_largest = self
            .sizes
            .last()
            .filter(|(size, _)| *size > self.share)
            .and_then(|(_, site)| self.sites.get(site));
        of_largest.unwrap_or(&self.all).values().next()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_site_of_an_address() {
        for (address, site) in [
            ("https://a.example.com/k", "example.com"),
            ("https://A.B.Example.com.:8/k", "example.com"),
            ("https://example.com", "example.com"),
            ("https://a.example.co.uk", "example.co.uk"),
            ("https://a.example.com.au", "example.com.au"),
            ("https://co.uk", "co.uk"),
            ("https://a.abc.de", "abc.de"),
            ("https://a.t.co", "t.co"),
            ("https://localhost/k", "localhost"),
            ("https://192.0.2.1/k", ADDRESS_SITE),
            ("https://[2001:db8::1]/k", ADDRESS_SITE),
            ("https://127.1/k", ADDRESS_SITE),
            ("https:", ""),
            ("%", ""),
        ] {
            assert_eq!(&*site_of(address), site, "{address}");
        }
    }

    /// Places for `running` fetches, of which so many may start in a second
    /// that only the places matter once the time moves.
    fn places(running: usize) -> (FetchPlaces<usize>, Instant) {
        let now = Instant::now();
        let limits = FetchLimits {
            running,
            per_second: 1_000_000_000,
        };
        (FetchPlaces::new(limits, now), now)
    }

    fn site(name: impl ToString) -> Arc<str> {
        name.to_string().into()
    }

    const MOMENT: Duration = Duration::from_micros(1);

    #[test]
    fn a_fetch_takes_the_oldest_place_after_its_fair_time() {
        let (mut places, now) = places(64);
        for index in 0..64 {
            assert_eq!(
                places.take(&site(index), index, now),
                Some((index as u64, None))
            );
        }
        let new = site("new");
        assert_eq!(places.take(&new, 64, now + FAIR_FETCH_TIME - MOMENT), None);
        assert_eq!(
            places.take(&new, 64, now + FAIR_FETCH_TIME),
            Some((64, Some(0)))
        );
        // Its place is gone already, so giving it back frees no other.
        places.give_back(0);
        assert_eq!(places.taken.len(), 64);
        places.give_back(1);
        assert_eq!(places.taken.len(), 63);
    }

    #[test]
    fn a_fetch_takes_a_place_of_the_site_over_its_share() {
        let (mut places, mut now) = places(64);
        assert!(places.take(&site("small"), 0, now).is_some());
        for index in 1..64 {
            assert!(places.take(&site("busy"), index, now).is_some());
            now += MOMENT;
        }
        // A site doesn't end its own fetch before its fair time.
        assert_eq!(places.take(&site("busy"), 64, now), None);
        assert_eq!(places.take(&site("new"), 64, now), Some((64, Some(1))));
        let now = now + FAIR_FETCH_TIME;
        assert_eq!(places.take(&site("busy"), 65, now), Some((65, Some(0))));
    }

    /// A fetch that was ended has its thread until the client returns.
    #[test]
    fn there_are_never_more_threads_than_twice_the_places() {
        let (mut places, mut now) = places(4);
        for index in 0..8 {
            assert!(places.take(&site(index), index, now).is_some(), "{index}");
            now += FAIR_FETCH_TIME;
        }
        assert_eq!(places.take(&site("new"), 8, now), None);
        places.give_back(0);
        assert_eq!(places.take(&site("new"), 8, now), Some((8, Some(4))));
    }

    #[test]
    fn fetches_start_no_faster_than_they_may() {
        let mut now = Instant::now();
        let limits = FetchLimits {
            running: 64,
            per_second: 32,
        };
        let mut places = FetchPlaces::new(limits, now);
        for (after, of, expected) in [
            (0, None, 64),
            (500, None, 16),
            (1000, None, 32),
            // No more than may run at once are saved up. A site has had its
            // share by the time that half are left.
            (3_600_000, Some("busy"), 33),
            (0, None, 31),
            (1000, Some("busy"), 4),
            (0, Some("other"), 4),
            (0, None, 24),
        ] {
            now += Duration::from_millis(after);
            let count = started(&mut places, of, now);
            assert_eq!(count, expected, "{after} ms later, {of:?}");
        }
    }

    /// How many of two thousand fetches that end at once start, each of a site
    /// of its own where none is given.
    fn started(places: &mut FetchPlaces<usize>, of: Option<&str>, now: Instant) -> usize {
        (0..2000)
            .filter(|index| {
                let site = of.map_or_else(|| site(index), site);
                let place = places.take(&site, 0, now);
                if let Some((id, _)) = place {
                    places.give_back(id);
                }
                place.is_some()
            })
            .count()
    }

    /// A site's share is of what may run at once where that is few, and of a
    /// second's starts where it is many.
    #[test]
    fn a_site_leaves_starts_to_others_with_few_places_or_many() {
        let now = Instant::now();
        let limits = |running, per_second| FetchLimits {
            running,
            per_second,
        };
        let mut few = FetchPlaces::new(limits(16, 128), now);
        assert_eq!(started(&mut few, Some("busy"), now), 9);
        assert_eq!(started(&mut few, None, now), 7);

        let mut many = FetchPlaces::new(limits(1024, 32), now);
        assert_eq!(started(&mut many, None, now), 1024);
        let now = now + Duration::from_secs(1);
        assert_eq!(started(&mut many, Some("busy"), now), 4);
        assert_eq!(started(&mut many, None, now), 28);
    }

    /// The queue gives a key that one which looks through every key could.
    #[test]
    fn the_queue_gives_the_key_to_drop_first() {
        const SHARE: usize = 3;
        let mut random = 51_u64;
        let mut next = |below: usize| {
            random = random
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            usize::try_from(random >> 33).unwrap() % below
        };
        let mut queue = SiteQueue::new(SHARE);
        // Each as when it was used and its site, the least recently used first.
        let mut held: Vec<(u64, Arc<str>)> = Vec::new();
        for used in 0..20_000 {
            let add = held.is_empty() || (next(5) < 2 && held.len() < 40);
            let of = if add {
                site(next(6))
            } else {
                let (before, of) = held.remove(next(held.len()));
                queue.remove(before, &of);
                of
            };
            if add || next(3) > 0 {
                queue.add(used, &site(used), &of);
                held.push((used, of));
            }
            assert_eq!(queue.len(), held.len());
            let size = |of: &Arc<str>| held.iter().filter(|(_, other)| other == of).count();
            let most = held.iter().map(|(_, of)| size(of)).max().unwrap_or(0);
            let could: Vec<Arc<str>> = held
                .iter()
                .enumerate()
                .filter(|(index, (_, of))| {
                    if most <= SHARE {
                        return *index == 0;
                    }
                    let first = held.iter().position(|(_, other)| other == of);
                    size(of) == most && first == Some(*index)
                })
                .map(|(_, (used, _))| site(used))
                .collect();
            match queue.first() {
                Some(first) => assert!(could.contains(first), "{used}"),
                None => assert!(held.is_empty(), "{used}"),
            }
        }
    }
}
