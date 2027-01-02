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

//! The data update service.
//!
//! The [`DataUpdateService`] keeps the data files of on-premise engines current.
//! It implements the four modes from the
//! [data-updates specification](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/features/data-updates.md):
//!
//! - **Update on startup.** When a data file whose configuration sets
//!   `update_on_startup` is registered, the service polls its update URL once,
//!   synchronously, so the engine starts with current data.
//! - **Automatic update via HTTP.** A background scheduler thread polls each
//!   file's update URL on its configured interval (offset by a random amount to
//!   stagger many instances), sending an `If-Modified-Since` header so the
//!   server can answer `304 Not Modified` cheaply. The first poll, and the
//!   first after a scheduled poll or [`DataUpdateService::check_for_update`]
//!   applies an update, waits instead for the next update date the data gives
//!   while that date is ahead.
//! - **Automatic update from file.** A [`notify`] file-system watcher refreshes
//!   the engine when the data file changes on disk. It runs on its own
//!   setting, whether automatic updates are on or off, and needs no licence
//!   key, because watching a file downloads nothing.
//! - **Programmatic update.** [`DataUpdateService::check_for_update`] triggers an
//!   immediate check on demand. It requests the update URL, whether automatic
//!   updates are on or off. With no update URL it refreshes the engine from
//!   the data file on disk when that file is newer, and sends no request. The
//!   Distributor's own URL with no license key counts as none.
//!   [`DataUpdateService::update_from_memory`] gives a memory data source its
//!   new data.
//!
//! A watched, checked or downloaded data file is loaded only when the date its
//! header gives for its publication is later than that of the data the engine
//! has loaded, as the engine reads it with
//! [`OnPremiseAspectEngine::published_from_file`]. A file that is not newer is
//! not loaded, and the check is reported as [`AutoUpdateStatus::NotNeeded`]. A
//! file's modification time and the `If-Modified-Since` header only save
//! reading a file that has not changed or downloading one that is not new.
//!
//! # Reporting
//!
//! Each check starts by telling the callbacks added with
//! [`DataUpdateService::on_update_started`], and ends by telling those added
//! with [`DataUpdateService::on_update_complete`] how it ended, as .NET's
//! `CheckForUpdateStarted` and `CheckForUpdateComplete` events do. A refresh
//! that fails or panics is reported as [`AutoUpdateStatus::RefreshFailed`],
//! never as success, and is logged at error level with the message the
//! specification's errors table gives, apart from a programmatic check,
//! which gives the error to its caller instead. A panic elsewhere in a
//! scheduled poll, or while a watched file is checked, is logged and reported
//! as [`AutoUpdateStatus::UnknownError`]. A refresh from the data file
//! is tried up to ten times, 200 milliseconds apart, before it fails, because
//! the file can still be held by whatever wrote it. The engine keeps the data
//! it had, and polling and watching go on. An update from memory reports and
//! logs nothing, and gives its result to the caller.
//!
//! # Products
//!
//! Licence keys can hold several products, such as a Device Detection data
//! file and an IP Intelligence data file. With no product configured, the
//! first request names none. When the server answers 300 (Multiple Choices)
//! with the URIs of the products the keys hold, the service sends the
//! request again, once, with the `Product` of the URI whose product is the
//! data file's, which the engine records after each load. When the engine
//! recorded none, the product is read from the header of the data file at
//! the configured location, with the reader its configuration names, at
//! start-up and later. A 300 that does not offer the product fails the
//! check, naming the products offered. With a product
//! configured, through [`crate::DataFileConfiguration::data_update_product`]
//! or a `Product` with a value in the update URL, every request asks for it,
//! and a 300 is an error as any other status is. The service's own HTTP
//! client follows up to 20 redirects, none from `https` to `http`, and never
//! a 300.
//!
//! # Threading
//!
//! The remote poll uses a blocking [`reqwest`] client on the service's own
//! background thread, so no async runtime is required. Engine refreshes happen
//! on that background thread (or the watcher's thread), and the engine's
//! `refresh` is required to be thread-safe with respect to concurrent `process`
//! calls, so request handling continues with minimal impact during a refresh.
//!
//! # Downloads
//!
//! A download is written beside the data file as it arrives, with its MD5
//! taken as it is read, then decompressed into a second file there that
//! replaces the data file with a rename. The memory a download needs does not
//! grow with the size of the file, the HTTP client's timeout limits each wait
//! for more of the response rather than the whole download, and both files are
//! removed when an update fails part way.
//!
//! # Scope of this baseline
//!
//! The service downloads, verifies, decompresses and applies updates, and runs
//! the scheduler and watcher. Two behaviors are deliberate baseline limitations,
//! noted inline: the publish timestamp is taken as the apply time rather than
//! parsed out of the data-file header (the engine supplies the true value today),
//! and a `429` response surfaces the server's `Retry-After` in the error but the
//! next poll still uses the configured interval rather than that delay.

use std::any::Any;
use std::collections::hash_map::RandomState;
use std::hash::{Hash, Hasher};
use std::io::{BufReader, BufWriter, ErrorKind, Read, Write};
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use fiftyone_pipeline_core::redact::redact_with;
use md5::{Digest, Md5};

use crate::data_file::AspectEngineDataFile;
use crate::data_update_status::{AutoUpdateStatus, DataUpdateError, DataUpdateResult};
use crate::on_premise_aspect_engine::OnPremiseAspectEngine;

/// One registered data file together with the engine that owns it.
struct Registration {
    /// Held weakly, so dropping the engine frees its data set and ends the
    /// registration.
    engine: Weak<dyn OnPremiseAspectEngine>,
    data_file: Arc<AspectEngineDataFile>,
    /// The next time the scheduler should poll this file's update URL.
    next_poll: Mutex<Option<Instant>>,
    /// The file-system watcher kept alive for this file, if watching is on.
    watcher: Mutex<Option<Box<dyn notify::Watcher + Send>>>,
}

impl Registration {
    /// The engine, unless it has been dropped.
    fn engine(&self) -> Option<Arc<dyn OnPremiseAspectEngine>> {
        self.engine.upgrade()
    }
}

/// How a check for an update of one data file ended, as the callbacks added
/// with [`DataUpdateService::on_update_complete`] are told.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct DataUpdateComplete {
    /// The data file checked.
    pub data_file: Arc<AspectEngineDataFile>,
    /// How the check ended. [`AutoUpdateStatus::is_ok`] is false for a
    /// check that failed.
    pub status: AutoUpdateStatus,
}

/// The data file a check for an update is starting on, as the callbacks
/// added with [`DataUpdateService::on_update_started`] are told.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct DataUpdateStarted {
    /// The data file being checked.
    pub data_file: Arc<AspectEngineDataFile>,
}

/// A callback told how each check ends.
type UpdateCallback = Arc<dyn Fn(&DataUpdateComplete) + Send + Sync>;

/// A callback told when each check starts.
type StartCallback = Arc<dyn Fn(&DataUpdateStarted) + Send + Sync>;

/// What a check does with a completion callback that panics.
#[derive(Clone, Copy)]
enum CallbackPanic {
    /// Log it, as update polling and the file watcher do.
    Log,
    /// Pass it to the caller, as a programmatic check and the update on
    /// start-up do.
    Raise,
}

/// The callbacks the service reports to. The file-system watchers share
/// them, as a watcher holds no reference to the service.
#[derive(Default)]
struct UpdateCallbacks {
    started: Mutex<Vec<StartCallback>>,
    complete: Mutex<Vec<UpdateCallback>>,
}

impl UpdateCallbacks {
    fn add(&self, callback: UpdateCallback) {
        self.complete
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(callback);
    }

    fn add_started(&self, callback: StartCallback) {
        self.started
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(callback);
    }

    /// Start a check for `engine` on `data_file` by logging it and telling
    /// every start callback, in the order they were added. A callback that
    /// panics is logged and the others are still told.
    fn start(&self, engine: &str, data_file: Option<&Arc<AspectEngineDataFile>>) {
        log::info!("Checking for update");
        let Some(data_file) = data_file else {
            return;
        };
        let callbacks = self
            .started
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if callbacks.is_empty() {
            return;
        }
        let report = DataUpdateStarted {
            data_file: Arc::clone(data_file),
        };
        for callback in callbacks {
            if let Err(panic) = catch_unwind(AssertUnwindSafe(|| callback(&report))) {
                log_callback_panic(engine, panic.as_ref());
            }
        }
    }

    /// End a check for `engine` that gave `result`. A refresh that failed is
    /// logged, then the callbacks are told, as [`Self::report`] tells them.
    fn finish(
        &self,
        engine: &str,
        data_file: Option<&Arc<AspectEngineDataFile>>,
        result: &DataUpdateResult,
        on_panic: CallbackPanic,
    ) {
        if let Err(error) = result {
            if error.status == AutoUpdateStatus::RefreshFailed {
                log_check_failed(error);
            }
        }
        self.report(engine, data_file, result, on_panic);
    }

    /// Tell every callback, in the order they were added, that a check for
    /// `engine` gave `result`, when the check had a data file. A callback
    /// that panics is logged or passed to the caller, as `on_panic` says, and
    /// the callbacks after it are not called.
    fn report(
        &self,
        engine: &str,
        data_file: Option<&Arc<AspectEngineDataFile>>,
        result: &DataUpdateResult,
        on_panic: CallbackPanic,
    ) {
        let Some(data_file) = data_file else {
            return;
        };
        let callbacks = self
            .complete
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if callbacks.is_empty() {
            return;
        }
        let report = DataUpdateComplete {
            data_file: Arc::clone(data_file),
            status: match result {
                Ok(status) => *status,
                Err(error) => error.status,
            },
        };
        for callback in callbacks {
            if let Err(panic) = catch_unwind(AssertUnwindSafe(|| callback(&report))) {
                match on_panic {
                    CallbackPanic::Log => log_callback_panic(engine, panic.as_ref()),
                    CallbackPanic::Raise => resume_unwind(panic),
                }
                return;
            }
        }
    }
}

/// Log an update callback for `engine` that panicked, with the message the
/// errors table gives for an error of any other kind.
fn log_callback_panic(engine: &str, panic: &(dyn Any + Send)) {
    log::error!(
        "An unhandled error occurred while checking for automatic updates for engine \
         '{engine}'. Error detail: {}",
        panic_message(panic)
    );
}

/// How many times a refresh from the data file is tried before the update
/// fails, because the file can still be held by whatever wrote it.
const REFRESH_TRIES: u32 = 10;

/// How long to wait after a refresh from the data file fails before the next
/// try.
const REFRESH_RETRY_DELAY_MILLISECONDS: u64 = 200;

/// How long the file system watcher waits for a changed data file to open
/// for reading before it gives up, because whatever writes the file can
/// still hold it.
const WATCHED_FILE_OPEN_LIMIT_MINUTES: u64 = 10;

/// How long the file system watcher waits between tries to open a changed
/// data file.
const WATCHED_FILE_OPEN_RETRY_MILLISECONDS: u64 = 500;

/// Whether the file at `path` opens for reading, trying every `retry` until
/// `limit` has passed. Gives up as soon as `stop` answers true, so a
/// shutdown does not wait the limit out, as the download and decompress
/// paths do with the same kind of closure.
fn wait_until_readable(
    path: &Path,
    limit: Duration,
    retry: Duration,
    stop: &dyn Fn() -> bool,
) -> bool {
    let until = Instant::now() + limit;
    loop {
        if std::fs::File::open(path).is_ok() {
            return true;
        }
        if stop() || Instant::now() >= until {
            return false;
        }
        std::thread::sleep(retry);
    }
}

/// Run an engine's refresh, giving the cause of a refresh that fails or
/// panics as text, so a panic in a refresh is reported like a failure and
/// never ends the thread that made the check.
fn try_refresh(refresh: impl FnOnce() -> fiftyone_pipeline_core::Result<()>) -> Result<(), String> {
    match catch_unwind(AssertUnwindSafe(refresh)) {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => Err(error.to_string()),
        Err(panic) => Err(format!(
            "the refresh panicked: {}",
            panic_message(panic.as_ref())
        )),
    }
}

/// Make a check the service starts itself for `data_file`, whose engine
/// `engine` names. A panic gives [`AutoUpdateStatus::UnknownError`].
fn guarded_check(
    engine: &str,
    data_file: &AspectEngineDataFile,
    check: impl FnOnce() -> DataUpdateResult,
) -> DataUpdateResult {
    catch_unwind(AssertUnwindSafe(check)).unwrap_or_else(|panic| {
        let config = data_file.configuration();
        let cause = redact_with(
            panic_message(panic.as_ref()),
            &config.data_update_license_keys,
        );
        Err(unhandled_error(engine, cause))
    })
}

/// Refresh an engine from data held in memory, once, giving a refresh that
/// fails or panics as [`AutoUpdateStatus::RefreshFailed`].
fn guarded_refresh(
    engine_type: &str,
    refresh: impl FnOnce() -> fiftyone_pipeline_core::Result<()>,
) -> Result<(), DataUpdateError> {
    try_refresh(refresh).map_err(|cause| {
        DataUpdateError::new(
            AutoUpdateStatus::RefreshFailed,
            format!(
                "An error occurred when applying a data update to engine '{engine_type}'. \
                 Error detail: {cause}"
            ),
        )
    })
}

/// Refresh an engine from its data file, trying up to [`REFRESH_TRIES`] times
/// with [`REFRESH_RETRY_DELAY_MILLISECONDS`] between tries, and giving a
/// refresh whose last try fails or panics as
/// [`AutoUpdateStatus::RefreshFailed`], with the number of tries made.
fn guarded_refresh_from_file(
    engine_type: &str,
    refresh: impl Fn() -> fiftyone_pipeline_core::Result<()>,
) -> Result<(), DataUpdateError> {
    let mut tries = 0;
    loop {
        tries += 1;
        match try_refresh(&refresh) {
            Ok(()) => return Ok(()),
            Err(cause) if tries >= REFRESH_TRIES => {
                return Err(DataUpdateError::new(
                    AutoUpdateStatus::RefreshFailed,
                    format!(
                        "An error occurred when applying a data update to engine \
                         '{engine_type}' after {tries} tries. Error detail: {cause}"
                    ),
                ))
            }
            Err(_) => std::thread::sleep(Duration::from_millis(REFRESH_RETRY_DELAY_MILLISECONDS)),
        }
    }
}

/// The message a panic carries, when it is text.
fn panic_message(panic: &(dyn Any + Send)) -> &str {
    panic
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| panic.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("a panic with no message")
}

/// The clock the scheduled polls are timed by, which is the machine's own.
/// The crate's own tests can stop it and move it on.
#[derive(Default)]
struct Clock {
    /// The time a test has stopped the clock at.
    #[cfg(test)]
    stopped: Mutex<Option<(Instant, DateTime<Utc>)>>,
}

impl Clock {
    /// The time now, as polls are timed and as dates are given.
    fn read(&self) -> (Instant, DateTime<Utc>) {
        #[cfg(test)]
        if let Some(stopped) = *self.stopped.lock().unwrap() {
            return stopped;
        }
        (Instant::now(), Utc::now())
    }

    /// The time now, as polls are timed.
    fn now(&self) -> Instant {
        self.read().0
    }
}

/// What the scheduler waits on, under the lock its condition variable uses.
#[derive(Default)]
struct SchedulerState {
    /// True once shutdown has been requested.
    shutting_down: bool,
    /// True when a registration was added or a scheduled poll moved since
    /// the scheduler's round began. A wake sent while a round runs finds no
    /// thread waiting, so this keeps it for the wait that follows the round.
    woken: bool,
}

