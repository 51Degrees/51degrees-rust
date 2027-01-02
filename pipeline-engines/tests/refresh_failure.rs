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

//! A refresh that fails, by each route the data update service refreshes an
//! engine: a programmatic update, an update from memory, the update on
//! start-up, a scheduled poll and a change to a watched file. Each failure is
//! logged once, at error level, with the message the specification's
//! [errors table](https://github.com/51Degrees/specifications/blob/16ecea439490552e3d1f13c17dc48ac8ae8d9684/pipeline-specification/features/data-updates.md#errors)
//! gives for a refresh, and is reported to the update callbacks as a
//! failure, never a success. Polling and watching go on, so a good update
//! that follows is applied. Kept in its own test binary because a logger is
//! installed once for the whole process.
#![cfg(feature = "data-update")]

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use fiftyone_pipeline_core::{
    Error, EvidenceKeyFilter, EvidenceKeyFilterWhitelist, FlowData, FlowElement, PropertyMetaData,
    Result,
};
use fiftyone_pipeline_engines::{
    AspectEngine, AspectEngineDataFile, AspectPropertyMetaData, AutoUpdateStatus,
    DataFileConfiguration, DataUpdateService, OnPremiseAspectEngine,
};

/// How long a test waits for something it expects of the service.
const WAIT: Duration = Duration::from_secs(10);

/// How often a test checks again for something it is waiting on.
const CHECK_AGAIN: Duration = Duration::from_millis(20);

/// How long the watcher is given to start before the file changes.
const WATCHER_START: Duration = Duration::from_millis(300);

/// Long enough for a file's modified time to move on between two writes.
const NEXT_WRITE: Duration = Duration::from_millis(100);

/// The error a failing refresh of [`FailingEngine`] gives.
const REFUSED: &str = "the new data cannot be used";

/// What a callback that panics says.
const PANIC: &str = "a callback that panics";

/// What a refresh of [`FailingEngine`] that panics says.
const REFRESH_PANIC: &str = "a refresh that panics";

/// What a read of a file's published date by [`FailingEngine`] that panics
/// says.
const DATE_PANIC: &str = "a date that panics";

/// The start of the record logged for a refresh from memory that failed.
const APPLYING: &str = "ERROR Error during check for data update. An error occurred when \
                        applying a data update to engine 'FailingEngine'.";

/// How many times the service tries a refresh from the data file before the
/// update fails, as the errors table gives it.
const TRIES: usize = 10;

/// The start of the record logged for a refresh from the data file whose
/// every try failed.
const APPLYING_AFTER_TRIES: &str = "ERROR Error during check for data update. An error \
                                    occurred when applying a data update to engine \
                                    'FailingEngine' after 10 tries.";

/// How much older than the file last applied a file put in place is.
const OLDER: Duration = Duration::from_secs(60);

/// How much newer than it was a file is made to be.
const NEWER: Duration = Duration::from_secs(60);

/// The start of the record logged for a callback, or a check, that panicked,
/// which names the engine by its type as the errors table does.
const PANIC_RECORD: &str =
    "ERROR An unhandled error occurred while checking for automatic updates for engine \
     'FailingEngine'.";

/// Log records at warning level or above, as "LEVEL message".
static LOGGED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Keeps every record at warning level or above in [`LOGGED`].
struct TestLogger;

impl log::Log for TestLogger {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= log::Level::Warn
    }

    fn log(&self, record: &log::Record) {
        if self.enabled(record.metadata()) {
            LOGGED
                .lock()
                .unwrap()
                .push(format!("{} {}", record.level(), record.args()));
        }
    }

    fn flush(&self) {}
}

static LOGGER: TestLogger = TestLogger;

/// The records logged since the last call, which clears them.
fn take() -> Vec<String> {
    std::mem::take(&mut *LOGGED.lock().unwrap())
}

/// An engine with one data file whose first refreshes panic or fail and
/// whose later ones work, counting them all.
struct FailingEngine {
    filter: EvidenceKeyFilterWhitelist,
    data_files: Vec<Arc<AspectEngineDataFile>>,
    panics: Mutex<usize>,
    failures: Mutex<usize>,
    refreshes: AtomicUsize,
    /// Whether the next read of a file's published date panics.
    date_panics: AtomicBool,
}

