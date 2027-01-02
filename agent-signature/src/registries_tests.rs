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

//! The registries of agent cards, read by a client that answers from a list
//! and holds what a test tells it to, on a clock the test sets.

use std::sync::atomic::AtomicU64;

use super::*;
use crate::http::{HttpClient, HttpRequest, HttpResponse};

const ONE: &str = "https://one.test/cards";
const TWO: &str = "https://two.test/cards";
const KEYS: &str = "https://agent.test/keys";
const A: &str = "https://a.test/card";
const B: &str = "https://b.test/card";

/// Ends a hang. No test takes this long where it passes.
const STOP: Duration = Duration::from_secs(60);

/// Answers each address with its text, or fails where it has none.
#[derive(Default)]
struct Site {
    texts: Mutex<HashMap<String, String>>,
    calls: Mutex<HashMap<String, usize>>,
    held: Mutex<HashSet<String>>,
    released: Condvar,
}

impl Site {
    fn put(&self, url: &str, text: &str) {
        lock(&self.texts).insert(url.to_owned(), text.to_owned());
    }

    /// A card at `url` named `name`, for the keys at `keys`.
    fn card(&self, url: &str, name: &str, keys: &str) {
        self.put(
            url,
            &format!(
                "{{\"client_id\":\"{url}\",\"client_name\":\"{name}\",\"jwks_uri\":\"{keys}\"}}"
            ),
        );
    }

    fn remove(&self, url: &str) {
        lock(&self.texts).remove(url);
    }

    fn hold(&self, url: &str) {
        lock(&self.held).insert(url.to_owned());
    }

    fn release(&self, url: &str) {
        lock(&self.held).remove(url);
        self.released.notify_all();
    }

    fn calls(&self, url: &str) -> usize {
        lock(&self.calls).get(url).copied().unwrap_or(0)
    }

    /// Wait until `url` was asked for `count` times in all.
    fn await_calls(&self, url: &str, count: usize) {
        until(|| self.calls(url) >= count, url);
    }
}

impl HttpClient for Site {
    fn get(&self, request: &HttpRequest<'_>) -> Result<HttpResponse, String> {
        *lock(&self.calls).entry(request.url.to_owned()).or_default() += 1;
        let mut held = lock(&self.held);
        while held.contains(request.url) {
            held = self.released.wait(held).unwrap();
        }
        drop(held);
        let body = lock(&self.texts).get(request.url).cloned();
        assert_ne!(
            body.as_deref(),
            Some("panic"),
            "the client panics, as intended"
        );
        Ok(HttpResponse {
            status: 200,
            url: request.url.to_owned(),
            headers: Vec::new(),
            body: body.ok_or("nothing is there")?.into_bytes(),
        })
    }
}

fn until(done: impl Fn() -> bool, what: &str) {
    let end = Instant::now() + STOP;
    while !done() {
        assert!(Instant::now() < end, "{what} did not come");
        thread::sleep(Duration::from_millis(1));
    }
}

struct Test {
    site: Arc<Site>,
    seconds: Arc<AtomicU64>,
    stopping: Arc<AtomicBool>,
    set: Arc<RegistrySet>,
}

impl Test {
    fn new(urls: &[&str]) -> Self {
        Self::with_timeout(urls, STOP)
    }

    fn with_timeout(urls: &[&str], fetch_timeout: Duration) -> Self {
        let site = Arc::new(Site::default());
        let seconds = Arc::new(AtomicU64::new(0));
        let stopping = Arc::new(AtomicBool::new(false));
        let started = Instant::now();
        let clock = Arc::clone(&seconds);
        let fetcher = Fetcher::new(site.clone(), 4096).with_timer(Arc::new(move || {
            started + Duration::from_secs(clock.load(Ordering::SeqCst))
        }));
        let urls: Vec<String> = urls.iter().map(|url| (*url).to_owned()).collect();
        let set = RegistrySet::new(
            fetcher.for_registries(site.clone(), Arc::clone(&stopping)),
            &urls,
            fetch_timeout,
            Arc::clone(&stopping),
        );
        Test {
            site,
            seconds,
            stopping,
            set: Arc::new(set),
        }
    }