/// The shared inner state of the service, behind one lock plus a condition
/// variable the scheduler waits on.
struct Inner {
    registrations: Mutex<Vec<Arc<Registration>>>,
    /// Signalled to wake the scheduler when a registration is added, a
    /// scheduled poll moves, or the service is shutting down.
    wake: Condvar,
    /// Whether the scheduler has been woken or asked to shut down.
    state: Mutex<SchedulerState>,
    callbacks: Arc<UpdateCallbacks>,
    clock: Clock,
}

impl Inner {
    /// No registrations, and a scheduler neither woken nor shutting down.
    fn new() -> Inner {
        Inner {
            registrations: Mutex::new(Vec::new()),
            wake: Condvar::new(),
            state: Mutex::new(SchedulerState::default()),
            callbacks: Arc::default(),
            clock: Clock::default(),
        }
    }

    /// True once the service has been dropped. Read by the long waits, so
    /// that none of them holds a shutdown up.
    fn shutting_down(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .shutting_down
    }

    /// Wake the scheduler, at once if it is waiting, or as soon as its round
    /// ends if it is running one.
    fn wake_scheduler(&self) {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).woken = true;
        self.wake.notify_all();
    }

    /// The registrations whose engines are still alive, after removing the
    /// others. A removed registration is dropped after the lock is released,
    /// which stops its watcher.
    fn live_registrations(&self) -> Vec<Arc<Registration>> {
        let mut ended = Vec::new();
        let live = {
            let mut registrations = self.registrations.lock().unwrap_or_else(|e| e.into_inner());
            registrations.retain(|registration| {
                let alive = registration.engine.strong_count() > 0;
                if !alive {
                    ended.push(Arc::clone(registration));
                }
                alive
            });
            registrations.clone()
        };
        drop(ended);
        live
    }
}

/// Keeps on-premise engine data files current.
///
/// Construct one with [`DataUpdateService::new`], then register each data file
/// with [`DataUpdateService::register`]. The background scheduler starts on the
/// first registration. Dropping the service stops the scheduler and releases the
/// watchers.
///
/// The service holds each engine weakly, as a .NET engine unregisters its data
/// files when it is disposed. Dropping an engine, or the pipeline holding it,
/// frees its data set and ends its registration, so the caller keeps the
/// engine for as long as it is to be updated.
pub struct DataUpdateService {
    inner: Arc<Inner>,
    client: reqwest::blocking::Client,
    scheduler: Mutex<Option<JoinHandle<()>>>,
}

impl std::fmt::Debug for DataUpdateService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DataUpdateService")
            .field("registered", &self.registered_count())
            .finish_non_exhaustive()
    }
}

impl DataUpdateService {
    /// Create a new data update service with a default HTTP client.
    ///
    /// The client follows up to 20 redirects, none from an `https` address
    /// to an `http` one, and never a 300.
    ///
    /// # Panics
    ///
    /// Panics where `reqwest` cannot build a client, as
    /// `reqwest::blocking::Client::new` does.
    pub fn new() -> Self {
        let client = reqwest::blocking::Client::builder()
            .redirect(redirect_policy())
            .referer(false)
            .build()
            .expect("an HTTP client can be built");
        DataUpdateService::with_client(client)
    }

    /// Create a service using a caller-supplied blocking HTTP client, for
    /// example one configured with a proxy or custom timeout. The client's
    /// own redirect policy applies. A client that follows a 300 by itself is
    /// to be set not to, as the data update service chooses the product.
    ///
    /// To have the service build the client, see
    /// [`Self::with_client_builder`].
    pub fn with_client(client: reqwest::blocking::Client) -> Self {
        DataUpdateService {
            inner: Arc::new(Inner::new()),
            client,
            scheduler: Mutex::new(None),
        }
    }

    /// Create a service using an HTTP client built from `builder`, for
    /// example one configured with a proxy or custom timeout.
    ///
    /// The settings the service needs for its own requests replace the
    /// builder's. The builder's proxy, timeouts, TLS settings, and default
    /// headers are kept. An error is returned when the client cannot be built.
    pub fn with_client_builder(
        builder: reqwest::blocking::ClientBuilder,
    ) -> Result<Self, reqwest::Error> {
        let client = builder.redirect(redirect_policy()).referer(false).build()?;
        Ok(DataUpdateService::with_client(client))
    }

    /// Add a callback to be told how each check for an update ends.
    ///
    /// Every callback is told once for each check, being the update on
    /// start-up, each scheduled poll, each change to a watched file, and each
    /// call to [`Self::check_for_update`] for a data file the engine has. A
    /// call to [`Self::update_from_memory`] is not reported. A change that
    /// leaves the watched file no newer than the one last applied, or holding
    /// data published no later than the data in use, is reported as
    /// [`AutoUpdateStatus::NotNeeded`], as is a download of data published no
    /// later than the data in use, and a further change event for a
    /// write already tried as [`AutoUpdateStatus::InProgress`], as .NET
    /// reports an event that waited while another was applied. A refresh that
    /// fails or panics is
    /// reported as [`AutoUpdateStatus::RefreshFailed`] and the engine keeps
    /// the data it had. Add callbacks before registering, so they hear the
    /// update on start-up.
    ///
    /// A callback runs on the thread that made the check, which is the
    /// service's own thread for a scheduled poll and the watcher's for a
    /// file change, so one that blocks delays the checks after it. The
    /// callbacks after one that panics are not called. On a scheduled poll
    /// or a file change the panic is logged, and on the update on start-up
    /// or a call to [`Self::check_for_update`] it passes to the caller, as
    /// .NET passes on an exception a handler raises.
    pub fn on_update_complete(
        &self,
        callback: impl Fn(&DataUpdateComplete) + Send + Sync + 'static,
    ) {
        self.inner.callbacks.add(Arc::new(callback));
    }

    /// Add a callback to be told when each check for an update starts.
    ///
    /// Every callback is told once at the start of each check that
    /// [`Self::on_update_complete`] reports, before those callbacks are told
    /// how it ended, as .NET's `CheckForUpdateStarted` event is raised. It
    /// runs on the thread that makes the check, as those callbacks do, and
    /// one that panics is logged and the others are still told.
    pub fn on_update_started(&self, callback: impl Fn(&DataUpdateStarted) + Send + Sync + 'static) {
        self.inner.callbacks.add_started(Arc::new(callback));
    }

    /// Register a data file for automatic updates on behalf of its engine.
    ///
    /// This applies the four modes described on the module:
    ///
    /// - If the configuration sets `update_on_startup`, a synchronous remote
    ///   poll runs now and its result is returned. A failed startup update is
    ///   returned as an error so the caller can decide whether to proceed.
    /// - If `file_system_watcher_enabled` is on and the file has a path, a
    ///   watcher is installed, whether `automatic_updates_enabled` is on or
    ///   off, as the specification says.
    /// - The file is added to the scheduler's list so it is polled on its
    ///   interval (when `automatic_updates_enabled`).
    ///
    /// Returns the status of the startup poll, or [`AutoUpdateStatus::NotNeeded`]
    /// when no startup poll was requested. A failed startup poll leaves the
    /// engine on the data it loaded, as the specification says. It is
    /// returned as an error and not logged, as the errors table says of the
    /// update on start-up, and the file is registered all the same, so the
    /// updates that follow still run.
    ///
    /// The registration lasts as long as the caller keeps `engine`. Given the
    /// only reference, the engine is dropped as this returns, so nothing is
    /// registered, polled, watched or scheduled. That is logged as a warning
    /// and [`AutoUpdateStatus::NotNeeded`] is returned.
    pub fn register(
        &self,
        engine: Arc<dyn OnPremiseAspectEngine>,
        data_file: Arc<AspectEngineDataFile>,
    ) -> DataUpdateResult {
        if Arc::strong_count(&engine) == 1 {
            log::warn!(
                "The data file for {} will not be updated, because the data update \
                 service was given the only reference to its engine, which is dropped \
                 when registration ends. Keep a reference to the engine for as long as \
                 it is to be updated.",
                engine.data_key()
            );
            return Ok(AutoUpdateStatus::NotNeeded);
        }
        let config = data_file.configuration();
        let already_registered = data_file.is_registered();
        data_file.set_registered(true);
        self.inner.live_registrations();

        // The file as it is now is the one the engine loaded, so only a later
        // change is newer, for the watcher and for a programmatic check.
        if data_file.last_applied_modified().is_none() {
            if let Some(modified) = data_file.data_file_path().and_then(file_modified_time) {
                data_file.set_last_applied_modified(modified);
            }
        }

        let registration = Arc::new(Registration {
            engine: Arc::downgrade(&engine),
            data_file: Arc::clone(&data_file),
            next_poll: Mutex::new(None),
            watcher: Mutex::new(None),
        });

        let mut startup = Ok(AutoUpdateStatus::NotNeeded);

        // Update on startup: poll once, synchronously. A failure leaves the
        // engine on the data it loaded, so the file is still registered for
        // the updates that follow. The failure goes to the caller and is not
        // logged, as the errors table says of the update on start-up.
        if config.update_on_startup && !already_registered {
            log::info!("Updating on start-up");
            self.inner
                .callbacks
                .start(engine.engine_type_name(), Some(&data_file));
            startup =
                self.check_for_update_from_url(&registration, data_file.formatted_update_url());
            self.inner.callbacks.report(
                engine.engine_type_name(),
                Some(&data_file),
                &startup,
                CallbackPanic::Raise,
            );
        }

        // Install the file-system watcher if requested. It runs on its own
        // setting, whatever automatic updates are.
        if config.file_system_watcher_enabled && data_file.data_file_path().is_some() {
            self.install_watcher(&registration);
        }

        // Schedule the first poll if automatic updates are enabled.
        if config.automatic_updates_enabled {
            let due = Self::poll_due(&self.inner.clock, &data_file);
            *registration
                .next_poll
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(due);
        }

        {
            let mut regs = self
                .inner
                .registrations
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            regs.push(registration);
        }
        self.ensure_scheduler();
        self.inner.wake_scheduler();

        startup
    }

    /// Trigger an immediate update check for the engine's data file matching
    /// `data_file_identifier`.
    ///
    /// This is the programmatic-update entry point. If the file has an update
    /// URL, that URL is requested immediately, whether automatic updates are
    /// on or off, and the file on disk isn't looked at. The Distributor's own
    /// URL, [`DISTRIBUTOR_URL`](crate::DISTRIBUTOR_URL), counts as no update
    /// URL while no license key is set, because the Distributor serves nothing
    /// without one. Another URL needs no key.
    ///
    /// With no update URL, if the file has a path on disk, the engine is
    /// refreshed from that file when it is newer than the one last applied,
    /// or than the one the engine was built from when the file is registered,
    /// and holds data published later than the data in use, and no request
    /// is sent. A memory data source with no update URL needs no update, and
    /// [`Self::update_from_memory`] gives such a source its new data. A
    /// single-file engine ignores the identifier.
    ///
    /// The check is reported to the callbacks, as
    /// [`Self::on_update_complete`] says, and a failure is given to the
    /// caller and not logged. An engine with no data file for the identifier
    /// gives [`AutoUpdateStatus::NoConfiguration`] and reports nothing.
    ///
    /// When the check applies new data to a registered file whose updates are
    /// scheduled, the next scheduled poll waits for the next update date the
    /// new data gives, as it does after a scheduled poll applies new data.
    pub fn check_for_update(
        &self,
        engine: &Arc<dyn OnPremiseAspectEngine>,
        data_file_identifier: Option<&str>,
    ) -> DataUpdateResult {
        let registration = self.find_registration(engine, data_file_identifier);
        let registration = match registration {
            Some(r) => r,
            None => {
                // Not registered: act directly on the engine's metadata.
                let data_file = engine.data_file_meta_data(data_file_identifier).cloned();
                match data_file {
                    Some(data_file) => Arc::new(Registration {
                        engine: Arc::downgrade(engine),
                        data_file,
                        next_poll: Mutex::new(None),
                        watcher: Mutex::new(None),
                    }),
                    None => return Ok(AutoUpdateStatus::NoConfiguration),
                }
            }
        };

        self.inner
            .callbacks
            .start(engine.engine_type_name(), Some(&registration.data_file));
        // The update URL is requested whether automatic updates are on or
        // off. With none, a data file on disk is refreshed from that file, and
        // a memory data source, which has no file, needs no update.
        let data_file = &registration.data_file;
        let url = data_file
            .formatted_update_url()
            .filter(|url| !needs_license_key(url));
        let result = if let Some(url) = url {
            self.check_for_update_from_url(&registration, Some(url))
        } else if let Some(path) = data_file.data_file_path() {
            Self::refresh_if_newer(engine, data_file, path)
        } else {
            Ok(AutoUpdateStatus::NotNeeded)
        };
        if matches!(result, Ok(AutoUpdateStatus::Success)) {
            self.reschedule_after_update(&registration);
        }
        self.inner.callbacks.report(
            engine.engine_type_name(),
            Some(&registration.data_file),
            &result,
            CallbackPanic::Raise,
        );
        result
    }

    /// Apply an in-memory data update to the engine's matching data file.
    ///
    /// This is the memory data-source programmatic-update path. The bytes are
    /// handed straight to the engine's
    /// [`OnPremiseAspectEngine::refresh_from_memory`]. The result goes to the
    /// caller alone, so nothing is reported to the callbacks and a failure
    /// is not logged.
    pub fn update_from_memory(
        &self,
        engine: &Arc<dyn OnPremiseAspectEngine>,
        data_file_identifier: Option<&str>,
        data: &[u8],
    ) -> DataUpdateResult {
        guarded_refresh(engine.engine_type_name(), || {
            engine.refresh_from_memory(data_file_identifier, data)
        })
        .map(|()| AutoUpdateStatus::Success)
    }

    /// The number of data files currently registered, whose engines have
    /// not been dropped.
    pub fn registered_count(&self) -> usize {
        self.inner.live_registrations().len()
    }

    // ----- internal -----

    /// When the next scheduled poll for a file is due, at registration and
    /// once an update has been applied. While the time the engine expects
    /// new data is still ahead, that time plus a random delay, otherwise one
    /// polling interval plus a random delay.
    fn poll_due(clock: &Clock, data_file: &AspectEngineDataFile) -> Instant {
        let (now, today) = clock.read();
        if let Some(available) = data_file.update_available_time() {
            if available > today {
                // Wait until the engine expects new data to be published, then
                // apply randomisation.
                let wait = (available - today)
                    .to_std()
                    .unwrap_or_else(|_| Duration::from_secs(0));
                return now
                    + wait
                    + Self::randomisation(data_file.configuration().max_randomisation_seconds);
            }
        }
        now + Self::poll_interval(data_file)
    }

    /// The polling interval for a file plus a random delay of up to its
    /// maximum randomisation, as each poll waits.
    fn poll_interval(data_file: &AspectEngineDataFile) -> Duration {
        let config = data_file.configuration();
        Duration::from_secs(config.polling_interval_seconds)
            + Self::randomisation(config.max_randomisation_seconds)
    }