impl FailingEngine {
    /// One refresh, which panics while panics are left, then fails while
    /// failures are left.
    fn attempt(&self) -> Result<()> {
        self.refreshes.fetch_add(1, Ordering::SeqCst);
        let panics = {
            let mut left = self.panics.lock().unwrap();
            let panics = *left > 0;
            if panics {
                *left -= 1;
            }
            panics
        };
        if panics {
            panic!("{REFRESH_PANIC}");
        }
        let fails = {
            let mut left = self.failures.lock().unwrap();
            let fails = *left > 0;
            if fails {
                *left -= 1;
            }
            fails
        };
        if fails {
            Err(Error::configuration(REFUSED))
        } else {
            Ok(())
        }
    }
}

impl FlowElement for FailingEngine {
    fn process(&self, _data: &mut FlowData) -> Result<()> {
        Ok(())
    }
    fn data_key(&self) -> &str {
        "failing"
    }
    fn evidence_key_filter(&self) -> &dyn EvidenceKeyFilter {
        &self.filter
    }
    fn properties(&self) -> &[PropertyMetaData] {
        &[]
    }
}

impl AspectEngine for FailingEngine {
    fn data_source_tier(&self) -> &str {
        "Lite"
    }
    fn aspect_properties(&self) -> &[AspectPropertyMetaData] {
        &[]
    }
}

impl OnPremiseAspectEngine for FailingEngine {
    fn data_files(&self) -> &[Arc<AspectEngineDataFile>] {
        &self.data_files
    }
    fn refresh(&self, _identifier: Option<&str>) -> Result<()> {
        self.attempt()
    }
    fn refresh_from_memory(&self, _identifier: Option<&str>, _data: &[u8]) -> Result<()> {
        self.attempt()
    }
    fn published_from_file(
        &self,
        _identifier: Option<&str>,
        _path: &Path,
    ) -> Option<chrono::DateTime<chrono::Utc>> {
        if self.date_panics.swap(false, Ordering::SeqCst) {
            panic!("{DATE_PANIC}");
        }
        None
    }
}

/// A [`FailingEngine`] for `configuration` whose first `failures` refreshes
/// fail, returned twice, once to count its refreshes and once as the service
/// takes it.
fn engine(
    configuration: DataFileConfiguration,
    failures: usize,
) -> (Arc<FailingEngine>, Arc<dyn OnPremiseAspectEngine>) {
    panicking(configuration, 0, failures)
}

/// A [`FailingEngine`] for `configuration` whose first `panics` refreshes
/// panic and whose next `failures` fail, returned as [`engine`] returns it.
fn panicking(
    configuration: DataFileConfiguration,
    panics: usize,
    failures: usize,
) -> (Arc<FailingEngine>, Arc<dyn OnPremiseAspectEngine>) {
    let engine = Arc::new(FailingEngine {
        filter: EvidenceKeyFilterWhitelist::new(Vec::<String>::new()),
        data_files: vec![Arc::new(AspectEngineDataFile::new(configuration))],
        panics: Mutex::new(panics),
        failures: Mutex::new(failures),
        refreshes: AtomicUsize::new(0),
        date_panics: AtomicBool::new(false),
    });
    let shared: Arc<dyn OnPremiseAspectEngine> = engine.clone();
    (engine, shared)
}

/// The engine's only data file.
fn data_file(engine: &Arc<dyn OnPremiseAspectEngine>) -> Arc<AspectEngineDataFile> {
    Arc::clone(&engine.data_files()[0])
}

/// The record a refresh that failed because of `cause` logs, being the entry
/// the errors table gives for a failed check, with the error attached.
fn applying(cause: &str) -> String {
    format!(
        "ERROR Error during check for data update. An error occurred when applying a data \
         update to engine 'FailingEngine'. Error detail: {cause}"
    )
}

/// The record a refresh from the data file logs when its last try failed
/// because of `cause`.
fn applying_after_tries(cause: &str) -> String {
    format!("{APPLYING_AFTER_TRIES} Error detail: {cause}")
}

/// What each report gave, as whether it named the data file expected and
/// its status.
type Reports = Arc<Mutex<Vec<(bool, AutoUpdateStatus)>>>;

/// Add a callback to `service` that keeps every report it is given.
fn reports(service: &DataUpdateService, expected: &Arc<AspectEngineDataFile>) -> Reports {
    let reports = Reports::default();
    let kept = Arc::clone(&reports);
    let expected = Arc::clone(expected);
    service.on_update_complete(move |report| {
        let named = Arc::ptr_eq(&report.data_file, &expected);
        kept.lock().unwrap().push((named, report.status));
    });
    reports
}

/// The statuses reported so far, each for the data file expected.
fn statuses(reports: &Reports) -> Vec<AutoUpdateStatus> {
    let reports = reports.lock().unwrap();
    assert!(
        reports.iter().all(|(named, _)| *named),
        "a report named another data file: {reports:?}"
    );
    reports.iter().map(|(_, status)| *status).collect()
}