    fn advance(&self, minutes: u64) {
        self.seconds.fetch_add(minutes * 60, Ordering::SeqCst);
    }

    /// Have the registry read again though its cards are in their hour.
    fn read_again(&self, index: usize) {
        lock(&self.set.states)[index].fetched = None;
    }

    fn is_reading(&self, index: usize) -> bool {
        lock(&self.set.states)[index].waited_until.is_some()
    }

    /// Wait until no registry is being read.
    fn finish(&self) {
        let count = self.set.all.len();
        until(
            || (0..count).all(|i| !self.is_reading(i)),
            "the end of the read",
        );
    }

    /// The name a request gets for the card of `KEYS`, waited for until it is
    /// there or can't come.
    fn name(&self) -> Option<String> {
        self.name_in(STOP)
    }

    /// The name a request that doesn't wait gets.
    fn name_now(&self) -> Option<String> {
        self.name_in(Duration::ZERO)
    }

    fn name_in(&self, budget: Duration) -> Option<String> {
        self.set.start_due();
        let card = self.set.card(KEYS, Instant::now() + budget)?;
        card.client_name.clone()
    }
}

fn some(name: &str) -> Option<String> {
    Some(name.to_owned())
}

#[test]
fn a_registry_and_its_cards_are_read_again_after_an_hour() {
    let test = Test::new(&[ONE]);
    test.site.put(ONE, &format!("{A}\n{A}\n"));
    test.site.card(A, "first", KEYS);
    assert_eq!(test.name(), some("first"));
    test.finish();
    test.site.card(A, "second", KEYS);
    test.advance(59);
    assert_eq!(test.name(), some("first"));
    assert_eq!((test.site.calls(ONE), test.site.calls(A)), (1, 1));
    test.advance(1);
    assert_eq!(test.name(), some("second"));
    test.finish();
    assert_eq!((test.site.calls(ONE), test.site.calls(A)), (2, 2));
    // Nothing is fetched while no signature arrives.
    test.advance(180);
    thread::yield_now();
    assert!(!test.is_reading(0));
    assert_eq!(test.site.calls(ONE), 2);
}

#[test]
fn ten_signatures_at_once_start_one_read() {
    let test = Test::new(&[ONE]);
    test.site.put(ONE, A);
    test.site.card(A, "a", KEYS);
    for reads in 1..=2 {
        thread::scope(|scope| {
            for _ in 0..10 {
                scope.spawn(|| assert_eq!(test.name(), some("a")));
            }
        });
        test.finish();
        assert_eq!(test.site.calls(ONE), reads);
        test.advance(60);
    }
}

#[test]
fn only_the_registry_whose_hour_is_over_is_read_again() {
    let test = Test::new(&[ONE, TWO]);
    test.site.put(ONE, "");
    test.site.put(TWO, "");
    test.site.hold(TWO);
    test.set.start_due();
    test.site.await_calls(TWO, 1);
    until(|| !test.is_reading(0), "the end of the first read");
    // The hour of the second is from the end of its fetch.
    test.advance(30);
    test.site.release(TWO);
    test.finish();
    test.advance(30);
    test.set.start_due();
    test.finish();
    assert_eq!((test.site.calls(ONE), test.site.calls(TWO)), (2, 1));
}

#[test]
fn the_card_of_the_read_before_is_used_until_the_new_one_is_there() {
    let test = Test::new(&[ONE]);
    test.site.put(ONE, A);
    test.site.hold(ONE);
    test.set.start_due();
    test.site.await_calls(ONE, 1);
    test.site.card(A, "old", KEYS);
    test.site.hold(A);
    test.site.release(ONE);
    test.site.await_calls(A, 1);
    // The card's hour ends half an hour after the registry's.
    test.advance(30);
    test.site.release(A);
    test.finish();
    test.advance(30);
    test.site.card(A, "new", KEYS);
    test.site.hold(A);
    assert_eq!(test.name_now(), some("old"));
    test.site.await_calls(A, 2);
    test.advance(29);
    assert_eq!(test.name_now(), some("old"));
    test.advance(1);
    assert_eq!(test.name_now(), None);
    test.site.release(A);
    assert_eq!(test.name(), some("new"));
}