    /// A random delay between zero and `max_seconds`, so instances that start
    /// together poll at different times.
    ///
    /// Each `RandomState` has its own keys, which the standard library draws
    /// from the operating system, so the delay differs between calls and
    /// between processes without a random number generator dependency.
    fn randomisation(max_seconds: u64) -> Duration {
        if max_seconds == 0 {
            return Duration::from_secs(0);
        }
        let mut hasher = std::hash::BuildHasher::build_hasher(&RandomState::new());
        std::time::SystemTime::now().hash(&mut hasher);
        Duration::from_secs(hasher.finish() % max_seconds)
    }

    /// After an update has been applied, take the next scheduled poll from
    /// the dates the new data gives, and wake the scheduler so it sleeps
    /// until then. A file with no scheduled poll keeps none.
    fn reschedule_after_update(&self, registration: &Registration) {
        {
            let mut next_poll = registration
                .next_poll
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if next_poll.is_none() {
                return;
            }
            *next_poll = Some(Self::poll_due(&self.inner.clock, &registration.data_file));
        }
        self.inner.wake_scheduler();
    }

    /// Find the registration for an engine's data file, by identity and
    /// identifier.
    fn find_registration(
        &self,
        engine: &Arc<dyn OnPremiseAspectEngine>,
        data_file_identifier: Option<&str>,
    ) -> Option<Arc<Registration>> {
        self.inner.live_registrations().into_iter().find(|r| {
            std::ptr::addr_eq(r.engine.as_ptr(), Arc::as_ptr(engine))
                && match data_file_identifier {
                    Some(id) => r.data_file.identifier() == id,
                    None => true,
                }
        })
    }

    /// Install a file-system watcher that refreshes the engine when the data
    /// file changes on disk.
    ///
    /// The registration owns the watcher, so the callback holds the engine
    /// weakly and the data file, never the registration. A watcher is then
    /// only ever dropped by a thread that is not its own, which macOS needs,
    /// because dropping one waits for its callback to finish.
    fn install_watcher(&self, registration: &Arc<Registration>) {
        use notify::{RecursiveMode, Watcher};

        let path = match registration.data_file.data_file_path() {
            Some(p) => p.to_path_buf(),
            None => return,
        };
        log::info!("Creating file system watcher");
        let file_name = path.file_name().map(ToOwned::to_owned);

        let engine = Weak::clone(&registration.engine);
        let data_file = Arc::clone(&registration.data_file);
        let callbacks = Arc::clone(&self.inner.callbacks);
        // Held weakly, because the service owns the registration that owns
        // this watcher, so a strong handle here would keep the service
        // alive for ever. A service already gone ends the wait too.
        let service = Arc::downgrade(&self.inner);
        let watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            let Ok(event) = res else {
                return;
            };
            // The watch is on the folder, so skip events for other files in it.
            let names_the_file = event
                .paths
                .iter()
                .any(|changed| changed.file_name() == file_name.as_deref());
            if names_the_file && (event.kind.is_modify() || event.kind.is_create()) {
                let stop = || {
                    service
                        .upgrade()
                        .is_none_or(|service| service.shutting_down())
                };
                ServiceHandle::on_file_changed(&engine, &data_file, &callbacks, &stop);
            }
        });

        if let Ok(mut watcher) = watcher {
            // Watch the file's parent directory non-recursively, which is the
            // portable way to catch atomic replace-by-rename updates.
            if watcher
                .watch(watched_folder(&path), RecursiveMode::NonRecursive)
                .is_ok()
            {
                *registration
                    .watcher
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = Some(Box::new(watcher));
            }
        }
    }

    /// Poll the remote update URL for a registration and apply any update.
    fn check_for_update_from_url(
        &self,
        registration: &Arc<Registration>,
        formatted_url: Option<String>,
    ) -> DataUpdateResult {
        let handle = ServiceHandle {
            client: self.client.clone(),
            inner: Arc::clone(&self.inner),
        };
        handle.check_for_update_from_url(registration, formatted_url)
    }

    /// Refresh `engine` from the file at `path` when it is newer than the one
    /// last applied and holds data published later than the data in use. A
    /// file that is gone, or no newer, needs no update. A refresh that fails
    /// records nothing, so the caller can try again.
    fn refresh_if_newer(
        engine: &Arc<dyn OnPremiseAspectEngine>,
        data_file: &AspectEngineDataFile,
        path: &Path,
    ) -> DataUpdateResult {
        let Some(modified) = file_modified_time(path) else {
            return Ok(AutoUpdateStatus::NotNeeded);
        };
        if matches!(data_file.last_applied_modified(), Some(last) if modified <= last) {
            return Ok(AutoUpdateStatus::NotNeeded);
        }
        if !published_later(engine, data_file, path) {
            return Ok(AutoUpdateStatus::NotNeeded);
        }
        log::info!(
            "Attempting to refresh Engine '{}' with new data",
            engine.engine_type_name()
        );
        guarded_refresh_from_file(engine.engine_type_name(), || {
            engine.refresh(Some(data_file.identifier()))
        })?;
        data_file.set_last_applied_modified(modified);
        Ok(AutoUpdateStatus::Success)
    }

    /// Start the background scheduler thread if it is not already running.
    fn ensure_scheduler(&self) {
        let mut scheduler = self.scheduler.lock().unwrap_or_else(|e| e.into_inner());
        if scheduler.is_some() {
            return;
        }
        let handle = ServiceHandle {
            client: self.client.clone(),
            inner: Arc::clone(&self.inner),
        };
        let join = std::thread::Builder::new()
            .name("fiftyone-data-update".to_owned())
            .spawn(move || handle.run_scheduler())
            .ok();
        *scheduler = join;
    }
}

impl Default for DataUpdateService {
    fn default() -> Self {
        DataUpdateService::new()
    }
}

impl Drop for DataUpdateService {
    fn drop(&mut self) {
        self.inner
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .shutting_down = true;
        self.inner.wake.notify_all();
        if let Some(handle) = self
            .scheduler
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            // Best-effort join: the scheduler wakes on the condvar and exits.
            let _ = handle.join();
        }
    }
}

/// A cheap, cloneable handle to the parts of the service the background threads
/// need, so closures and the scheduler do not borrow the service itself.
#[derive(Clone)]
struct ServiceHandle {
    client: reqwest::blocking::Client,
    inner: Arc<Inner>,
}

impl ServiceHandle {
    /// The scheduler loop, which runs the polls that are due, then sleeps
    /// until the next one is due or a registration or a moved poll wakes
    /// it. A wake that comes during a round starts the next round at once.
    /// Exits when the service is dropped.
    fn run_scheduler(self) {
        loop {
            {
                let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
                if state.shutting_down {
                    return;
                }
                // The round reads every registration and poll afresh, so it
                // answers any wake sent before it begins.
                state.woken = false;
            }

            let wait = self.run_due_polls();

            let state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
            let _unused = self
                .inner
                .wake
                .wait_timeout_while(state, wait, |state| !state.woken && !state.shutting_down)
                .unwrap_or_else(|e| e.into_inner());
        }
    }

    /// Run every poll that is currently due and return how long to sleep before
    /// the next one. Polls run one after another, so the time is read again
    /// for each file and after each poll. The earliest next poll is kept
    /// through the round and the sleep counted from the end of the round, so
    /// a slow poll does not delay a file seen before it.
    fn run_due_polls(&self) -> Duration {
        let registrations = self.inner.live_registrations();

        let mut earliest: Option<Instant> = None;

        for registration in registrations {
            let now = self.inner.clock.now();
            if !registration.data_file.automatic_updates_enabled() {
                continue;
            }
            let due = {
                *registration
                    .next_poll
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
            };
            let due = match due {
                Some(d) => d,
                None => continue,
            };

            if due <= now {
                // Poll now, keeping the engine for the poll. A failure is
                // logged, and the next interval retries.
                let Some(engine) = registration.engine() else {
                    continue;
                };
                self.inner
                    .callbacks
                    .start(engine.engine_type_name(), Some(&registration.data_file));
                let result = self.scheduled_check(&registration, engine.engine_type_name());
                let applied = matches!(result, Ok(AutoUpdateStatus::Success));
                log_check(&result);
                self.inner.callbacks.finish(
                    engine.engine_type_name(),
                    Some(&registration.data_file),
                    &result,
                    CallbackPanic::Log,
                );
                // Once new data is in use, the next poll waits for the next
                // update date that data gives, as at registration. A poll
                // that applied nothing tries again one interval after it
                // ended.
                let next = if applied {
                    DataUpdateService::poll_due(&self.inner.clock, &registration.data_file)
                } else {
                    self.inner.clock.now()
                        + DataUpdateService::poll_interval(&registration.data_file)
                };
                *registration
                    .next_poll
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = Some(next);
                earliest = Some(earliest.map_or(next, |e| e.min(next)));
            } else {
                earliest = Some(earliest.map_or(due, |e| e.min(due)));
            }
        }

        sleep_until(earliest, self.inner.clock.now())
    }

    /// Make a scheduled poll for `registration`, whose engine `engine` names,
    /// and give how it ended.
    fn scheduled_check(&self, registration: &Arc<Registration>, engine: &str) -> DataUpdateResult {
        guarded_check(engine, &registration.data_file, || {
            let formatted_url = registration.data_file.formatted_update_url();
            self.check_for_update_from_url(registration, formatted_url)
        })
    }

    /// Handle a file-system-watcher event, telling the callbacks when the
    /// check starts and how it ended, as .NET reports every event. The
    /// engine is refreshed from disk only when the file is newer than the one
    /// last applied. A file whose refresh fails is not tried again, and a
    /// file written after it is.
    fn on_file_changed(
        engine: &Weak<dyn OnPremiseAspectEngine>,
        data_file: &Arc<AspectEngineDataFile>,
        callbacks: &UpdateCallbacks,
        stop: &dyn Fn() -> bool,
    ) {
        let Some(engine) = engine.upgrade() else {
            // With its engine gone the watcher belongs to no registered data
            // file, so the event has nothing to do, as .NET reports it.
            let name = data_file.identifier();
            callbacks.start(name, Some(data_file));
            let result = Ok(AutoUpdateStatus::InProgress);
            callbacks.report(name, Some(data_file), &result, CallbackPanic::Log);
            return;
        };
        let name = engine.engine_type_name();
        callbacks.start(name, Some(data_file));
        let result = guarded_check(name, data_file, || {
            Self::refresh_from_watched_file(&engine, data_file, stop)
        });
        log_check(&result);
        callbacks.finish(name, Some(data_file), &result, CallbackPanic::Log);
    }

    /// Refresh `engine` from its watched data file when the file is newer
    /// than the one last applied. A file that is gone, or no newer, needs no
    /// update, as in .NET, where a missing file's write time is the earliest
    /// there is, and so does one that holds data published no later than the
    /// data in use. A further event for a write that an earlier event took, as
    /// when one write raises several events, waited while that write was
    /// tried and has nothing left to do, so it is in progress, as in .NET.
    /// A newer file is refreshed from once it opens for reading, because
    /// whatever writes it can still hold it, and one that does not open
    /// within ten minutes gives [`AutoUpdateStatus::Timeout`], which is not
    /// logged. The file is recorded as applied only once its refresh works,
    /// so a file the watcher could not apply is still newer than the data
    /// the engine has when a programmatic check looks.
    fn refresh_from_watched_file(
        engine: &Arc<dyn OnPremiseAspectEngine>,
        data_file: &AspectEngineDataFile,
        stop: &dyn Fn() -> bool,
    ) -> DataUpdateResult {
        Self::refresh_from_watched_file_within(
            engine,
            data_file,
            stop,
            Duration::from_secs(WATCHED_FILE_OPEN_LIMIT_MINUTES * 60),
            Duration::from_millis(WATCHED_FILE_OPEN_RETRY_MILLISECONDS),
        )
    }

    /// As [`Self::refresh_from_watched_file`], waiting up to `limit` for the
    /// file to open and `retry` between tries, so a test can reach the
    /// timeout and the shutdown paths in a short time.
    fn refresh_from_watched_file_within(
        engine: &Arc<dyn OnPremiseAspectEngine>,
        data_file: &AspectEngineDataFile,
        stop: &dyn Fn() -> bool,
        limit: Duration,
        retry: Duration,
    ) -> DataUpdateResult {
        let Some(path) = data_file.data_file_path() else {
            return Ok(AutoUpdateStatus::NotNeeded);
        };
        let Some(modified) = file_modified_time(path) else {
            return Ok(AutoUpdateStatus::NotNeeded);
        };
        if data_file.last_watched_modified() == Some(modified) {
            return Ok(AutoUpdateStatus::InProgress);
        }
        if matches!(data_file.last_applied_modified(), Some(last) if modified <= last) {
            return Ok(AutoUpdateStatus::NotNeeded);
        }
        data_file.set_last_watched_modified(modified);
        if !wait_until_readable(path, limit, retry, stop) {
            // A wait the shutdown ended applied no update, and is not a
            // timeout, because the limit did not pass.
            return Ok(if stop() {
                AutoUpdateStatus::NotNeeded
            } else {
                AutoUpdateStatus::Timeout
            });
        }
        if !published_later(engine, data_file, path) {
            return Ok(AutoUpdateStatus::NotNeeded);
        }
        log::info!(
            "Attempting to refresh Engine '{}' with new data",
            engine.engine_type_name()
        );
        guarded_refresh_from_file(engine.engine_type_name(), || {
            engine.refresh(Some(data_file.identifier()))
        })?;
        data_file.set_last_applied_modified(modified);
        Ok(AutoUpdateStatus::Success)
    }

    /// True once the service has been dropped.
    fn shutting_down(&self) -> bool {
        self.inner.shutting_down()
    }

    /// Poll the remote update URL, verify, decompress, write and refresh.
    ///
    /// Every failing exit comes through here, so no error leaves the service
    /// carrying the data file's licence keys in full, however the poll failed.
    /// A key the message names shows only its last 4 characters.
    fn check_for_update_from_url(
        &self,
        registration: &Arc<Registration>,
        formatted_url: Option<String>,
    ) -> DataUpdateResult {
        let keys = &registration
            .data_file
            .configuration()
            .data_update_license_keys;
        self.poll_update_url(registration, formatted_url)
            .map_err(|mut error| {
                error.message = redact_with(&error.message, keys).into_owned();
                error
            })
    }