/// True for a status a check that refreshed nothing gives, being a file no
/// newer, or a further event for a write already applied.
fn refreshed_nothing(status: AutoUpdateStatus) -> bool {
    matches!(
        status,
        AutoUpdateStatus::NotNeeded | AutoUpdateStatus::InProgress
    )
}

/// Wait until `done` holds for the statuses reported, or [`WAIT`] passes.
fn wait_for(reports: &Reports, done: impl Fn(&[AutoUpdateStatus]) -> bool) {
    let start = Instant::now();
    while !done(&statuses(reports)) && start.elapsed() < WAIT {
        std::thread::sleep(CHECK_AGAIN);
    }
}

/// An update URL on this machine that answers every request with `body`.
fn serve(body: &'static [u8]) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/datafile", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else {
                continue;
            };
            let mut request = [0u8; 4096];
            let _ = stream.read(&mut request);
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(body);
        }
    });
    url
}

/// Give the file at `path` a modified time [`NEWER`] than it has.
fn make_newer(path: &Path) {
    let modified = std::fs::metadata(path).unwrap().modified().unwrap();
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(modified + NEWER)
        .unwrap();
}

/// A programmatic update with no update URL, which refreshes the engine from
/// its file only when the file is newer than the one last applied. A refresh
/// whose every try fails is reported and given to the caller, naming the
/// tries, and is not logged.
fn a_programmatic_update(dir: &Path) {
    let path = dir.join("programmatic.dat");
    std::fs::write(&path, b"version 1").unwrap();
    let (engine, shared) = engine(
        DataFileConfiguration::builder(&path)
            .automatic_updates_enabled(false)
            .build(),
        TRIES,
    );
    let service = DataUpdateService::new();
    let reports = reports(&service, &data_file(&shared));

    let error = service
        .check_for_update(&shared, None)
        .expect_err("the refresh fails");
    assert_eq!(error.status, AutoUpdateStatus::RefreshFailed);
    assert!(
        error.message.contains("'FailingEngine' after 10 tries."),
        "{}",
        error.message
    );
    assert_eq!(engine.refreshes.load(Ordering::SeqCst), TRIES);
    assert_eq!(take(), Vec::<String>::new(), "a programmatic update");
    assert_eq!(statuses(&reports), [AutoUpdateStatus::RefreshFailed]);

    let status = service.check_for_update(&shared, None).unwrap();
    assert_eq!(status, AutoUpdateStatus::Success);
    assert_eq!(take(), Vec::<String>::new());
    assert_eq!(
        statuses(&reports),
        [AutoUpdateStatus::RefreshFailed, AutoUpdateStatus::Success]
    );

    let status = service.check_for_update(&shared, None).unwrap();
    assert_eq!(status, AutoUpdateStatus::NotNeeded, "a file no newer");
    assert_eq!(engine.refreshes.load(Ordering::SeqCst), TRIES + 1);

    make_newer(&path);
    let status = service.check_for_update(&shared, None).unwrap();
    assert_eq!(status, AutoUpdateStatus::Success, "a newer file");
    assert_eq!(take(), Vec::<String>::new());
    assert_eq!(
        statuses(&reports),
        [
            AutoUpdateStatus::RefreshFailed,
            AutoUpdateStatus::Success,
            AutoUpdateStatus::NotNeeded,
            AutoUpdateStatus::Success
        ]
    );
    assert_eq!(engine.refreshes.load(Ordering::SeqCst), TRIES + 2);
}

/// A refresh from the data file that fails fewer times than the service
/// tries succeeds, because the file can still be held by whatever wrote it,
/// and nothing is logged.
fn a_refresh_that_fails_fewer_times_than_the_tries(dir: &Path) {
    let path = dir.join("tries.dat");
    std::fs::write(&path, b"version 1").unwrap();
    let (engine, shared) = engine(
        DataFileConfiguration::builder(&path)
            .automatic_updates_enabled(false)
            .build(),
        3,
    );
    let service = DataUpdateService::new();
    let reports = reports(&service, &data_file(&shared));

    let status = service.check_for_update(&shared, None).unwrap();
    assert_eq!(
        status,
        AutoUpdateStatus::Success,
        "after three failed tries"
    );
    assert_eq!(statuses(&reports), [AutoUpdateStatus::Success]);
    assert_eq!(engine.refreshes.load(Ordering::SeqCst), 4);
    assert_eq!(take(), Vec::<String>::new(), "tries that failed");
}

