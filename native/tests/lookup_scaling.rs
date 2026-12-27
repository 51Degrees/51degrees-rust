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

//! Property name lookups on a shared Device Detection manager must add up
//! across threads. Every property read resolves its name through
//! `Manager::required_property_index`, so a lock on that path makes threads
//! queue on one another and total throughput falls as threads are added.
//!
//! Each thread counts its lookups against the processor time it used itself,
//! so other work on the machine doesn't change the result. The same threads
//! also look the names up in a table each has to itself. That shows how far
//! this machine lets threads add up when they share nothing.
//!
//! This is its own test binary so no other test runs beside it. It needs the Lite Hash data file and skips when the file is
//! absent or the machine has a single CPU. It also skips in an unoptimised
//! build, where hashing the name costs so much more than the lock that a
//! shared lock still lets four threads do more than one. Run it with
//! `cargo test --release -p fiftyone-native --test lookup_scaling`, as the
//! pull request workflow does.

#![cfg(feature = "dd")]

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Barrier;
use std::time::Duration;

use fiftyone_native::{dd, PerformanceProfile};

/// The processor time each thread uses in a measurement.
const THREAD_TIME: Duration = Duration::from_millis(300);

/// Lookups between two reads of the thread's clock, so that reading it takes
/// next to none of the time measured.
const LOOKUPS_PER_READ: u64 = 100_000;

/// Measurements per thread count, which are averaged.
const ROUNDS: usize = 3;

/// The most threads measured, which keeps the test meaningful on the four CPU
/// machines continuous integration runs on.
const MAX_THREADS: usize = 4;

/// The Lite Hash file named by `_51DEGREES_DD_PATH`, else the copy in the
/// `cxx` submodule.
fn lite_data_file() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("_51DEGREES_DD_PATH") {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Some(path);
        }
    }
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()?
        .to_path_buf();
    let relative = ["cxx", "data", "device-detection", "51Degrees-LiteV4.1.hash"]
        .iter()
        .collect::<PathBuf>();
    for root in [Some(workspace.as_path()), workspace.parent()]
        .into_iter()
        .flatten()
    {
        let path = root.join(&relative);
        if path.is_file() {
            return Some(path);
        }
    }
    None
}

/// The processor time the calling thread has used.
#[cfg(unix)]
fn thread_time() -> Duration {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: the clock writes one timespec, which outlives the call.
    let result = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut time) };
    assert_eq!(result, 0, "the thread's clock could not be read");
    Duration::new(time.tv_sec as u64, time.tv_nsec as u32)
}

/// The processor time the calling thread has used.
#[cfg(windows)]
fn thread_time() -> Duration {
    /// A number of 100 nanosecond units, in two halves.
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct FileTime {
        low: u32,
        high: u32,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentThread() -> *mut std::ffi::c_void;
        fn GetThreadTimes(
            thread: *mut std::ffi::c_void,
            creation: *mut FileTime,
            exit: *mut FileTime,
            kernel: *mut FileTime,
            user: *mut FileTime,
        ) -> i32;
    }
    let mut times = [FileTime::default(); 4];
    let [creation, exit, kernel, user] = &mut times;
    // SAFETY: the handle is the calling thread's own, and each pointer is to
    // a time that outlives the call.
    let result = unsafe { GetThreadTimes(GetCurrentThread(), creation, exit, kernel, user) };
    assert_ne!(result, 0, "the thread's times could not be read");
    let units = |time: FileTime| (u64::from(time.high) << 32) | u64::from(time.low);
    Duration::from_nanos((units(times[2]) + units(times[3])) * 100)
}

/// Lookups per second of processor time, added over `threads` threads that
/// each resolve every property name in turn until they have used
/// [`THREAD_TIME`]. Each thread calls `lookup` once for the function it looks
/// a name up with.
fn lookups_per_second<L: Fn(&str) -> bool>(
    names: &[String],
    threads: usize,
    lookup: impl Fn() -> L + Sync,
) -> f64 {
    let start = Barrier::new(threads);
    let measure = || {
        let find = lookup();
        start.wait();
        let began = thread_time();
        let mut count = 0u64;
        loop {
            let before = count;
            while count - before < LOOKUPS_PER_READ {
                for name in names {
                    std::hint::black_box(find(name));
                }
                count += names.len() as u64;
            }
            let used = thread_time() - began;
            if used >= THREAD_TIME {
                return count as f64 / used.as_secs_f64();
            }
        }
    };
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads).map(|_| scope.spawn(measure)).collect();
        workers
            .into_iter()
            .map(|worker| worker.join().expect("a lookup thread should not panic"))
            .sum()
    })
}

/// How many times the lookups of one thread `threads` threads do together,
/// averaged over the rounds.
fn scaling<L: Fn(&str) -> bool>(
    names: &[String],
    threads: usize,
    lookup: impl Fn() -> L + Sync,
) -> f64 {
    let average = |threads| {
        let total: f64 = (0..ROUNDS)
            .map(|_| lookups_per_second(names, threads, &lookup))
            .sum();
        total / ROUNDS as f64
    };
    average(threads) / average(1)
}

/// Threads sharing a manager add up at least half as well as threads that
/// share nothing. A shared lock on the lookup fails this, because every
/// lookup then writes to the same cache line.
#[test]
fn property_lookups_add_up_across_threads() {
    if cfg!(debug_assertions) {
        eprintln!("the lookup scaling test measures optimised builds only; skipping");
        return;
    }
    let Some(data_file) = lite_data_file() else {
        eprintln!("no Lite Hash data file found; skipping the lookup scaling test");
        return;
    };
    let threads = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(MAX_THREADS);
    if threads < 2 {
        eprintln!("a single CPU cannot show lookups scaling; skipping");
        return;
    }
    let manager = dd::Manager::open(&data_file, PerformanceProfile::Default)
        .expect("the Lite Hash data file should load");
    let names = manager.property_names();
    assert!(!names.is_empty(), "the data file should list properties");
    assert!(
        names
            .iter()
            .all(|name| manager.required_property_index(name).is_some()),
        "every listed property should resolve to an index"
    );

    let alone = scaling(&names, threads, || {
        let table: HashMap<String, usize> = names.iter().cloned().zip(0..).collect();
        move |name: &str| table.contains_key(name)
    });
    let shared = scaling(&names, threads, || {
        |name: &str| manager.required_property_index(name).is_some()
    });
    eprintln!(
        "{threads} threads do {shared:.2} times the property lookups of one, and {alone:.2} \
         times with nothing shared"
    );
    assert!(
        shared >= alone / 2.0,
        "{threads} threads did {shared:.2} times the property lookups of one thread, against \
         {alone:.2} times with nothing shared, so lookups are queueing on a shared lock"
    );
}