    /// Poll the remote update URL, verify, decompress, write and refresh.
    /// `formatted_url` is the URL as the formatter gives it. With none, or an
    /// engine that has been dropped, there is no update to make.
    fn poll_update_url(
        &self,
        registration: &Arc<Registration>,
        formatted_url: Option<String>,
    ) -> DataUpdateResult {
        let data_file = &registration.data_file;
        let config = data_file.configuration();
        let (Some(url), Some(formatted_url)) = (data_file.data_update_url(), formatted_url) else {
            return Ok(AutoUpdateStatus::NotNeeded);
        };
        let Some(engine) = registration.engine() else {
            return Ok(AutoUpdateStatus::NotNeeded);
        };

        // A product in the configured URL is the configured product, and no
        // other is added. Otherwise the configured product, if any, is added.
        let configured = url_product(&formatted_url).or_else(|| {
            config
                .data_update_product
                .clone()
                .filter(|product| !product.is_empty())
        });
        let request_url = match &configured {
            Some(product) if url_product(&formatted_url).is_none() => {
                with_product(&formatted_url, product)
            }
            _ => formatted_url,
        };

        // The If-Modified-Since header, when configured. It is the date the
        // data in use was published, and is left out when that isn't known. A
        // second request for a product carries the same value.
        let since = config
            .verify_modified_since
            .then(|| data_file.data_published())
            .flatten()
            .map(httpdate_format);

        // The specification names the Engine by its type in every message
        // of its table, not by its data key.
        let name = engine.engine_type_name();
        let keys = &config.data_update_license_keys;
        // Messages name the URL of the request, in the form shown_url gives.
        let url = shown_url(&request_url, keys, url);
        log::info!("Checking for update from '{url}' for Engine '{name}'");
        let response = self.send(&request_url, since.as_deref(), &url, name)?;

        // A 300 lists the products the licence keys hold. With no product
        // configured, the product of the data file is asked for, once.
        let (response, url) =
            if response.status() == reqwest::StatusCode::MULTIPLE_CHOICES && configured.is_none() {
                let first = FirstRequest {
                    request_url: &request_url,
                    shown_url: &url,
                    since: since.as_deref(),
                    name,
                    keys,
                };
                self.request_product(response, &first, data_file_product(data_file))?
            } else {
                (response, url)
            };

        let status = response.status();
        if status == reqwest::StatusCode::NOT_MODIFIED {
            let since = data_file
                .data_published()
                .map(httpdate_format)
                .unwrap_or_else(|| "the data it has".to_owned());
            log::info!("No data newer than {since} found at '{url}' for Engine '{name}'");
            return Ok(AutoUpdateStatus::NotNeeded);
        }
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            // Surface the server's requested back-off in the error so an operator
            // can see how long it asked us to wait. The scheduler's next poll
            // still uses the configured interval; using this value as an explicit
            // next-poll delay would mean threading it through the scheduler, which
            // this baseline does not do.
            let retry_after = response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|value| value.to_str().ok())
                .map(|value| format!(" (Retry-After: {value})"))
                .unwrap_or_default();
            return Err(DataUpdateError::new(
                AutoUpdateStatus::TooManyRequests,
                format!("Too many requests to '{url}' for engine '{name}'{retry_after}"),
            ));
        }
        if status == reqwest::StatusCode::FORBIDDEN {
            return Err(DataUpdateError::new(
                AutoUpdateStatus::Forbidden,
                format!("Access denied to data update service at '{url}' for engine '{name}'"),
            ));
        }
        if !status.is_success() {
            return Err(status_error(status, &url, name));
        }

        // Capture the expected MD5 before consuming the body.
        let expected_md5 = response
            .headers()
            .get("content-md5")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        if config.verify_md5 && expected_md5.is_none() {
            log::warn!(
                "No MD5 hash included in data update response for '{url}'. \
                 Unable to verify data integrity"
            );
        }

        // The body is read as it arrives, so the client's timeout limits each
        // wait for more of it rather than the whole download, and its MD5 is
        // taken as it is read. Reading stops once the service is dropped, so
        // dropping it does not wait for a long download to finish.
        let stop = || self.shutting_down();
        let mut body = Md5Reader::new(Stoppable {
            inner: response,
            stop: &stop,
        });

        let Some(path) = data_file.data_file_path() else {
            // Memory data source: the engine takes the data as bytes.
            let mut compressed = Vec::new();
            body.read_to_end(&mut compressed)
                .map_err(|e| access_error(&url, name, read_error_message(e)))?;
            log::info!("Downloaded new data from '{url}' for Engine '{name}'");
            verify_md5(
                config.verify_md5,
                expected_md5.as_deref(),
                &body.hex(),
                name,
            )?;
            let data = if config.decompress_content {
                gzip_decompress(&compressed).map_err(|e| decompress_error(&url, name, e))?
            } else {
                compressed
            };
            let recorded = data_file.published_changes();
            log::info!("Attempting to refresh Engine '{name}' with new data");
            guarded_refresh(engine.engine_type_name(), || {
                engine.refresh_from_memory(Some(data_file.identifier()), &data)
            })?;
            Self::record_published(data_file, recorded);
            return Ok(AutoUpdateStatus::Success);
        };

        // File data source: the download, and the file it decompresses to, are
        // written beside the data file so the new file replaces it with a
        // rename. Each is removed when it goes out of scope, so an update that
        // fails part way leaves nothing behind.
        let download = TempFile::beside(path, "download");
        save_body(&mut body, download.path(), name, |e| {
            access_error(&url, name, read_error_message(e))
        })?;
        log::info!("Downloaded new data from '{url}' for Engine '{name}'");
        verify_md5(
            config.verify_md5,
            expected_md5.as_deref(),
            &body.hex(),
            name,
        )?;
        let new_file = if config.decompress_content {
            let decompressed = TempFile::beside(path, "new");
            gunzip_file(download.path(), decompressed.path(), &stop)
                .map_err(|e| decompress_error(&url, name, e))?;
            drop(download);
            decompressed
        } else {
            download
        };

        // A file holding data published no later than the data in use is not
        // loaded, and is removed as it goes out of scope.
        if !published_later(&engine, data_file, new_file.path()) {
            let since = data_file
                .data_published()
                .map(httpdate_format)
                .unwrap_or_else(|| "the data it has".to_owned());
            log::info!("No data newer than {since} found at '{url}' for Engine '{name}'");
            return Ok(AutoUpdateStatus::NotNeeded);
        }

        // Record the new file's modified time before it replaces the data
        // file, which the rename keeps, so the watcher does not refresh the
        // engine a second time.
        if let Some(modified) = file_modified_time(new_file.path()) {
            data_file.set_last_applied_modified(modified);
        }
        std::fs::rename(new_file.path(), path).map_err(|e| {
            DataUpdateError::new(
                AutoUpdateStatus::NewFileCannotRename,
                format!(
                    "An error occurred when copying a data file to replace the \
                     existing one at '{}'. Error detail: {e}",
                    path.display()
                ),
            )
        })?;
        let recorded = data_file.published_changes();
        log::info!("Attempting to refresh Engine '{name}' with new data");
        guarded_refresh_from_file(engine.engine_type_name(), || {
            engine.refresh(Some(data_file.identifier()))
        })?;
        Self::record_published(data_file, recorded);

        Ok(AutoUpdateStatus::Success)
    }

    /// Send a request for an update to `request_url`, with the
    /// `If-Modified-Since` value `since`. A failure is the access error for
    /// `shown_url`, the URL a message may name.
    fn send(
        &self,
        request_url: &str,
        since: Option<&str>,
        shown_url: &str,
        name: &str,
    ) -> Result<reqwest::blocking::Response, DataUpdateError> {
        let mut request = self.client.get(request_url);
        if let Some(since) = since {
            request = request.header(reqwest::header::IF_MODIFIED_SINCE, since);
        }
        // A request that never reached the service and one that reached it
        // and gave nothing back are the same failure here, where .NET tells
        // them apart, so the message is the one for the first.
        request
            .send()
            .map_err(|e| access_error(shown_url, name, request_error_message(e)))
    }

    /// Answer a 300 to the `first` request by asking for `product`, the
    /// product of the data file, from the products the 300 lists. The URL of
    /// the first request is the one that answered, after any redirect, and
    /// the first request's shown URL names it when there was none.
    ///
    /// Returns the response to the second request, with the URL its messages
    /// name. A 300 that lists no
    /// product is the error for its status, and one that does not offer
    /// `product`, or any product when `product` is `None`, is the error
    /// naming the products offered, as the specification's errors table
    /// gives them.
    fn request_product(
        &self,
        response: reqwest::blocking::Response,
        first: &FirstRequest<'_>,
        product: Option<String>,
    ) -> Result<(reqwest::blocking::Response, String), DataUpdateError> {
        let FirstRequest {
            request_url,
            shown_url: first_shown,
            since,
            name,
            keys,
        } = *first;
        let answered = response.url().as_str().to_owned();
        let first_url = if answered == request_url {
            first_shown.to_owned()
        } else {
            shown_url(&answered, keys, first_shown)
        };
        let mut body = Vec::new();
        // A body that cannot be read lists no product.
        let _ = response.take(MAX_CHOICES_BYTES).read_to_end(&mut body);
        let Some(offered) = offered_products(&body) else {
            return Err(status_error(
                reqwest::StatusCode::MULTIPLE_CHOICES,
                &first_url,
                name,
            ));
        };
        let chosen = product.as_deref().and_then(|wanted| {
            offered
                .iter()
                .find(|offer| offer.eq_ignore_ascii_case(wanted))
        });
        let Some(chosen) = chosen else {
            return Err(DataUpdateError::new(
                AutoUpdateStatus::HttpsError,
                format!(
                    "Product '{}' is not offered by data update service at \
                     '{first_url}' for engine '{name}'. Products offered: '{}'",
                    product.unwrap_or_default(),
                    offered.join(",")
                ),
            ));
        };
        log::info!("Requesting product '{chosen}' from '{first_url}' for Engine '{name}'");
        let second_request = with_product(&answered, chosen);
        let second_url = shown_url(&second_request, keys, &with_product(&first_url, chosen));
        log::info!("Checking for update from '{second_url}' for Engine '{name}'");
        let response = self.send(&second_request, since, &second_url, name)?;
        Ok((response, second_url))
    }

    /// After an engine has taken a download, keep the publish date it read
    /// from the new data, which the next `If-Modified-Since` header carries.
    /// For an engine that records none since `recorded`, the date of the data
    /// in use isn't known, so none is kept.
    fn record_published(data_file: &AspectEngineDataFile, recorded: u64) {
        if data_file.published_changes() == recorded {
            data_file.clear_data_published();
        }
    }
}

/// The product name of a data file, being the one the engine recorded for
/// the data it loaded or, when it recorded none, the one the header of the
/// data file at the configured location names. `None` when neither gives
/// one, such as when no file is there or its header cannot be read.
fn data_file_product(data_file: &AspectEngineDataFile) -> Option<String> {
    data_file.product().or_else(|| {
        let read = data_file.configuration().product_from_file?;
        read(data_file.data_file_path()?).filter(|product| !product.is_empty())
    })
}

/// The first request for an update, as a 300 in answer to it needs it.
#[derive(Clone, Copy)]
struct FirstRequest<'a> {
    /// The URL the request was sent to, with the licence keys in full.
    request_url: &'a str,
    /// The URL a message names for the request.
    shown_url: &'a str,
    /// The `If-Modified-Since` value the request carried, if any.
    since: Option<&'a str>,
    /// The type name of the engine the update is for.
    name: &'a str,
    /// The licence keys a log entry masks.
    keys: &'a [String],
}

/// The folder to watch for a change to the data file at `path`.
fn watched_folder(path: &Path) -> &Path {
    match path.parent() {
        Some(folder) if folder.as_os_str().is_empty() => Path::new("."),
        Some(folder) => folder,
        None => path,
    }
}

/// Log a scheduled poll, or a check of a watched file, that failed, as the
/// errors table gives for a failed check the service logs: the entry "Error
/// during check for data update", with the error, which carries the table's
/// message, attached. A refresh that failed is logged where the check ends,
/// and a check that worked logs nothing more here, as the table's messages
/// for it are written where they happen.
fn log_check(result: &DataUpdateResult) {
    if let Err(error) = result {
        if error.status != AutoUpdateStatus::RefreshFailed {
            log_check_failed(error);
        }
    }
}

/// Log a check that failed, as the errors table gives: the entry "Error
/// during check for data update", with the error attached. An error of any
/// other kind has the table's last message as its entry, which its own
/// message starts with.
fn log_check_failed(error: &DataUpdateError) {
    if error.status == AutoUpdateStatus::UnknownError {
        log::error!("{}", error.message);
    } else {
        log::error!("Error during check for data update. {}", error.message);
    }
}

/// The URL a message names for a request to `request_url`, being that URL or
/// `otherwise`, in the form [`redact_with`] gives for the license keys `keys`.
fn shown_url(request_url: &str, keys: &[String], otherwise: &str) -> String {
    let shown = redact_with(request_url, keys);
    let decoded = percent_decode(&shown.replace('+', "%2B"));
    let found = keys
        .iter()
        .map(|key| key.trim())
        .any(|key| !key.is_empty() && decoded.contains(key));
    if found {
        redact_with(otherwise, keys).into_owned()
    } else {
        shown.into_owned()
    }
}

/// The message of a failed request and each of its causes, without the URL
/// the request error names. That URL is the formatted one, whose query
/// carries the licence keys.
fn request_error_message(error: reqwest::Error) -> String {
    let error = error.without_url();
    let mut message = error.to_string();
    let mut cause = std::error::Error::source(&error);
    while let Some(source) = cause {
        message.push_str(": ");
        message.push_str(&source.to_string());
        cause = source.source();
    }
    message
}

/// True when the data file at `path` holds data published later than the
/// data `engine` has loaded for `data_file`, both dates being the ones the
/// data files' headers give. A file is taken to be later when the engine
/// reads no date from it, or no date is recorded for the data in use, so it
/// is loaded as it was before the dates could be compared.
fn published_later(
    engine: &Arc<dyn OnPremiseAspectEngine>,
    data_file: &AspectEngineDataFile,
    path: &Path,
) -> bool {
    let Some(published) = engine.published_from_file(Some(data_file.identifier()), path) else {
        return true;
    };
    data_file
        .data_published()
        .is_none_or(|loaded| published > loaded)
}

/// Format a timestamp as an HTTP-date for the `If-Modified-Since` header.
fn httpdate_format(when: DateTime<Utc>) -> String {
    // RFC 7231 IMF-fixdate, for example "Sun, 06 Nov 1994 08:49:37 GMT".
    when.format("%a, %d %b %Y %H:%M:%S GMT").to_string()
}

/// The last-modified time of a file as a UTC timestamp, if obtainable.
fn file_modified_time(path: &Path) -> Option<DateTime<Utc>> {
    let metadata = std::fs::metadata(path).ok()?;
    let modified = metadata.modified().ok()?;
    Some(DateTime::<Utc>::from(modified))
}

/// Decompress a gzip byte slice into the original bytes.
fn gzip_decompress(data: &[u8]) -> std::io::Result<Vec<u8>> {
    let mut decoder = flate2::read::GzDecoder::new(data);
    let mut out = Vec::new();
    decoder.read_to_end(&mut out)?;
    Ok(out)
}

/// The size of each read when a download is written to disk.
const COPY_BUFFER_BYTES: usize = 64 * 1024;

/// The longest the scheduler sleeps between rounds when no poll is due
/// sooner.
const LONGEST_SLEEP_SECONDS: u64 = 60 * 60;

/// The shortest the scheduler sleeps between rounds, so a poll that is
/// already due does not spin the loop.
const SHORTEST_SLEEP_MILLISECONDS: u64 = 50;

/// How long the scheduler sleeps at `now` when the earliest next poll is
/// `earliest`. That is until the poll, but no longer than the longest sleep,
/// which is also the sleep when no poll is scheduled, and no shorter than
/// the shortest sleep.
fn sleep_until(earliest: Option<Instant>, now: Instant) -> Duration {
    let longest = Duration::from_secs(LONGEST_SLEEP_SECONDS);
    earliest
        .map_or(longest, |e| e.saturating_duration_since(now).min(longest))
        .max(Duration::from_millis(SHORTEST_SLEEP_MILLISECONDS))
}

/// Reads through to another reader, taking the MD5 of every byte read.
struct Md5Reader<R> {
    inner: R,
    hasher: Md5,
}

impl<R> Md5Reader<R> {
    fn new(inner: R) -> Self {
        Md5Reader {
            inner,
            hasher: Md5::new(),
        }
    }

    /// The lowercase hex MD5 of the bytes read so far.
    fn hex(&self) -> String {
        self.hasher
            .clone()
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }
}