/// A download that cannot be decompressed is a failure the errors table
/// lists under no other row, so a programmatic check gives it to its caller
/// as an unhandled error with the table's message, and logs nothing. The
/// engine is not refreshed, from a data file on disk or from memory.
fn a_download_that_cannot_be_decompressed(dir: &Path) {
    let path = dir.join("compressed.dat");
    std::fs::write(&path, b"version 1").unwrap();
    for (case, builder) in [
        ("a data file", DataFileConfiguration::builder(&path)),
        ("data in memory", DataFileConfiguration::memory_builder()),
    ] {
        let (engine, shared) = engine(
            builder
                .data_update_url(serve(b"not gzip data"))
                // The test server sends no Content-MD5, and this test is not
                // about the hash, so the check that warns is off.
                .verify_md5(false)
                .decompress_content(true)
                .automatic_updates_enabled(true)
                .build(),
            0,
        );
        let service = DataUpdateService::new();
        let error = service.check_for_update(&shared, None).expect_err(case);
        assert_eq!(
            error.status,
            AutoUpdateStatus::UnknownError,
            "{case}: {}",
            error.message
        );
        assert!(
            error.message.starts_with(
                "An unhandled error occurred while checking for automatic updates for \
                 engine 'FailingEngine'."
            ),
            "{case}: {}",
            error.message
        );
        assert_eq!(engine.refreshes.load(Ordering::SeqCst), 0, "{case}");
        assert_eq!(take(), Vec::<String>::new(), "{case}");
    }
}

/// A programmatic update with no update URL of a registered file no newer
/// than the one the engine was built from needs no update, and the engine is
/// not refreshed until the file is newer.
fn a_programmatic_update_of_a_registered_file(dir: &Path) {
    let path = dir.join("registered.dat");
    std::fs::write(&path, b"version 1").unwrap();
    // The file system watcher runs on its own setting, whatever automatic
    // update is, so a registered file is watched unless it is turned off.
    // This case is about the programmatic check alone, and a watcher would
    // refresh the engine as well when the file is made newer below, adding
    // a report this case does not expect.
    let (engine, shared) = engine(
        DataFileConfiguration::builder(&path)
            .automatic_updates_enabled(false)
            .file_system_watcher_enabled(false)
            .build(),
        0,
    );
    let service = DataUpdateService::new();
    let reports = reports(&service, &data_file(&shared));
    service
        .register(Arc::clone(&shared), data_file(&shared))
        .unwrap();

    let status = service.check_for_update(&shared, None).unwrap();
    assert_eq!(
        status,
        AutoUpdateStatus::NotNeeded,
        "a registered file no newer"
    );
    assert_eq!(statuses(&reports), [AutoUpdateStatus::NotNeeded]);
    assert_eq!(engine.refreshes.load(Ordering::SeqCst), 0);

    make_newer(&path);
    let status = service.check_for_update(&shared, None).unwrap();
    assert_eq!(status, AutoUpdateStatus::Success);
    assert_eq!(
        statuses(&reports),
        [AutoUpdateStatus::NotNeeded, AutoUpdateStatus::Success]
    );
    assert_eq!(engine.refreshes.load(Ordering::SeqCst), 1);
    assert_eq!(take(), Vec::<String>::new(), "a registered file");
}

/// A programmatic update of data in memory, which has no update URL, needs
/// no update.
fn a_programmatic_update_of_data_in_memory() {
    let (engine, shared) = engine(
        DataFileConfiguration::memory_builder()
            .automatic_updates_enabled(false)
            .build(),
        0,
    );
    let service = DataUpdateService::new();
    let reports = reports(&service, &data_file(&shared));

    let status = service.check_for_update(&shared, None).unwrap();
    assert_eq!(status, AutoUpdateStatus::NotNeeded, "data in memory");
    assert_eq!(statuses(&reports), [AutoUpdateStatus::NotNeeded]);
    assert_eq!(engine.refreshes.load(Ordering::SeqCst), 0);
    assert_eq!(take(), Vec::<String>::new(), "data in memory");
}