/// The request gets the card as soon as it was read, though its read goes on
/// and it could wait for much longer.
#[test]
fn a_card_whose_hour_is_over_is_waited_for() {
    let long = STOP * 10;
    let test = Test::with_timeout(&[ONE], long);
    test.site.put(ONE, &format!("{A}\n{B}\n"));
    test.site.card(A, "a", KEYS);
    assert_eq!(test.name(), some("a"));
    test.finish();
    test.advance(120);
    test.site.hold(A);
    test.site.hold(B);
    assert_eq!(test.name_now(), None);
    thread::scope(|scope| {
        let waits = scope.spawn(|| test.name_in(long));
        test.site.await_calls(A, 2);
        // Long enough for the request to wait. It passes without.
        thread::sleep(Duration::from_millis(50));
        test.site.release(A);
        let end = Instant::now() + STOP;
        while !waits.is_finished() && Instant::now() < end {
            thread::sleep(Duration::from_millis(1));
        }
        let told = waits.is_finished() && test.is_reading(0);
        test.site.release(B);
        assert!(told, "the request was not told of its card");
        assert_eq!(waits.join().unwrap(), some("a"));
    });
}

#[test]
fn the_first_card_listed_stands_once_it_was_read() {
    let test = Test::new(&[ONE]);
    test.site.put(ONE, &format!("{A}\n{B}\n"));
    test.site.card(B, "b", KEYS);
    // The first can't be read, so the later one is used.
    assert_eq!(test.name(), some("b"));
    test.finish();
    test.site.card(A, "a", KEYS);
    test.read_again(0);
    test.site.hold(A);
    assert_eq!(test.name_now(), some("b"));
    test.site.hold(B);
    test.site.release(A);
    test.site.await_calls(B, 2);
    assert_eq!(test.name_now(), some("a"));
    test.site.release(B);
    test.finish();
    assert_eq!(test.name_now(), some("a"));
}

#[test]
fn the_first_registry_that_has_a_card_in_its_hour_gives_it() {
    let test = Test::new(&[ONE, TWO]);
    test.site.put(ONE, A);
    test.site.put(TWO, B);
    test.site.card(A, "one", KEYS);
    test.site.card(B, "two", KEYS);
    test.site.hold(ONE);
    // The later registry's card is used until the first has its own.
    assert_eq!(test.name(), some("two"));
    test.site.release(ONE);
    test.finish();
    assert_eq!(test.name_now(), some("one"));
    test.site.remove(A);
    test.advance(60);
    test.set.start_due();
    test.finish();
    assert_eq!(test.name_now(), some("two"));
}

#[test]
fn a_read_of_more_than_an_hour_goes_on_and_no_other_starts() {
    let test = Test::new(&[ONE]);
    test.site.put(ONE, &format!("{A}\n{B}\n"));
    test.site.card(A, "a", KEYS);
    test.site.card(B, "b", "https://b.test/keys");
    test.site.hold(B);
    assert_eq!(test.name(), some("a"));
    test.site.await_calls(B, 1);
    test.advance(61);
    // The card's hour is over, though its read still runs.
    assert_eq!(test.name_now(), None);
    assert_eq!(test.site.calls(ONE), 1);
    test.site.release(B);
    test.finish();
    assert_eq!(test.site.calls(ONE), 1);
    assert_eq!(test.name(), some("a"));
    assert_eq!(test.site.calls(ONE), 2);
}