impl<R: Read> Read for Md5Reader<R> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let read = self.inner.read(buffer)?;
        self.hasher.update(&buffer[..read]);
        Ok(read)
    }
}

/// Reads through to another reader, and fails once `stop` answers true, so a
/// download or decompression in progress ends when the service is dropped.
struct Stoppable<'a, R> {
    inner: R,
    stop: &'a dyn Fn() -> bool,
}

impl<R: Read> Read for Stoppable<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if (self.stop)() {
            return Err(std::io::Error::other("the data update service was dropped"));
        }
        self.inner.read(buffer)
    }
}

/// A file beside the data file that is removed when it is dropped, unless it
/// has been renamed away first.
struct TempFile {
    path: PathBuf,
}

impl TempFile {
    /// A new name beside `path`, which no other update in this process uses.
    fn beside(path: &Path, suffix: &str) -> TempFile {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let mut name = path
            .file_name()
            .map(std::ffi::OsString::from)
            .unwrap_or_default();
        name.push(format!(
            ".{}.{}.{suffix}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        TempFile {
            path: path.with_file_name(name),
        }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        // A file renamed into place is no longer here, so this finds nothing.
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Write everything `body` reads into a new file at `path`, flushed to disk.
/// A failed read is the error `read_error` makes of it, and a failed write is
/// an unhandled error for `engine` naming the file.
fn save_body(
    body: &mut impl Read,
    path: &Path,
    engine: &str,
    read_error: impl Fn(std::io::Error) -> DataUpdateError,
) -> Result<(), DataUpdateError> {
    let write_error = |error: std::io::Error| {
        unhandled_error(
            engine,
            format!("error writing data update to '{}': {error}", path.display()),
        )
    };
    let mut file = std::fs::File::create(path).map_err(write_error)?;
    let mut buffer = vec![0u8; COPY_BUFFER_BYTES];
    loop {
        let read = match body.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) => return Err(read_error(error)),
        };
        file.write_all(&buffer[..read]).map_err(write_error)?;
    }
    file.sync_all().map_err(write_error)
}

/// Decompress the gzip file at `from` into a new file at `to`, flushed to disk.
fn gunzip_file(from: &Path, to: &Path, stop: &dyn Fn() -> bool) -> std::io::Result<()> {
    let mut decoder = flate2::read::GzDecoder::new(Stoppable {
        inner: BufReader::new(std::fs::File::open(from)?),
        stop,
    });
    let mut output = BufWriter::with_capacity(COPY_BUFFER_BYTES, std::fs::File::create(to)?);
    std::io::copy(&mut decoder, &mut output)?;
    output
        .into_inner()
        .map_err(|error| error.into_error())?
        .sync_all()
}

/// Check the MD5 of the download against the one the server sent, when the
/// check is on and the server sent one.
fn verify_md5(
    check: bool,
    expected: Option<&str>,
    actual: &str,
    engine: &str,
) -> Result<(), DataUpdateError> {
    match expected {
        Some(expected) if check && !actual.eq_ignore_ascii_case(expected) => {
            Err(DataUpdateError::new(
                AutoUpdateStatus::Md5ValidationFailed,
                format!(
                    "Integrity check failed. MD5 hash in HTTP response '{expected}' \
                     for '{engine}'data update does not match calculated hash for \
                     the downloaded file '{actual}'."
                ),
            ))
        }
        _ => Ok(()),
    }
}

/// The error for a request to the update URL that failed, and for a response
/// whose body could not be read in full, such as a download cut short. Both
/// are the first row of the specification's errors table, because .NET reads
/// the whole response before its request returns and reports either failure
/// with this message.
fn access_error(url: &str, engine: &str, cause: String) -> DataUpdateError {
    DataUpdateError::new(
        AutoUpdateStatus::HttpsError,
        format!(
            "Error accessing data update service at '{url}' for engine \
             '{engine}'. Error detail: {cause}"
        ),
    )
}

/// The error for a response to a request for an update from `url` whose
/// status is not one the service handles, a 300 among them where it is not
/// answered with a second request.
fn status_error(status: reqwest::StatusCode, url: &str, engine: &str) -> DataUpdateError {
    DataUpdateError::new(
        AutoUpdateStatus::HttpsError,
        format!(
            "HTTP status code '{}' from data update service at '{url}' for \
             engine '{engine}'",
            status.as_u16()
        ),
    )
}

/// The name of the query parameter that names a product. It is matched
/// ignoring case.
const PRODUCT_PARAMETER: &str = "Product";

/// The query parameter that carries the license keys, separated by `|`.
const LICENSE_KEYS_PARAMETER: &str = "LicenseKeys";

/// The name of the list of URIs in a 300 answer, matched by exact case.
const AVAILABLE_URIS: &str = "AvailableUris";

/// The most bytes of a 300 answer read for its list of products.
const MAX_CHOICES_BYTES: u64 = 1024 * 1024;

/// The most redirects the service's own HTTP client follows for one request.
const MAX_REDIRECTS: usize = 20;

/// The redirect policy of the service's own HTTP client. It follows up to
/// [`MAX_REDIRECTS`] redirects, and none from an `https` address to an `http`
/// one, which then ends the request with the redirect as its response. The
/// client never follows a 300.
fn redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        let downgrade = attempt.url().scheme() == "http"
            && attempt
                .previous()
                .last()
                .is_some_and(|from| from.scheme() == "https");
        if downgrade {
            attempt.stop()
        } else if attempt.previous().len() > MAX_REDIRECTS {
            attempt.error("too many redirects")
        } else {
            attempt.follow()
        }
    })
}

/// The name and value of each parameter in the query of `url`, decoded.
fn query_parameters(url: &str) -> Vec<(String, String)> {
    let query = url.split_once('?').map_or("", |(_, query)| query);
    let query = query.split_once('#').map_or(query, |(query, _)| query);
    query
        .split('&')
        .filter(|parameter| !parameter.is_empty())
        .map(|parameter| {
            let (name, value) = parameter.split_once('=').unwrap_or((parameter, ""));
            (percent_decode(name), percent_decode(value))
        })
        .collect()
}

/// The value of the first `Product` parameter with a value in the query of
/// `url`, if any.
fn url_product(url: &str) -> Option<String> {
    query_parameters(url)
        .into_iter()
        .find(|(name, value)| name.eq_ignore_ascii_case(PRODUCT_PARAMETER) && !value.is_empty())
        .map(|(_, value)| value)
}

/// Whether `url` is the Distributor's own and has no license key in its query.
/// The Distributor serves nothing without a key.
fn needs_license_key(url: &str) -> bool {
    let (Ok(asked), Ok(own)) = (
        reqwest::Url::parse(url),
        reqwest::Url::parse(crate::DISTRIBUTOR_URL),
    ) else {
        return false;
    };
    asked.origin() == own.origin()
        && asked.path().eq_ignore_ascii_case(own.path())
        && !asked.query_pairs().any(|(name, value)| {
            name.eq_ignore_ascii_case(LICENSE_KEYS_PARAMETER)
                && value.split('|').any(|key| !key.trim().is_empty())
        })
}

/// `url` with `Product=<product>` as the last parameter of its query,
/// percent-encoded, and any `Product` parameter with an empty value removed.
/// The rest of the query is unchanged.
fn with_product(url: &str, product: &str) -> String {
    let (url, fragment) = match url.split_once('#') {
        Some((url, fragment)) => (url, Some(fragment)),
        None => (url, None),
    };
    let (path, query) = url.split_once('?').unwrap_or((url, ""));
    let mut parameters: Vec<String> = query
        .split('&')
        .filter(|parameter| {
            let (name, value) = parameter.split_once('=').unwrap_or((parameter, ""));
            !parameter.is_empty()
                && !(value.is_empty()
                    && percent_decode(name).eq_ignore_ascii_case(PRODUCT_PARAMETER))
        })
        .map(str::to_owned)
        .collect();
    parameters.push(format!("{PRODUCT_PARAMETER}={}", percent_encode(product)));
    let mut result = format!("{path}?{}", parameters.join("&"));
    if let Some(fragment) = fragment {
        result.push('#');
        result.push_str(fragment);
    }
    result
}

/// `value` with every byte other than an unreserved character of RFC 3986
/// percent-encoded.
fn percent_encode(value: &str) -> String {
    value
        .bytes()
        .map(|byte| {
            if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
                char::from(byte).to_string()
            } else {
                format!("%{byte:02X}")
            }
        })
        .collect()
}