/// An update from data in memory, which gives its result to the caller and
/// reports and logs nothing.
fn an_update_from_memory() {
    let (engine, shared) = engine(
        DataFileConfiguration::memory_builder()
            .automatic_updates_enabled(false)
            .build(),
        1,
    );
    let service = DataUpdateService::new();
    let reports = reports(&service, &data_file(&shared));

    let error = service
        .update_from_memory(&shared, None, b"new data")
        .expect_err("the refresh fails");
    assert_eq!(error.status, AutoUpdateStatus::RefreshFailed);
    assert_eq!(take(), Vec::<String>::new(), "an update from memory");
    assert_eq!(statuses(&reports), Vec::<AutoUpdateStatus>::new());

    let status = service
        .update_from_memory(&shared, None, b"new data")
        .unwrap();
    assert_eq!(status, AutoUpdateStatus::Success);
    assert_eq!(take(), Vec::<String>::new());
    assert_eq!(statuses(&reports), Vec::<AutoUpdateStatus>::new());
    assert_eq!(engine.refreshes.load(Ordering::SeqCst), 2);
}

/// The update on start-up, which passes the refresh that failed to its caller
/// and logs nothing, as the errors table says.
fn the_update_on_start_up() {
    let url = serve(b"new data");
    let (engine, shared) = engine(
        DataFileConfiguration::memory_builder()
            .data_update_url(url)
            // The test server sends no Content-MD5, and these tests are
            // not about the hash, so the check that warns is off.
            .verify_md5(false)
            .update_on_startup(true)
            // The first scheduled poll is an interval away, after the test
            // ends.
            .automatic_updates_enabled(true)
            .decompress_content(false)
            .build(),
        1,
    );
    let service = DataUpdateService::new();
    let reports = reports(&service, &data_file(&shared));

    let error = service
        .register(Arc::clone(&shared), data_file(&shared))
        .expect_err("the refresh fails");
    assert_eq!(error.status, AutoUpdateStatus::RefreshFailed);
    assert_eq!(take(), Vec::<String>::new(), "the update on start-up");
    assert_eq!(statuses(&reports), [AutoUpdateStatus::RefreshFailed]);

    let status = service.check_for_update(&shared, None).unwrap();
    assert_eq!(status, AutoUpdateStatus::Success);
    assert_eq!(take(), Vec::<String>::new());
    assert_eq!(
        statuses(&reports),
        [AutoUpdateStatus::RefreshFailed, AutoUpdateStatus::Success]
    );
    assert_eq!(engine.refreshes.load(Ordering::SeqCst), 2);
}

/// A scheduled poll, retried one interval after the refresh fails, when it
/// applies the update. A callback that panics is logged and the callbacks
/// after it are not called, and the polls that follow still run.
fn a_scheduled_poll(refused: &str) {
    let url = serve(b"new data");
    let (engine, shared) = engine(
        DataFileConfiguration::memory_builder()
            .data_update_url(url)
            // The test server sends no Content-MD5, and these tests are
            // not about the hash, so the check that warns is off.
            .verify_md5(false)
            .polling_interval_seconds(1)
            .max_randomisation_seconds(0)
            .decompress_content(false)
            .build(),
        1,
    );
    let service = DataUpdateService::new();
    let reports = reports(&service, &data_file(&shared));
    service.on_update_complete(|_| panic!("{PANIC}"));
    let after = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&after);
    service.on_update_complete(move |_| {
        counted.fetch_add(1, Ordering::SeqCst);
    });

    let status = service
        .register(Arc::clone(&shared), data_file(&shared))
        .unwrap();
    assert_eq!(status, AutoUpdateStatus::NotNeeded);
    wait_for(&reports, |statuses| statuses.len() >= 2);
    drop(service);

    let statuses = statuses(&reports);
    assert!(statuses.len() >= 2, "{statuses:?}");
    assert_eq!(
        statuses[..2],
        [AutoUpdateStatus::RefreshFailed, AutoUpdateStatus::Success]
    );
    let records = take();
    assert_eq!(
        records.iter().filter(|record| *record == refused).count(),
        1,
        "{records:?}"
    );
    assert_eq!(
        records
            .iter()
            .filter(|record| record.starts_with(PANIC_RECORD) && record.contains(PANIC))
            .count(),
        statuses.len(),
        "{records:?}"
    );
    assert_eq!(records.len(), 1 + statuses.len(), "{records:?}");
    assert!(engine.refreshes.load(Ordering::SeqCst) >= 2);
    assert_eq!(
        after.load(Ordering::SeqCst),
        0,
        "a callback after the one that panicked was called"
    );
}