#[test]
fn a_card_the_second_read_does_not_give_is_used_until_it_ends() {
    // No longer listed, no longer there, and the registry no longer there.
    for case in 0..3 {
        let test = Test::new(&[ONE]);
        test.site.put(ONE, &format!("{A}\n{B}\n"));
        test.site.card(A, "a", KEYS);
        test.site.card(B, "b", "https://b.test/keys");
        assert_eq!(test.name(), some("a"));
        test.finish();
        test.read_again(0);
        let held = match case {
            0 => {
                test.site.put(ONE, B);
                B
            }
            1 => {
                test.site.remove(A);
                B
            }
            _ => {
                test.site.remove(ONE);
                ONE
            }
        };
        test.site.hold(held);
        assert_eq!(test.name_now(), some("a"), "{case}");
        test.site.await_calls(held, 2);
        assert_eq!(test.name_now(), some("a"), "{case}");
        test.site.release(held);
        test.finish();
        let calls = (test.site.calls(ONE), test.site.calls(A));
        assert_eq!(test.name(), None, "{case}");
        // It is tried again only when the registry is next read.
        test.advance(59);
        assert_eq!(test.name(), None, "{case}");
        assert_eq!((test.site.calls(ONE), test.site.calls(A)), calls, "{case}");
        test.site.put(ONE, A);
        test.site.card(A, "back", KEYS);
        test.advance(1);
        assert_eq!(test.name(), some("back"), "{case}");
    }
}

#[test]
fn a_request_waits_only_in_the_first_fetch_timeout_of_the_newest_read() {
    let test = Test::new(&[ONE, TWO]);
    test.site.hold(ONE);
    test.site.hold(TWO);
    test.set.start_due();
    let now = Instant::now();
    let later = now + STOP;
    {
        let mut states = lock(&test.set.states);
        states[0].waited_until = Some(now);
        states[1].waited_until = Some(now);
    }
    // The wait budget is long, and the time for the first fetch is over.
    assert!(test.set.card(KEYS, later).is_none());
    lock(&test.set.states)[1].waited_until = Some(later);
    thread::scope(|scope| {
        let waits = scope.spawn(|| test.name());
        test.site.put(TWO, B);
        test.site.card(B, "two", KEYS);
        test.site.release(TWO);
        assert_eq!(waits.join().unwrap(), some("two"));
    });
    test.site.release(ONE);
}

/// While the client has not returned from a fetch of the read before, its
/// place is taken, and no fetch of that registry is made until it has.
#[test]
fn no_fetch_is_made_while_the_client_has_one_from_the_read_before() {
    let test = Test::new(&[ONE, TWO]);
    test.site.put(ONE, &format!("{B}\n"));
    test.site.put(TWO, "");
    test.site.card(B, "b", KEYS);
    test.set.start_due();
    test.finish();
    let place = Place::claim(&test.set.all[0].fetching, 1);
    assert!(place.is_some());
    test.advance(60);
    test.set.start_due();
    test.finish();
    // The other registry is read as before.
    assert_eq!((test.site.calls(ONE), test.site.calls(TWO)), (1, 2));
    drop(place);
    // The read that made no fetch counts for an hour too.
    test.set.start_due();
    test.finish();
    assert_eq!(test.site.calls(ONE), 1);
    test.advance(60);
    test.set.start_due();
    test.finish();
    assert_eq!((test.site.calls(ONE), test.site.calls(B)), (2, 2));
    assert_eq!(test.name_now(), some("b"));
}

#[test]
fn a_client_that_panics_leaves_the_cards_after_it_to_be_read() {
    let test = Test::new(&[ONE]);
    test.site.put(ONE, &format!("{A}\n{B}\n"));
    test.site.put(A, "panic");
    test.site.card(B, "b", KEYS);
    assert_eq!(test.name(), some("b"));
}

#[test]
fn the_read_ends_where_the_element_is_gone() {
    let test = Test::new(&[ONE]);
    test.site.put(ONE, &format!("{A}\n{B}\n"));
    test.site.card(A, "a", KEYS);
    test.site.hold(A);
    test.set.start_due();
    test.site.await_calls(A, 1);
    assert_eq!(test.set.fetcher.registry_level(), log::Level::Warn);
    test.stopping.store(true, Ordering::SeqCst);
    assert_eq!(test.set.fetcher.registry_level(), log::Level::Debug);
    test.site.release(A);
    test.finish();
    assert_eq!(test.site.calls(B), 0);
}