/// `text` from a query, with each `+` a space and each percent-encoded byte
/// decoded. A `%` not followed by two hexadecimal digits is kept as it is.
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        let hex = bytes
            .get(index + 1..index + 3)
            .and_then(|digits| std::str::from_utf8(digits).ok())
            .and_then(|digits| u8::from_str_radix(digits, 16).ok());
        match (byte, hex) {
            (b'%', Some(value)) => {
                decoded.push(value);
                index += 3;
            }
            (b'+', _) => {
                decoded.push(b' ');
                index += 1;
            }
            _ => {
                decoded.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

/// The `Product` values a 300 answer lists, in its order, from the `Product`
/// parameter of each URI in its `AvailableUris` list. An entry that is not a
/// string, or a URI with no `Product` or an empty one, is skipped. `None`
/// when the body is not JSON with such a list or the list gives no value.
fn offered_products(body: &[u8]) -> Option<Vec<String>> {
    let json: serde_json::Value = serde_json::from_slice(body).ok()?;
    let products: Vec<String> = json
        .get(AVAILABLE_URIS)?
        .as_array()?
        .iter()
        .filter_map(serde_json::Value::as_str)
        .filter_map(url_product)
        .collect();
    (!products.is_empty()).then_some(products)
}

/// The error for a failure the errors table lists under no other row, such
/// as a download that cannot be decompressed or written, which .NET also
/// reports as an unhandled error, with `cause` attached.
fn unhandled_error(engine: &str, cause: impl std::fmt::Display) -> DataUpdateError {
    DataUpdateError::new(
        AutoUpdateStatus::UnknownError,
        format!(
            "An unhandled error occurred while checking for automatic updates for engine \
             '{engine}'. Error detail: {cause}"
        ),
    )
}

/// The error for a download from `url` for `engine` that could not be
/// decompressed.
fn decompress_error(url: &str, engine: &str, error: std::io::Error) -> DataUpdateError {
    unhandled_error(
        engine,
        format!("error decompressing data update from '{url}': {error}"),
    )
}

/// The message of an error reading a response. A request error inside it
/// names the formatted URL, so its message comes from
/// [`request_error_message`].
fn read_error_message(error: std::io::Error) -> String {
    if !error
        .get_ref()
        .is_some_and(|inner| inner.is::<reqwest::Error>())
    {
        return error.to_string();
    }
    match error
        .into_inner()
        .map(|inner| inner.downcast::<reqwest::Error>())
    {
        Some(Ok(request)) => request_error_message(*request),
        _ => String::from("the response could not be read"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A path in the temporary folder for one of the tests below.
    fn temp_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("fiftyone-{name}-{}", std::process::id()))
    }

    /// A file that opens is readable at once.
    #[test]
    fn a_file_that_opens_is_readable_at_once() {
        let path = temp_path("readable");
        std::fs::write(&path, b"data").unwrap();
        let limit = Duration::from_secs(5);
        let started = Instant::now();
        assert!(wait_until_readable(
            &path,
            limit,
            Duration::from_millis(50),
            &|| false
        ));
        assert!(started.elapsed() < limit);
        let _ = std::fs::remove_file(&path);
    }

    /// A file that cannot be opened is tried until the limit passes, and is
    /// then not readable, so the watcher gives a timeout.
    #[test]
    fn a_file_that_never_opens_is_tried_until_the_limit() {
        let path = temp_path("never-readable");
        let _ = std::fs::remove_file(&path);
        let limit = Duration::from_millis(300);
        let started = Instant::now();
        assert!(!wait_until_readable(
            &path,
            limit,
            Duration::from_millis(50),
            &|| false
        ));
        assert!(started.elapsed() >= limit);
    }

    /// A wait for a watched file to open ends as soon as the service is
    /// dropped, rather than holding the shutdown up until the limit passes.
    /// The closure is built exactly as `install_watcher` builds it, from a
    /// weak handle to the service, because that is the one the wait is given.
    /// The limit here is a minute rather than the ten the watcher uses, so a
    /// wait that ignored the closure fails this in a minute rather than ten.
    #[test]
    fn dropping_the_service_ends_a_wait_for_a_watched_file() {
        let path = temp_path("stopped-wait");
        // A file that is not there never opens, so the wait only ends when
        // it is told to or when the limit passes.
        let _ = std::fs::remove_file(&path);
        let service = DataUpdateService::new();
        let service_weak = Arc::downgrade(&service.inner);
        let limit = Duration::from_secs(60);
        let (asked, waits) = std::sync::mpsc::channel();

        let waiting = std::thread::spawn(move || {
            let stop = || {
                let stopping = service_weak
                    .upgrade()
                    .is_none_or(|service| service.shutting_down());
                let _ = asked.send(stopping);
                stopping
            };
            wait_until_readable(&path, limit, Duration::from_millis(50), &stop)
        });

        // Drop the service once the wait has asked and been told to carry
        // on, which sets shutting_down before any watcher is dropped.
        let first = waits.recv().expect("the wait never asked");
        assert!(!first, "the service is still alive when the wait starts");
        drop(service);

        let opened = waiting.join().unwrap();
        assert!(!opened, "a file that is not there never opens");
        assert_eq!(
            waits.iter().filter(|stopping| *stopping).count(),
            1,
            "the wait did not end the first time it was told to"
        );
    }

    /// A file that opens part way through the wait is readable then.
    #[test]
    fn a_file_that_opens_during_the_wait_is_readable() {
        let path = temp_path("later-readable");
        let _ = std::fs::remove_file(&path);
        let writer = {
            let path = path.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(300));
                std::fs::write(&path, b"data").unwrap();
            })
        };
        assert!(wait_until_readable(
            &path,
            Duration::from_secs(10),
            Duration::from_millis(50),
            &|| false
        ));
        writer.join().unwrap();
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn md5_matches_known_vector() {
        // MD5("abc") = 900150983cd24fb0d6963f7d28e17f72
        let mut reader = Md5Reader::new(&b"abc"[..]);
        std::io::copy(&mut reader, &mut std::io::sink()).unwrap();
        assert_eq!(reader.hex(), "900150983cd24fb0d6963f7d28e17f72");
    }

    #[test]
    fn gzip_round_trips() {
        use flate2::write::GzEncoder;
        use flate2::Compression;
        use std::io::Write;

        let original = b"51Degrees data file contents";
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(original).unwrap();
        let compressed = encoder.finish().unwrap();

        let decompressed = gzip_decompress(&compressed).unwrap();
        assert_eq!(decompressed, original);
    }

    #[test]
    fn http_date_is_imf_fixdate() {
        let when = DateTime::parse_from_rfc3339("1994-11-06T08:49:37Z")
            .unwrap()
            .with_timezone(&Utc);
        assert_eq!(httpdate_format(when), "Sun, 06 Nov 1994 08:49:37 GMT");
    }

    #[test]
    fn new_service_has_no_registrations() {
        let service = DataUpdateService::new();
        assert_eq!(service.registered_count(), 0);
    }

    /// An engine with one data file and no update URL, so a poll of it makes
    /// no request.
    struct IdleEngine {
        filter: fiftyone_pipeline_core::EvidenceKeyFilterWhitelist,
        data_files: Vec<Arc<AspectEngineDataFile>>,
    }

    impl fiftyone_pipeline_core::FlowElement for IdleEngine {
        fn process(
            &self,
            _data: &mut fiftyone_pipeline_core::FlowData,
        ) -> fiftyone_pipeline_core::Result<()> {
            Ok(())
        }
        fn data_key(&self) -> &str {
            "idle"
        }
        fn evidence_key_filter(&self) -> &dyn fiftyone_pipeline_core::EvidenceKeyFilter {
            &self.filter
        }
        fn properties(&self) -> &[fiftyone_pipeline_core::PropertyMetaData] {
            &[]
        }
    }

    impl crate::AspectEngine for IdleEngine {
        fn data_source_tier(&self) -> &str {
            "Lite"
        }
        fn aspect_properties(&self) -> &[crate::AspectPropertyMetaData] {
            &[]
        }
    }

    impl OnPremiseAspectEngine for IdleEngine {
        fn data_files(&self) -> &[Arc<AspectEngineDataFile>] {
            &self.data_files
        }
        fn refresh(&self, _identifier: Option<&str>) -> fiftyone_pipeline_core::Result<()> {
            Ok(())
        }
    }

    /// A data file with no update URL that polls every `interval_seconds`
    /// plus up to `max_randomisation_seconds`.
    fn polled_file(interval_seconds: u64, max_randomisation_seconds: u64) -> AspectEngineDataFile {
        AspectEngineDataFile::new(
            crate::DataFileConfiguration::memory_builder()
                .polling_interval_seconds(interval_seconds)
                .max_randomisation_seconds(max_randomisation_seconds)
                .build(),
        )
    }

    /// The delay before the first poll is drawn at random, so instances that
    /// start together poll at different times. 200 draws from 600 seconds
    /// give about 170 different delays.
    #[test]
    fn the_first_poll_is_delayed_at_random() {
        let data_file = polled_file(0, 600);
        let delays: std::collections::BTreeSet<u64> = (0..200)
            .map(|_| {
                let start = Instant::now();
                DataUpdateService::poll_due(&Clock::default(), &data_file)
                    .duration_since(start)
                    .as_secs()
            })
            .collect();
        eprintln!("{} different delays in 200", delays.len());
        assert!(
            delays.len() > 100,
            "{} different delays in 200: {delays:?}",
            delays.len()
        );
    }

    /// Each poll after the first also waits the polling interval plus a
    /// random delay, as the specification says.
    #[test]
    fn each_later_poll_adds_a_random_delay() {
        const INTERVAL_SECONDS: u64 = 1000;
        let handle = ServiceHandle {
            client: reqwest::blocking::Client::new(),
            inner: Arc::new(Inner::new()),
        };
        let due = Instant::now();
        let mut engines = Vec::new();
        for _ in 0..5 {
            let data_file = Arc::new(polled_file(INTERVAL_SECONDS, INTERVAL_SECONDS));
            let engine: Arc<dyn OnPremiseAspectEngine> = Arc::new(IdleEngine {
                filter: fiftyone_pipeline_core::EvidenceKeyFilterWhitelist::new(
                    Vec::<String>::new(),
                ),
                data_files: vec![Arc::clone(&data_file)],
            });
            handle
                .inner
                .registrations
                .lock()
                .unwrap()
                .push(Arc::new(Registration {
                    engine: Arc::downgrade(&engine),
                    data_file,
                    next_poll: Mutex::new(Some(due)),
                    watcher: Mutex::new(None),
                }));
            engines.push(engine);
        }

        handle.run_due_polls();

        // Without a delay every next poll is due at most one interval after
        // the polls ran. Five delays of under two seconds out of a thousand
        // happen once in about 3 * 10^13 runs.
        let undelayed = Instant::now() + Duration::from_secs(INTERVAL_SECONDS + 1);
        let delayed = handle
            .inner
            .registrations
            .lock()
            .unwrap()
            .iter()
            .filter(|registration| {
                registration
                    .next_poll
                    .lock()
                    .unwrap()
                    .is_some_and(|next| next > undelayed)
            })
            .count();
        assert!(delayed > 0, "no poll after the first added a delay");
    }

    /// How far ahead [`DatedEngine`]'s new data says the next data is due.
    const NEXT_UPDATE: Duration = Duration::from_secs(24 * 60 * 60);

    /// More than a slow test takes between noting the time and scheduling
    /// the next poll.
    const SLOW_TEST: Duration = Duration::from_secs(30);

    /// The polling interval of [`dated_engine`]'s data file.
    const POLL_SECONDS: u64 = 60;

    /// The next update date [`NEXT_UPDATE`] from now.
    fn next_update_date() -> DateTime<Utc> {
        Utc::now() + chrono::TimeDelta::from_std(NEXT_UPDATE).unwrap()
    }

    /// An engine whose refresh, from a file or from memory, records the next
    /// update date the new data gives, [`NEXT_UPDATE`] from now, as a data file's header
    /// does, and counts the refreshes.
    struct DatedEngine {
        filter: fiftyone_pipeline_core::EvidenceKeyFilterWhitelist,
        data_files: Vec<Arc<AspectEngineDataFile>>,
        refreshes: std::sync::atomic::AtomicUsize,
    }

    impl fiftyone_pipeline_core::FlowElement for DatedEngine {
        fn process(
            &self,
            _data: &mut fiftyone_pipeline_core::FlowData,
        ) -> fiftyone_pipeline_core::Result<()> {
            Ok(())
        }
        fn data_key(&self) -> &str {
            "dated"
        }
        fn evidence_key_filter(&self) -> &dyn fiftyone_pipeline_core::EvidenceKeyFilter {
            &self.filter
        }
        fn properties(&self) -> &[fiftyone_pipeline_core::PropertyMetaData] {
            &[]
        }
    }

    impl crate::AspectEngine for DatedEngine {
        fn data_source_tier(&self) -> &str {
            "Lite"
        }
        fn aspect_properties(&self) -> &[crate::AspectPropertyMetaData] {
            &[]
        }
    }

    impl OnPremiseAspectEngine for DatedEngine {
        fn data_files(&self) -> &[Arc<AspectEngineDataFile>] {
            &self.data_files
        }
        fn refresh(&self, _identifier: Option<&str>) -> fiftyone_pipeline_core::Result<()> {
            self.refreshes.fetch_add(1, Ordering::SeqCst);
            self.data_files[0].set_update_available_time(next_update_date());
            Ok(())
        }
        fn refresh_from_memory(
            &self,
            _identifier: Option<&str>,
            _data: &[u8],
        ) -> fiftyone_pipeline_core::Result<()> {
            self.refreshes.fetch_add(1, Ordering::SeqCst);
            self.data_files[0].set_update_available_time(next_update_date());
            Ok(())
        }
    }

    /// A [`DatedEngine`] with one memory data file updated from `url`, with
    /// automatic updates as `automatic` says, polled every [`POLL_SECONDS`]
    /// with no random delay. The engine is returned twice, once to count its
    /// refreshes and once as the service takes it.
    fn dated_engine(
        url: &str,
        automatic: bool,
    ) -> (Arc<DatedEngine>, Arc<dyn OnPremiseAspectEngine>) {
        dated_engine_every(url, automatic, POLL_SECONDS)
    }

    /// A [`dated_engine`] polled every `poll_seconds`.
    fn dated_engine_every(
        url: &str,
        automatic: bool,
        poll_seconds: u64,
    ) -> (Arc<DatedEngine>, Arc<dyn OnPremiseAspectEngine>) {
        let data_file = Arc::new(AspectEngineDataFile::new(
            crate::DataFileConfiguration::memory_builder()
                .data_update_url(url)
                .automatic_updates_enabled(automatic)
                .polling_interval_seconds(poll_seconds)
                .max_randomisation_seconds(0)
                .decompress_content(false)
                .build(),
        ));
        let engine = Arc::new(DatedEngine {
            filter: fiftyone_pipeline_core::EvidenceKeyFilterWhitelist::new(Vec::<String>::new()),
            data_files: vec![data_file],
            refreshes: std::sync::atomic::AtomicUsize::new(0),
        });
        let shared: Arc<dyn OnPremiseAspectEngine> = engine.clone();
        (engine, shared)
    }

    impl Clock {
        /// Stop the clock at the time it is.
        fn stop(&self) {
            let now = self.read();
            *self.stopped.lock().unwrap() = Some(now);
        }

        /// Move the stopped clock on.
        fn advance(&self, by: Duration) {
            let mut stopped = self.stopped.lock().unwrap();
            let (now, today) = stopped.expect("the clock is not stopped");
            *stopped = Some((now + by, today + chrono::TimeDelta::from_std(by).unwrap()));
        }
    }

    /// Answer one request to a URL on this machine with the status line
    /// `status` and `body`.
    fn answer_once(status: &'static str, body: &'static [u8]) -> (String, JoinHandle<()>) {
        answer_once_when(|| {}, status, body)
    }

    /// Answer one request as [`answer_once`] does, moving the stopped clock
    /// of `handle` on by [`SLOW_ANSWER`] first, so the poll takes that long.
    fn answer_once_slowly(
        handle: &ServiceHandle,
        status: &'static str,
        body: &'static [u8],
    ) -> (String, JoinHandle<()>) {
        let inner = Arc::clone(&handle.inner);
        answer_once_when(move || inner.clock.advance(SLOW_ANSWER), status, body)
    }

    /// Answer one request as [`answer_once`] does, once `before` returns,
    /// which is called when the request has been read.
    fn answer_once_when(
        before: impl FnOnce() + Send + 'static,
        status: &'static str,
        body: &'static [u8],
    ) -> (String, JoinHandle<()>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/datafile", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0u8; 4096];
            let _ = Read::read(&mut stream, &mut request);
            before();
            let head = format!(
                "{status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            Write::write_all(&mut stream, head.as_bytes()).unwrap();
            Write::write_all(&mut stream, body).unwrap();
        });
        (url, server)
    }

    /// A scheduler handle with no registrations, for a test to add its own.
    fn empty_handle() -> ServiceHandle {
        ServiceHandle {
            client: reqwest::blocking::Client::new(),
            inner: Arc::new(Inner::new()),
        }
    }

    /// An [`empty_handle`] whose clock is stopped, so time passes only when
    /// a test moves it on.
    fn stopped_handle() -> ServiceHandle {
        let handle = empty_handle();
        handle.inner.clock.stop();
        handle
    }

    /// Add a registration for `engine`'s data file whose poll is due now.
    fn add_due(
        handle: &ServiceHandle,
        engine: &Arc<dyn OnPremiseAspectEngine>,
    ) -> Arc<Registration> {
        let registration = Arc::new(Registration {
            engine: Arc::downgrade(engine),
            data_file: Arc::clone(&engine.data_files()[0]),
            next_poll: Mutex::new(Some(handle.inner.clock.now())),
            watcher: Mutex::new(None),
        });
        handle
            .inner
            .registrations
            .lock()
            .unwrap()
            .push(Arc::clone(&registration));
        registration
    }

    /// How long after `from` the registration's next poll is due.
    fn next_poll_after(registration: &Registration, from: Instant) -> Duration {
        registration
            .next_poll
            .lock()
            .unwrap()
            .expect("no poll is scheduled")
            .saturating_duration_since(from)
    }

    /// A scheduled poll that applies new data waits next for the next update
    /// date the new data gives, as registration does, rather than one
    /// polling interval.
    #[test]
    fn a_scheduled_poll_that_applies_data_waits_for_its_next_update_date() {
        let (url, server) = answer_once("HTTP/1.1 200 OK", b"new data");
        let (engine, shared) = dated_engine(&url, true);
        let handle = empty_handle();
        let registration = add_due(&handle, &shared);

        let polled = Instant::now();
        handle.run_due_polls();
        server.join().unwrap();

        assert_eq!(
            engine.refreshes.load(Ordering::SeqCst),
            1,
            "no update was applied"
        );
        let wait = next_poll_after(&registration, polled);
        assert!(
            wait > NEXT_UPDATE - SLOW_TEST && wait < NEXT_UPDATE + SLOW_TEST,
            "the next poll is due after {wait:?}, not at the next update date"
        );
    }

    /// A scheduled poll that applies nothing tries again after one polling
    /// interval, even with a next update date ahead.
    #[test]
    fn a_scheduled_poll_that_applies_nothing_waits_one_interval() {
        let (url, server) = answer_once("HTTP/1.1 304 Not Modified", b"");
        let (engine, shared) = dated_engine(&url, true);
        shared.data_files()[0].set_update_available_time(next_update_date());
        let handle = empty_handle();
        let registration = add_due(&handle, &shared);

        let polled = Instant::now();
        handle.run_due_polls();
        server.join().unwrap();

        assert_eq!(
            engine.refreshes.load(Ordering::SeqCst),
            0,
            "an update was applied"
        );
        let wait = next_poll_after(&registration, polled);
        assert!(
            wait > Duration::from_secs(POLL_SECONDS) - SLOW_TEST
                && wait < Duration::from_secs(POLL_SECONDS) + SLOW_TEST,
            "the next poll is due after {wait:?}, not one interval"
        );
    }

    /// How long the slow server in the tests below takes to answer, by the
    /// stopped clock, longer than [`SHORT_INTERVAL`].
    const SLOW_ANSWER: Duration = Duration::from_secs(2);

    /// A polling interval shorter than [`SLOW_ANSWER`].
    const SHORT_INTERVAL: Duration = Duration::from_secs(1);

    /// A scheduled poll that applies nothing and ends after its interval has
    /// passed waits one interval from when it ended, rather than polling
    /// again at once.
    #[test]
    fn a_slow_poll_that_applies_nothing_waits_one_interval_after_it_ends() {
        let handle = stopped_handle();
        let (url, server) = answer_once_slowly(&handle, "HTTP/1.1 304 Not Modified", b"");
        let (engine, shared) = dated_engine_every(&url, true, SHORT_INTERVAL.as_secs());
        let registration = add_due(&handle, &shared);

        let sleep = handle.run_due_polls();
        let ended = handle.inner.clock.now();
        server.join().unwrap();

        assert_eq!(
            engine.refreshes.load(Ordering::SeqCst),
            0,
            "an update was applied"
        );
        let wait = next_poll_after(&registration, ended);
        assert_eq!(
            wait, SHORT_INTERVAL,
            "the next poll is not due one interval after the poll ended"
        );
        assert_eq!(
            sleep, SHORT_INTERVAL,
            "the scheduler does not sleep one interval after the poll"
        );
    }

    /// A poll that comes due while another file's poll runs is run in the
    /// same round, rather than left until a sleep counted from before the
    /// round began has passed.
    #[test]
    fn a_poll_that_comes_due_during_a_slow_poll_runs_in_the_same_round() {
        let handle = stopped_handle();
        let (slow_url, slow_server) = answer_once_slowly(&handle, "HTTP/1.1 304 Not Modified", b"");
        let (_slow_engine, slow) = dated_engine(&slow_url, true);
        let (url, server) = answer_once("HTTP/1.1 304 Not Modified", b"");
        let (_engine, shared) = dated_engine(&url, true);
        add_due(&handle, &slow);
        let registration = add_due(&handle, &shared);
        *registration.next_poll.lock().unwrap() = Some(handle.inner.clock.now() + SLOW_ANSWER / 2);

        handle.run_due_polls();
        slow_server.join().unwrap();

        let wait = next_poll_after(&registration, handle.inner.clock.now());
        assert_eq!(
            wait,
            Duration::from_secs(POLL_SECONDS),
            "the poll that came due was not run"
        );
        server.join().unwrap();
    }

    /// After a slow poll the scheduler sleeps until the next poll is due,
    /// counted from when the slow poll ended.
    #[test]
    fn the_sleep_after_a_slow_poll_ends_when_the_next_poll_is_due() {
        let handle = stopped_handle();
        let (slow_url, slow_server) = answer_once_slowly(&handle, "HTTP/1.1 304 Not Modified", b"");
        let (_slow_engine, slow) = dated_engine(&slow_url, true);
        let (_engine, shared) = dated_engine("http://127.0.0.1:9/unused", true);
        add_due(&handle, &slow);
        let registration = add_due(&handle, &shared);
        let due = handle.inner.clock.now() + SLOW_ANSWER + SHORT_INTERVAL;
        *registration.next_poll.lock().unwrap() = Some(due);

        let sleep = handle.run_due_polls();
        slow_server.join().unwrap();

        assert_eq!(
            sleep, SHORT_INTERVAL,
            "the scheduler does not sleep until the next poll is due"
        );
    }

    /// A file that is not yet due and comes before a slow poll in the round
    /// still has its poll at its due time, because the sleep is counted from
    /// the end of the round rather than from when that file was seen.
    #[test]
    fn the_sleep_ends_when_a_file_seen_before_a_slow_poll_is_due() {
        let handle = stopped_handle();
        let (_engine, shared) = dated_engine("http://127.0.0.1:9/unused", true);
        let (slow_url, slow_server) = answer_once_slowly(&handle, "HTTP/1.1 304 Not Modified", b"");
        let (_slow_engine, slow) = dated_engine(&slow_url, true);
        let registration = add_due(&handle, &shared);
        add_due(&handle, &slow);
        let due = handle.inner.clock.now() + SLOW_ANSWER + SHORT_INTERVAL;
        *registration.next_poll.lock().unwrap() = Some(due);

        let sleep = handle.run_due_polls();
        slow_server.join().unwrap();

        assert_eq!(
            sleep, SHORT_INTERVAL,
            "the scheduler does not sleep until the next poll is due"
        );
    }

    /// The longest sleep, written apart from [`LONGEST_SLEEP_SECONDS`] so that
    /// a change to that constant fails the tests below.
    const ONE_HOUR: Duration = Duration::from_secs(60 * 60);

    /// The shortest sleep, written apart from [`SHORTEST_SLEEP_MILLISECONDS`]
    /// so that a change to that constant fails the test below.
    const FIFTY_MILLISECONDS: Duration = Duration::from_millis(50);

    /// With no poll scheduled the scheduler sleeps for the longest sleep.
    #[test]
    fn with_no_poll_scheduled_the_sleep_is_one_hour() {
        assert_eq!(sleep_until(None, Instant::now()), ONE_HOUR);
    }

    /// A data file is watched through its folder.
    #[test]
    fn the_folder_watched_for_a_data_file() {
        for (path, folder) in [
            ("data.hash", "."),
            ("./data.hash", "."),
            ("folder/data.hash", "folder"),
            ("../data.hash", ".."),
            ("/data.hash", "/"),
        ] {
            assert_eq!(watched_folder(Path::new(path)), Path::new(folder), "{path}");
        }
    }

    /// A poll further away than the longest sleep is slept towards for the
    /// longest sleep, and the scheduler then looks again.
    #[test]
    fn a_poll_two_hours_away_gives_a_sleep_of_one_hour() {
        let now = Instant::now();
        assert_eq!(sleep_until(Some(now + 2 * ONE_HOUR), now), ONE_HOUR);
    }

    /// A poll that is already due gives the shortest sleep.
    #[test]
    fn a_poll_already_due_gives_a_sleep_of_fifty_milliseconds() {
        let due = Instant::now();
        let now = due + Duration::from_secs(1);
        assert_eq!(sleep_until(Some(due), now), FIFTY_MILLISECONDS);
    }

    /// A poll due within the longest sleep is slept towards exactly.
    #[test]
    fn a_poll_three_seconds_away_gives_a_sleep_of_three_seconds() {
        let now = Instant::now();
        let ahead = Duration::from_secs(3);
        assert_eq!(sleep_until(Some(now + ahead), now), ahead);
    }

    /// How long a test waits for a poll it expects, so it only ends a hang.
    const POLL_WAIT: Duration = Duration::from_secs(60);

    /// A file registered while another file's slow poll runs has its first
    /// poll when it is due. The slow poll applies new data, so the round
    /// that runs it plans to sleep for the longest sleep, and the wake the
    /// registration sends during that round must not be lost.
    #[test]
    fn a_file_registered_during_a_slow_round_is_polled_when_due() {
        let (read, slow_read) = std::sync::mpsc::channel();
        let (answer, held) = std::sync::mpsc::channel::<()>();
        let (slow_url, slow_server) = answer_once_when(
            move || {
                let _ = read.send(());
                let _ = held.recv_timeout(POLL_WAIT);
            },
            "HTTP/1.1 200 OK",
            b"new data",
        );
        let (_slow_engine, slow) = dated_engine_every(&slow_url, true, SHORT_INTERVAL.as_secs());
        let service = DataUpdateService::new();
        let (read, polled) = std::sync::mpsc::channel();
        let inner = Arc::downgrade(&service.inner);
        let (url, server) = answer_once_when(
            move || {
                let _ = read.send(inner.upgrade().map(|inner| inner.clock.now()));
            },
            "HTTP/1.1 304 Not Modified",
            b"",
        );
        let (_engine, shared) = dated_engine_every(&url, true, SHORT_INTERVAL.as_secs());
        service
            .register(Arc::clone(&slow), Arc::clone(&slow.data_files()[0]))
            .unwrap();
        slow_read
            .recv_timeout(POLL_WAIT)
            .expect("the slow poll did not start");

        // The slow poll is held, so the file is registered during its round.
        // The clock is stopped, so that file is not yet due when the round
        // ends.
        let clock = &service.inner.clock;
        clock.stop();
        let due = clock.now() + SHORT_INTERVAL;
        service
            .register(Arc::clone(&shared), Arc::clone(&shared.data_files()[0]))
            .unwrap();
        answer.send(()).unwrap();
        slow_server.join().unwrap();
        let early = polled.recv_timeout(SHORT_INTERVAL / 2);
        clock.advance(SHORT_INTERVAL);
        let polled = polled.recv_timeout(POLL_WAIT);
        drop(service);

        assert!(early.is_err(), "the first poll ran before it was due");
        assert_eq!(
            polled.expect("the file registered during the round was not polled"),
            Some(due)
        );
        server.join().unwrap();
    }

    /// A programmatic check that applies new data to a registered file moves
    /// its next scheduled poll to the next update date the new data gives.
    #[test]
    fn a_programmatic_update_that_applies_data_waits_for_its_next_update_date() {
        let (url, server) = answer_once("HTTP/1.1 200 OK", b"new data");
        let (engine, shared) = dated_engine(&url, true);
        let service = DataUpdateService::new();
        service
            .register(Arc::clone(&shared), Arc::clone(&shared.data_files()[0]))
            .unwrap();
        let registration = only_registration(&service);
        assert!(
            next_poll_after(&registration, Instant::now()) <= Duration::from_secs(POLL_SECONDS),
            "the first poll is not one interval away"
        );

        let checked = Instant::now();
        let status = service.check_for_update(&shared, None);
        server.join().unwrap();

        assert_eq!(
            status.map_err(|error| error.to_string()),
            Ok(AutoUpdateStatus::Success)
        );
        assert_eq!(engine.refreshes.load(Ordering::SeqCst), 1);
        let wait = next_poll_after(&registration, checked);
        assert!(
            wait > NEXT_UPDATE - SLOW_TEST && wait < NEXT_UPDATE + SLOW_TEST,
            "the next poll is due after {wait:?}, not at the next update date"
        );
        drop(registration);
        drop(service);
    }

    /// A programmatic update with automatic updates off requests the update
    /// URL and schedules no poll.
    #[test]
    fn a_programmatic_update_schedules_no_poll_when_automatic_updates_are_off() {
        let (url, server) = answer_once("HTTP/1.1 200 OK", b"new data");
        let (engine, shared) = dated_engine(&url, false);
        let service = DataUpdateService::new();
        service
            .register(Arc::clone(&shared), Arc::clone(&shared.data_files()[0]))
            .unwrap();

        let status = service.check_for_update(&shared, None);

        assert_eq!(
            status.map_err(|error| error.to_string()),
            Ok(AutoUpdateStatus::Success)
        );
        server.join().unwrap();
        assert_eq!(engine.refreshes.load(Ordering::SeqCst), 1);
        assert!(
            only_registration(&service)
                .next_poll
                .lock()
                .unwrap()
                .is_none(),
            "a poll was scheduled"
        );
    }

    /// Only the Distributor's own URL needs a license key, and one in its
    /// query, in whatever case its name is, is enough.
    #[test]
    fn only_the_distributors_url_without_a_key_needs_one() {
        let own = crate::DISTRIBUTOR_URL;
        for url in [
            own.to_owned(),
            format!("{own}?Type=HashV41"),
            format!("{own}?LicenseKeys=&Download=True"),
            format!("{own}?LicenseKeys=%20|"),
            format!("{own}#?LicenseKeys=KEY"),
            own.replace("https://distributor", "HTTPS://Distributor"),
            own.replace(".com/", ".com:443/"),
        ] {
            assert!(needs_license_key(&url), "{url}");
        }
        for url in [
            format!("{own}?LicenseKeys=KEY"),
            format!("{own}?Type=HashV41&licensekeys=|KEY"),
            own.replace("https:", "http:"),
            own.replace("distributor.", "distributor.example."),
            format!("{own}/other"),
            "https://example.com/api/v2/download".to_owned(),
            "not a URL".to_owned(),
        ] {
            assert!(!needs_license_key(&url), "{url}");
        }
    }

    /// How long a test waits for something it expects of a watcher.
    const WATCHER_WAIT: Duration = Duration::from_secs(10);

    /// How long the watcher is given to start before the file changes.
    const WATCHER_START: Duration = Duration::from_millis(300);

    /// How often a test checks again for something it is waiting on.
    const WATCHER_POLL: Duration = Duration::from_millis(20);

    /// An engine with one watched data file, whose refresh tells the test it
    /// has started and then waits until the test lets it finish.
    struct WatchedEngine {
        filter: fiftyone_pipeline_core::EvidenceKeyFilterWhitelist,
        data_files: Vec<Arc<AspectEngineDataFile>>,
        started: Mutex<std::sync::mpsc::Sender<()>>,
        finish: Mutex<std::sync::mpsc::Receiver<()>>,
    }

    impl fiftyone_pipeline_core::FlowElement for WatchedEngine {
        fn process(
            &self,
            _data: &mut fiftyone_pipeline_core::FlowData,
        ) -> fiftyone_pipeline_core::Result<()> {
            Ok(())
        }
        fn data_key(&self) -> &str {
            "watched"
        }
        fn evidence_key_filter(&self) -> &dyn fiftyone_pipeline_core::EvidenceKeyFilter {
            &self.filter
        }
        fn properties(&self) -> &[fiftyone_pipeline_core::PropertyMetaData] {
            &[]
        }
    }

    impl crate::AspectEngine for WatchedEngine {
        fn data_source_tier(&self) -> &str {
            "Lite"
        }
        fn aspect_properties(&self) -> &[crate::AspectPropertyMetaData] {
            &[]
        }
    }

    impl OnPremiseAspectEngine for WatchedEngine {
        fn data_files(&self) -> &[Arc<AspectEngineDataFile>] {
            &self.data_files
        }
        fn refresh(&self, _identifier: Option<&str>) -> fiftyone_pipeline_core::Result<()> {
            let _ = self.started.lock().unwrap().send(());
            let _ = self.finish.lock().unwrap().recv_timeout(WATCHER_WAIT);
            Ok(())
        }
    }

    /// A watched data file in a new folder for one test, its engine, and the
    /// ends of the channels its refresh uses.
    struct Watched {
        dir: PathBuf,
        path: PathBuf,
        engine: Arc<dyn OnPremiseAspectEngine>,
        data_file: Arc<AspectEngineDataFile>,
        started: std::sync::mpsc::Receiver<()>,
        finish: std::sync::mpsc::Sender<()>,
    }

    fn watched(test: &str) -> Watched {
        watched_with(test, |config| config)
    }

    /// As [`watched`], with `configure` adding to the data file's
    /// configuration.
    fn watched_with(
        test: &str,
        configure: impl FnOnce(
            crate::data_file::DataFileConfigurationBuilder,
        ) -> crate::data_file::DataFileConfigurationBuilder,
    ) -> Watched {
        let dir = std::env::temp_dir().join(format!(
            "fiftyone-update-service-{test}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("device.dat");
        std::fs::write(&path, b"version 1").unwrap();
        let data_file = Arc::new(AspectEngineDataFile::new(
            configure(
                crate::DataFileConfiguration::builder(&path)
                    .automatic_updates_enabled(true)
                    .file_system_watcher_enabled(true),
            )
            .build(),
        ));
        let (started_sender, started) = std::sync::mpsc::channel();
        let (finish, finish_receiver) = std::sync::mpsc::channel();
        let engine: Arc<dyn OnPremiseAspectEngine> = Arc::new(WatchedEngine {
            filter: fiftyone_pipeline_core::EvidenceKeyFilterWhitelist::new(Vec::<String>::new()),
            data_files: vec![Arc::clone(&data_file)],
            started: Mutex::new(started_sender),
            finish: Mutex::new(finish_receiver),
        });
        Watched {
            dir,
            path,
            engine,
            data_file,
            started,
            finish,
        }
    }

    /// The service's only registration.
    fn only_registration(service: &DataUpdateService) -> Arc<Registration> {
        let registrations = service.inner.registrations.lock().unwrap();
        assert_eq!(registrations.len(), 1);
        Arc::clone(&registrations[0])
    }

    /// How much newer than the file the engine was built from a written file
    /// is made.
    const NEWER: Duration = Duration::from_secs(60);

    /// A watcher event after its engine is gone belongs to no registered data
    /// file and has nothing left to do, so it is reported as in progress, as
    /// .NET reports it.
    #[test]
    fn an_event_after_the_engine_is_gone_is_in_progress() {
        let watched = watched("engine-gone");
        let callbacks = UpdateCallbacks::default();
        let told = Arc::new(Mutex::new(Vec::new()));
        let kept = Arc::clone(&told);
        callbacks.add(Arc::new(move |report: &DataUpdateComplete| {
            kept.lock().unwrap().push(report.status);
        }));
        let engine = Arc::downgrade(&watched.engine);
        let data_file = Arc::clone(&watched.data_file);
        let dir = watched.dir.clone();
        drop(watched);
        assert!(engine.upgrade().is_none(), "the engine is still held");

        ServiceHandle::on_file_changed(&engine, &data_file, &callbacks, &|| false);

        assert_eq!(*told.lock().unwrap(), [AutoUpdateStatus::InProgress]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A watcher event for a write that an earlier event applied waited while
    /// that event was applied, so it is reported as in progress, as .NET
    /// reports it. An event for a file no newer than the one the engine was
    /// built from is reported as not needed.
    #[test]
    fn a_further_event_for_a_write_already_applied_is_in_progress() {
        let watched = watched("in-progress");
        let callbacks = UpdateCallbacks::default();
        let told = Arc::new(Mutex::new(Vec::new()));
        let kept = Arc::clone(&told);
        callbacks.add(Arc::new(move |report: &DataUpdateComplete| {
            kept.lock().unwrap().push(report.status);
        }));
        let engine = Arc::downgrade(&watched.engine);
        let built = std::fs::metadata(&watched.path)
            .unwrap()
            .modified()
            .unwrap();
        watched
            .data_file
            .set_last_applied_modified(DateTime::<Utc>::from(built));

        ServiceHandle::on_file_changed(&engine, &watched.data_file, &callbacks, &|| false);

        // One write, which raises two events.
        std::fs::write(&watched.path, b"version 2").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&watched.path)
            .unwrap()
            .set_modified(built + NEWER)
            .unwrap();
        watched.finish.send(()).unwrap();
        ServiceHandle::on_file_changed(&engine, &watched.data_file, &callbacks, &|| false);
        ServiceHandle::on_file_changed(&engine, &watched.data_file, &callbacks, &|| false);

        assert_eq!(
            *told.lock().unwrap(),
            [
                AutoUpdateStatus::NotNeeded,
                AutoUpdateStatus::Success,
                AutoUpdateStatus::InProgress
            ]
        );
        let _ = std::fs::remove_dir_all(&watched.dir);
    }

    /// While the watcher's callback refreshes the engine, the callback holds
    /// no reference to the registration that owns the watcher. Were it to hold
    /// one, a prune on another thread could leave the callback the last
    /// reference, and the watcher would be dropped on its own thread, which
    /// on macOS waits for that same callback to finish and never returns.
    #[test]
    fn a_file_event_does_not_hold_its_registration() {
        let watched = watched("event");
        let service = DataUpdateService::new();
        service
            .register(Arc::clone(&watched.engine), Arc::clone(&watched.data_file))
            .unwrap();
        std::thread::sleep(WATCHER_START);
        let registration = only_registration(&service);

        std::fs::write(&watched.path, b"version 2").unwrap();
        let started = watched.started.recv_timeout(WATCHER_WAIT);
        // The service's list and this test hold the registration.
        let held = Arc::strong_count(&registration);
        drop(watched.finish);

        assert!(started.is_ok(), "the watcher did not refresh the engine");
        assert_eq!(held, 2, "the watcher's callback holds the registration");
        drop(registration);
        drop(service);
        let _ = std::fs::remove_dir_all(&watched.dir);
    }

    /// Dropping the engine drops its registration at the next prune, and with
    /// it the watcher the registration owns.
    #[test]
    fn dropping_the_engine_drops_its_registration_and_watcher() {
        let watched = watched("drop");
        let service = DataUpdateService::new();
        service
            .register(Arc::clone(&watched.engine), Arc::clone(&watched.data_file))
            .unwrap();
        let registration = {
            let registration = only_registration(&service);
            assert!(
                registration.watcher.lock().unwrap().is_some(),
                "no watcher was installed"
            );
            Arc::downgrade(&registration)
        };

        drop(watched.engine);
        assert_eq!(service.registered_count(), 0);

        // A scheduler round that began before the prune may hold the
        // registration until the round ends.
        let start = Instant::now();
        while registration.strong_count() > 0 && start.elapsed() < WATCHER_WAIT {
            std::thread::sleep(WATCHER_POLL);
        }
        assert!(
            registration.upgrade().is_none(),
            "the registration and its watcher outlived the engine"
        );
        drop(service);
        let _ = std::fs::remove_dir_all(&watched.dir);
    }

    /// An update URL on this machine that counts the connections made to it
    /// and closes each at once, so a poll of it fails straight away.
    fn counting_url() -> (String, Arc<std::sync::atomic::AtomicUsize>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/datafile", listener.local_addr().unwrap());
        let connections = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = Arc::clone(&connections);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                counted.fetch_add(1, Ordering::SeqCst);
                drop(stream);
            }
        });
        (url, connections)
    }

    /// Given the only reference to an engine, the service polls nothing on
    /// start-up and installs no watcher or schedule, as the engine is dropped
    /// when `register` returns. Given a reference the caller keeps, the same
    /// configuration is polled and watched, so the test reaches both.
    #[test]
    fn the_only_reference_to_an_engine_is_not_registered() {
        let (url, connections) = counting_url();
        let polled = |config: crate::data_file::DataFileConfigurationBuilder| {
            config.data_update_url(url.clone()).update_on_startup(true)
        };
        let service = DataUpdateService::new();

        let only = watched_with("only", polled);
        let status = service.register(only.engine, Arc::clone(&only.data_file));
        assert_eq!(status.unwrap(), AutoUpdateStatus::NotNeeded);
        assert_eq!(
            connections.load(Ordering::SeqCst),
            0,
            "the start-up poll ran"
        );
        assert!(
            only.data_file.last_applied_modified().is_none(),
            "a watcher was installed"
        );
        assert!(!only.data_file.is_registered());
        assert!(service.inner.registrations.lock().unwrap().is_empty());
        assert!(
            service.scheduler.lock().unwrap().is_none(),
            "the scheduler started"
        );

        let kept = watched_with("kept", polled);
        let status = service.register(Arc::clone(&kept.engine), Arc::clone(&kept.data_file));
        assert_eq!(status.unwrap_err().status, AutoUpdateStatus::HttpsError);
        assert!(
            connections.load(Ordering::SeqCst) > 0,
            "no start-up poll ran"
        );
        assert!(
            only_registration(&service)
                .watcher
                .lock()
                .unwrap()
                .is_some(),
            "no watcher was installed"
        );
        assert!(service.scheduler.lock().unwrap().is_some());

        drop(kept.engine);
        drop(service);
        let _ = std::fs::remove_dir_all(&only.dir);
        let _ = std::fs::remove_dir_all(&kept.dir);
    }

    /// An engine whose refresh fails until the test allows it, and which
    /// counts the refreshes that worked.
    struct FailsUntilAllowed {
        filter: fiftyone_pipeline_core::EvidenceKeyFilterWhitelist,
        data_files: Vec<Arc<AspectEngineDataFile>>,
        allowed: std::sync::atomic::AtomicBool,
        refreshes: std::sync::atomic::AtomicUsize,
    }

    impl fiftyone_pipeline_core::FlowElement for FailsUntilAllowed {
        fn process(
            &self,
            _data: &mut fiftyone_pipeline_core::FlowData,
        ) -> fiftyone_pipeline_core::Result<()> {
            Ok(())
        }
        fn data_key(&self) -> &str {
            "fails-until-allowed"
        }
        fn evidence_key_filter(&self) -> &dyn fiftyone_pipeline_core::EvidenceKeyFilter {
            &self.filter
        }
        fn properties(&self) -> &[fiftyone_pipeline_core::PropertyMetaData] {
            &[]
        }
    }

    impl crate::AspectEngine for FailsUntilAllowed {
        fn data_source_tier(&self) -> &str {
            "Lite"
        }
        fn aspect_properties(&self) -> &[crate::AspectPropertyMetaData] {
            &[]
        }
    }

    impl OnPremiseAspectEngine for FailsUntilAllowed {
        fn data_files(&self) -> &[Arc<AspectEngineDataFile>] {
            &self.data_files
        }
        fn refresh(&self, _identifier: Option<&str>) -> fiftyone_pipeline_core::Result<()> {
            if !self.allowed.load(Ordering::SeqCst) {
                return Err(fiftyone_pipeline_core::Error::configuration(
                    "the new data cannot be used",
                ));
            }
            self.refreshes.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    /// data-updates.md lines 39 to 41: "If the updated data source cannot be
    /// used, the refresh MUST fail with an error, and the Engine MUST go on
    /// using the data source it had". A watched file whose refresh failed is
    /// therefore not the data the engine has, so a later programmatic check
    /// refreshes from it rather than answering that no update is needed. A
    /// further event for the same write is in progress, so the watcher does
    /// not try a write that failed again.
    #[test]
    fn a_watched_file_whose_refresh_failed_is_refreshed_by_a_later_check() {
        let dir = std::env::temp_dir().join(format!(
            "fiftyone-update-service-watched-failed-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("device.dat");
        std::fs::write(&path, b"version 1").unwrap();
        let built = std::fs::metadata(&path).unwrap().modified().unwrap();
        let data_file = Arc::new(AspectEngineDataFile::new(
            crate::DataFileConfiguration::builder(&path)
                .file_system_watcher_enabled(true)
                .build(),
        ));
        data_file.set_last_applied_modified(DateTime::<Utc>::from(built));
        let engine = Arc::new(FailsUntilAllowed {
            filter: fiftyone_pipeline_core::EvidenceKeyFilterWhitelist::new(Vec::<String>::new()),
            data_files: vec![Arc::clone(&data_file)],
            allowed: std::sync::atomic::AtomicBool::new(false),
            refreshes: std::sync::atomic::AtomicUsize::new(0),
        });
        let as_engine: Arc<dyn OnPremiseAspectEngine> = engine.clone();

        std::fs::write(&path, b"version 2").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(built + NEWER)
            .unwrap();

        let watched = ServiceHandle::refresh_from_watched_file(&as_engine, &data_file, &|| false);
        assert!(watched.is_err(), "the watched refresh fails, {watched:?}");
        let again = ServiceHandle::refresh_from_watched_file(&as_engine, &data_file, &|| false);
        assert_eq!(
            again.unwrap(),
            AutoUpdateStatus::InProgress,
            "a further event for the same write"
        );

        engine.allowed.store(true, Ordering::SeqCst);
        let checked = DataUpdateService::refresh_if_newer(&as_engine, &data_file, &path);
        assert_eq!(
            checked.unwrap(),
            AutoUpdateStatus::Success,
            "a later check refreshes from the file the watcher could not apply"
        );
        assert_eq!(engine.refreshes.load(Ordering::SeqCst), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Keeps a file that exists from opening for reading until it is
    /// dropped. Permissions 000 on Linux and macOS, and a handle open with no
    /// sharing on Windows.
    struct Unreadable {
        #[cfg(unix)]
        path: PathBuf,
        #[cfg(windows)]
        _held: std::fs::File,
    }

    impl Unreadable {
        /// `None` when the file still opens, as it does for root, so the
        /// test cannot reach the wait.
        fn new(path: &Path) -> Option<Self> {
            #[cfg(unix)]
            let unreadable = {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o000)).unwrap();
                Unreadable {
                    path: path.to_owned(),
                }
            };
            #[cfg(windows)]
            let unreadable = {
                use std::os::windows::fs::OpenOptionsExt;
                Unreadable {
                    _held: std::fs::File::options()
                        .read(true)
                        .share_mode(0)
                        .open(path)
                        .unwrap(),
                }
            };
            if std::fs::File::open(path).is_ok() {
                return None;
            }
            Some(unreadable)
        }
    }

    #[cfg(unix)]
    impl Drop for Unreadable {
        fn drop(&mut self) {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&self.path, std::fs::Permissions::from_mode(0o644));
        }
    }

    /// A watched data file newer than the one applied, in a folder of its
    /// own, with an engine whose refresh works and counts.
    fn newer_watched_file(
        name: &str,
    ) -> (
        PathBuf,
        PathBuf,
        DateTime<Utc>,
        Arc<AspectEngineDataFile>,
        Arc<FailsUntilAllowed>,
    ) {
        let dir = std::env::temp_dir().join(format!(
            "fiftyone-update-service-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("device.dat");
        std::fs::write(&path, b"version 1").unwrap();
        let built = std::fs::metadata(&path).unwrap().modified().unwrap();
        let data_file = Arc::new(AspectEngineDataFile::new(
            crate::DataFileConfiguration::builder(&path)
                .file_system_watcher_enabled(true)
                .build(),
        ));
        data_file.set_last_applied_modified(DateTime::<Utc>::from(built));
        let engine = Arc::new(FailsUntilAllowed {
            filter: fiftyone_pipeline_core::EvidenceKeyFilterWhitelist::new(Vec::<String>::new()),
            data_files: vec![Arc::clone(&data_file)],
            allowed: std::sync::atomic::AtomicBool::new(true),
            refreshes: std::sync::atomic::AtomicUsize::new(0),
        });
        std::fs::write(&path, b"version 2").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(built + NEWER)
            .unwrap();
        (dir, path, DateTime::<Utc>::from(built), data_file, engine)
    }

    /// A watched file that exists but does not open within the limit gives
    /// a timeout, applies nothing and records nothing as applied, so a
    /// programmatic check refreshes from it once it opens.
    #[test]
    fn a_watched_file_that_never_opens_times_out_and_a_later_check_applies_it() {
        let (dir, path, built, data_file, engine) = newer_watched_file("watched-timeout");
        let as_engine: Arc<dyn OnPremiseAspectEngine> = engine.clone();
        let Some(unreadable) = Unreadable::new(&path) else {
            eprintln!("skipped: the file still opens for this user, so it cannot time out");
            let _ = std::fs::remove_dir_all(&dir);
            return;
        };

        let limit = Duration::from_millis(300);
        let started = Instant::now();
        let watched = ServiceHandle::refresh_from_watched_file_within(
            &as_engine,
            &data_file,
            &|| false,
            limit,
            Duration::from_millis(50),
        );
        let took = started.elapsed();
        assert_eq!(watched.unwrap(), AutoUpdateStatus::Timeout);
        assert!(took >= limit, "the wait ended after {took:?}");
        assert_eq!(engine.refreshes.load(Ordering::SeqCst), 0);
        assert_eq!(data_file.last_applied_modified(), Some(built));

        drop(unreadable);
        let checked = DataUpdateService::refresh_if_newer(&as_engine, &data_file, &path);
        assert_eq!(
            checked.unwrap(),
            AutoUpdateStatus::Success,
            "a later check refreshes from the file the watcher could not open"
        );
        assert_eq!(engine.refreshes.load(Ordering::SeqCst), 1);
        assert!(data_file.last_applied_modified() > Some(built));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A wait for a watched file that the stop closure ends gives
    /// NotNeeded, long before the limit, and applies nothing.
    #[test]
    fn a_stopped_wait_for_a_watched_file_is_not_needed() {
        let (dir, path, built, data_file, engine) = newer_watched_file("watched-stopped");
        let as_engine: Arc<dyn OnPremiseAspectEngine> = engine.clone();
        let Some(unreadable) = Unreadable::new(&path) else {
            eprintln!("skipped: the file still opens for this user, so it is not waited for");
            let _ = std::fs::remove_dir_all(&dir);
            return;
        };

        let stopped = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stopper = {
            let stopped = Arc::clone(&stopped);
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(200));
                stopped.store(true, Ordering::SeqCst);
            })
        };
        let started = Instant::now();
        let watched = ServiceHandle::refresh_from_watched_file_within(
            &as_engine,
            &data_file,
            &|| stopped.load(Ordering::SeqCst),
            Duration::from_secs(60),
            Duration::from_millis(50),
        );
        let took = started.elapsed();
        stopper.join().unwrap();
        assert_eq!(watched.unwrap(), AutoUpdateStatus::NotNeeded);
        assert!(
            took < Duration::from_secs(10),
            "the wait took {took:?}, so the stop closure did not end it"
        );
        assert_eq!(engine.refreshes.load(Ordering::SeqCst), 0);
        assert_eq!(data_file.last_applied_modified(), Some(built));
        drop(unreadable);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