/// A callback that panics on a programmatic check passes the panic to the
/// caller, logs nothing, and the callbacks after it are not called.
fn a_callback_that_panics_on_a_programmatic_check(dir: &Path) {
    let path = dir.join("callback.dat");
    std::fs::write(&path, b"version 1").unwrap();
    let (_engine, shared) = engine(
        DataFileConfiguration::builder(&path)
            .automatic_updates_enabled(false)
            .build(),
        0,
    );
    let service = DataUpdateService::new();
    service.on_update_complete(|_| panic!("{PANIC}"));
    let after = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&after);
    service.on_update_complete(move |_| {
        counted.fetch_add(1, Ordering::SeqCst);
    });

    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        service.check_for_update(&shared, None)
    }));
    assert!(
        caught.is_err(),
        "the panic did not reach the caller: {caught:?}"
    );
    assert_eq!(after.load(Ordering::SeqCst), 0, "a programmatic check");
    assert_eq!(take(), Vec::<String>::new(), "a programmatic check");
}

/// A change to a watched file. The file stays watched after every try of its
/// refresh fails, so a file written after it is applied.
fn a_watched_file(dir: &Path) {
    let refused = applying_after_tries(&Error::configuration(REFUSED).to_string());
    let path = dir.join("watched.dat");
    std::fs::write(&path, b"version 1").unwrap();
    let (engine, shared) = engine(DataFileConfiguration::builder(&path).build(), TRIES);
    let service = DataUpdateService::new();
    let reports = reports(&service, &data_file(&shared));
    let status = service
        .register(Arc::clone(&shared), data_file(&shared))
        .unwrap();
    assert_eq!(status, AutoUpdateStatus::NotNeeded);
    std::thread::sleep(WATCHER_START);

    // An event that finds the file as it was before this write refreshes
    // nothing, so the first check that refreshed something is the one that
    // matters.
    std::fs::write(&path, b"version 2").unwrap();
    wait_for(&reports, |statuses| {
        statuses.iter().any(|status| !refreshed_nothing(*status))
    });
    let first = statuses(&reports);
    assert_eq!(
        first.iter().find(|status| !refreshed_nothing(**status)),
        Some(&AutoUpdateStatus::RefreshFailed),
        "the watcher did not report the refresh that failed: {first:?}"
    );

    std::thread::sleep(NEXT_WRITE);
    std::fs::write(&path, b"version 3").unwrap();
    wait_for(&reports, |statuses| {
        statuses.last() == Some(&AutoUpdateStatus::Success)
    });
    drop(service);

    // One write can raise several events, and each after the first waited
    // while the first was applied, so it is reported as in progress.
    let statuses: Vec<AutoUpdateStatus> = statuses(&reports)
        .into_iter()
        .filter(|status| !refreshed_nothing(*status))
        .collect();
    assert_eq!(statuses[0], AutoUpdateStatus::RefreshFailed, "{statuses:?}");
    assert!(statuses.len() >= 2, "{statuses:?}");
    assert!(
        statuses[1..]
            .iter()
            .all(|status| *status == AutoUpdateStatus::Success),
        "{statuses:?}"
    );
    assert_eq!(take(), [refused], "a watched file");
    assert_eq!(
        engine.refreshes.load(Ordering::SeqCst),
        TRIES + statuses.len() - 1
    );
}

/// A change to a watched file that leaves it no newer than the file last
/// applied, as when an older copy is put in place, is reported as needing no
/// update, as .NET reports every event, and the engine is not refreshed.
fn a_watched_file_that_is_not_newer(dir: &Path) {
    let path = dir.join("not-newer.dat");
    std::fs::write(&path, b"version 1").unwrap();
    let (engine, shared) = engine(DataFileConfiguration::builder(&path).build(), 0);
    let service = DataUpdateService::new();
    let reports = reports(&service, &data_file(&shared));
    service
        .register(Arc::clone(&shared), data_file(&shared))
        .unwrap();
    std::thread::sleep(WATCHER_START);

    // Each copy is written beside the file and renamed over it, so every
    // event sees the whole copy with the modified time it is given.
    let first = std::fs::metadata(&path).unwrap().modified().unwrap();
    let applied = first + NEWER;
    let put_in_place = |version: &[u8], modified| {
        let copy = dir.join("not-newer.tmp");
        std::fs::write(&copy, version).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&copy)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        std::fs::rename(&copy, &path).unwrap();
    };
    put_in_place(b"version 2", applied);
    wait_for(&reports, |statuses| {
        statuses.contains(&AutoUpdateStatus::Success)
    });
    let applied_at = statuses(&reports)
        .iter()
        .position(|status| *status == AutoUpdateStatus::Success)
        .expect("the newer copy was not applied");

    put_in_place(b"version 0", applied - OLDER);
    wait_for(&reports, |statuses| {
        statuses[applied_at..].contains(&AutoUpdateStatus::NotNeeded)
    });
    drop(service);

    // Any further event for the newer copy is in progress while that copy is
    // in place. Every event that finds the older one needs no update.
    let statuses = statuses(&reports).split_off(applied_at + 1);
    let older = statuses
        .iter()
        .position(|status| *status == AutoUpdateStatus::NotNeeded)
        .unwrap_or_else(|| panic!("the change to an older file was not reported: {statuses:?}"));
    assert!(
        statuses[..older]
            .iter()
            .all(|status| *status == AutoUpdateStatus::InProgress),
        "{statuses:?}"
    );
    assert!(
        statuses[older..]
            .iter()
            .all(|status| *status == AutoUpdateStatus::NotNeeded),
        "{statuses:?}"
    );
    assert_eq!(engine.refreshes.load(Ordering::SeqCst), 1, "{statuses:?}");
    assert_eq!(
        take(),
        Vec::<String>::new(),
        "a watched file that is not newer"
    );
}

/// A refresh that panics in a scheduled poll is logged and reported as a
/// refresh that failed, and the poll after it is still applied.
fn a_refresh_that_panics_in_a_poll() {
    let url = serve(b"new data");
    let (engine, shared) = panicking(
        DataFileConfiguration::memory_builder()
            .data_update_url(url)
            // The test server sends no Content-MD5, and these tests are
            // not about the hash, so the check that warns is off.
            .verify_md5(false)
            .polling_interval_seconds(1)
            .max_randomisation_seconds(0)
            .decompress_content(false)
            .build(),
        1,
        0,
    );
    let service = DataUpdateService::new();
    let reports = reports(&service, &data_file(&shared));
    service
        .register(Arc::clone(&shared), data_file(&shared))
        .unwrap();
    wait_for(&reports, |statuses| statuses.len() >= 2);
    drop(service);
    let statuses = statuses(&reports);
    assert!(statuses.len() >= 2, "a scheduled poll: {statuses:?}");
    assert_eq!(
        statuses[..2],
        [AutoUpdateStatus::RefreshFailed, AutoUpdateStatus::Success],
        "a scheduled poll"
    );
    assert!(engine.refreshes.load(Ordering::SeqCst) >= 2);
    assert_panic_logged("a scheduled poll", APPLYING);
}

/// A refresh that panics on every try after a change to a watched file is
/// logged and reported as a refresh that failed, and a file written after it
/// is still applied.
fn a_refresh_that_panics_after_a_change(dir: &Path) {
    let path = dir.join("panics.dat");
    std::fs::write(&path, b"version 1").unwrap();
    let (engine, shared) = panicking(DataFileConfiguration::builder(&path).build(), TRIES, 0);
    let service = DataUpdateService::new();
    let reports = reports(&service, &data_file(&shared));
    service
        .register(Arc::clone(&shared), data_file(&shared))
        .unwrap();
    std::thread::sleep(WATCHER_START);
    std::fs::write(&path, b"version 2").unwrap();
    wait_for(&reports, |statuses| !statuses.is_empty());
    std::thread::sleep(NEXT_WRITE);
    std::fs::write(&path, b"version 3").unwrap();
    wait_for(&reports, |statuses| {
        statuses.last() == Some(&AutoUpdateStatus::Success)
    });
    drop(service);
    let statuses: Vec<AutoUpdateStatus> = statuses(&reports)
        .into_iter()
        .filter(|status| !refreshed_nothing(*status))
        .collect();
    assert_eq!(
        statuses.first(),
        Some(&AutoUpdateStatus::RefreshFailed),
        "a watched file: {statuses:?}"
    );
    assert_eq!(
        statuses.last(),
        Some(&AutoUpdateStatus::Success),
        "a watched file: {statuses:?}"
    );
    assert_eq!(
        engine.refreshes.load(Ordering::SeqCst),
        TRIES + statuses.len() - 1
    );
    assert_panic_logged("a watched file", APPLYING_AFTER_TRIES);
}

/// A check of a watched file that panics outside its refresh is logged and
/// reported, and a file written after it is applied.
fn a_check_of_a_watched_file_that_panics(dir: &Path) {
    let path = dir.join("date.dat");
    std::fs::write(&path, b"version 1").unwrap();
    let (engine, shared) = panicking(DataFileConfiguration::builder(&path).build(), 0, 0);
    let service = DataUpdateService::new();
    let reports = reports(&service, &data_file(&shared));
    service
        .register(Arc::clone(&shared), data_file(&shared))
        .unwrap();
    assert_eq!(take(), Vec::<String>::new(), "before the change");
    engine.date_panics.store(true, Ordering::SeqCst);
    std::thread::sleep(WATCHER_START);
    std::fs::write(&path, b"version 2").unwrap();
    wait_for(&reports, |statuses| {
        statuses.contains(&AutoUpdateStatus::UnknownError)
    });
    std::thread::sleep(NEXT_WRITE);
    let before = statuses(&reports).len();
    std::fs::write(&path, b"version 3").unwrap();
    wait_for(&reports, |statuses| {
        statuses[before..].contains(&AutoUpdateStatus::Success)
    });
    drop(service);
    let after = statuses(&reports).split_off(before);
    assert!(
        after.contains(&AutoUpdateStatus::Success),
        "the later file: {after:?}"
    );
    let statuses: Vec<AutoUpdateStatus> = statuses(&reports)
        .into_iter()
        .filter(|status| !refreshed_nothing(*status))
        .collect();
    assert_eq!(
        statuses.first(),
        Some(&AutoUpdateStatus::UnknownError),
        "{statuses:?}"
    );
    let logged = take();
    assert_eq!(logged.len(), 1, "{logged:?}");
    assert!(
        logged[0].starts_with(&format!("{PANIC_RECORD} Error detail: {DATE_PANIC}")),
        "{logged:?}"
    );
}

/// What a callback was told, as whether a check started or ended and
/// whether it named the data file expected.
type Told = Arc<Mutex<Vec<(&'static str, bool)>>>;

/// Each check tells the callbacks added with `on_update_started` before
/// those added with `on_update_complete`, naming the same data file, as
/// .NET raises `CheckForUpdateStarted` before `CheckForUpdateComplete`. An
/// update from memory is not a check, and tells neither.
fn a_check_is_told_when_it_starts(dir: &Path) {
    let path = dir.join("started.dat");
    std::fs::write(&path, b"version 1").unwrap();
    let (_engine, shared) = engine(
        DataFileConfiguration::builder(&path)
            .automatic_updates_enabled(false)
            .build(),
        0,
    );
    let expected = data_file(&shared);
    let service = DataUpdateService::new();
    let told = Told::default();
    let started = Arc::clone(&told);
    let named = Arc::clone(&expected);
    service.on_update_started(move |report| {
        let named = Arc::ptr_eq(&report.data_file, &named);
        started.lock().unwrap().push(("started", named));
    });
    let complete = Arc::clone(&told);
    let named = Arc::clone(&expected);
    service.on_update_complete(move |report| {
        let named = Arc::ptr_eq(&report.data_file, &named);
        complete.lock().unwrap().push(("complete", named));
    });

    service.check_for_update(&shared, None).unwrap();
    service
        .update_from_memory(&shared, None, b"new data")
        .unwrap();
    drop(service);

    assert_eq!(
        *told.lock().unwrap(),
        [("started", true), ("complete", true)]
    );
    assert_eq!(take(), Vec::<String>::new(), "a check that starts");
}

/// The records logged since the last call are one refresh that failed,
/// starting with `applying` and naming the panic.
fn assert_panic_logged(route: &str, applying: &str) {
    let records = take();
    assert_eq!(records.len(), 1, "{route}: {records:?}");
    assert!(
        records[0].starts_with(applying) && records[0].contains(REFRESH_PANIC),
        "{route}: {records:?}"
    );
}

/// One test, so the records cannot come from another test running at the
/// same time.
#[test]
fn a_refresh_that_fails_is_logged_and_reported_as_a_failure() {
    let _ = log::set_logger(&LOGGER);
    log::set_max_level(log::LevelFilter::Warn);
    log::warn!("logger check");
    assert_eq!(take(), ["WARN logger check"]);

    let refused = applying(&Error::configuration(REFUSED).to_string());
    let dir = std::env::temp_dir().join(format!("fiftyone-refresh-failure-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    a_programmatic_update(&dir);
    a_refresh_that_fails_fewer_times_than_the_tries(&dir);
    a_download_that_cannot_be_decompressed(&dir);
    a_programmatic_update_of_a_registered_file(&dir);
    a_programmatic_update_of_data_in_memory();
    an_update_from_memory();
    the_update_on_start_up();
    a_scheduled_poll(&refused);
    a_watched_file(&dir);
    a_watched_file_that_is_not_newer(&dir);
    a_refresh_that_panics_in_a_poll();
    a_refresh_that_panics_after_a_change(&dir);
    a_check_of_a_watched_file_that_panics(&dir);
    a_check_is_told_when_it_starts(&dir);
    a_callback_that_panics_on_a_programmatic_check(&dir);

    let _ = std::fs::remove_dir_all(&dir);
}
