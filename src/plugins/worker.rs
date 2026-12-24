// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Rhai hooks off the interface thread (STAGE-V141 #3, roadmap §5.4 / §8.1).
//!
//! [`PluginHost`] owns one worker thread that runs every plugin script. The interface only
//! queues work and never waits for a script:
//!
//! - **Hook events** go into a bounded queue ([`EVENT_QUEUE_CAPACITY`]). When it is full the
//!   **oldest event is dropped** (a burst of spots or frequency changes keeps the newest
//!   state); drops are counted and logged at most once per [`DROP_REPORT_INTERVAL`].
//! - **Management** (enable/disable, reload, `on_startup`) shares the same FIFO, so it stays in
//!   order with the events, but is never dropped.
//! - Plugin metadata (loaded scripts, defined hooks) is published by swapping an `Arc`, and the
//!   buffers that scripts write to (notifications, commands, log) are locked only for a single
//!   push or drain — never for the length of a script.
//! - When a script leaves a notification or a command, or a reload finishes, the worker calls
//!   the wake signal (the interface repaints only when there is something to show).
//! - A script error, the 50 ms budget ([`super::api::HOOK_TIME_BUDGET`]) or a panic in one hook
//!   does not stop the worker. Panics are caught with `catch_unwind` where the build unwinds;
//!   the release profile uses `panic = "abort"`, where a panic ends the process as everywhere
//!   else in the application.
//! - [`PluginHost::shutdown`] (also on drop) stops the worker deterministically: queued work is
//!   discarded, the running script finishes within its budget and the thread is joined.
//!
//! Plugins keep their existing limits: the time and operation budgets, and no TX/PTT rights —
//! `send_cw` / `send_voice` stay commands that the interface checks against the operator gates.

use super::bridge::{PluginCommand, PluginSnapshot};
use super::{
    ContestQsoHookContext, DecodeHookContext, PluginEngine, PluginEvalError, PluginInfo,
    PluginState, QsoHookContext, SpotAlertHookContext, api,
};
use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError, RwLock, mpsc};
use std::time::{Duration, Instant};

/// Hook events waiting for the worker; above this the oldest event is dropped.
pub const EVENT_QUEUE_CAPACITY: usize = 256;
/// Dropped events are reported at most this often.
pub const DROP_REPORT_INTERVAL: Duration = Duration::from_secs(10);
/// Longest [`PluginHost::eval`] waits for the worker.
const EVAL_TIMEOUT: Duration = Duration::from_secs(5);

/// A hook call with its arguments, run by the worker.
#[derive(Debug, Clone)]
pub enum PluginHook {
    QsoLogged(QsoHookContext),
    BandOpened(String),
    WorkspaceChanged(String),
    DxSpot {
        spotter: String,
        dx_call: String,
        freq_khz: f64,
        band: String,
        comment: String,
        is_ft8: bool,
    },
    RigState {
        freq_mhz: f64,
        mode: String,
        connected: bool,
    },
    PotaInfo {
        reference: String,
        name: String,
        active: bool,
    },
    SotaInfo {
        reference: String,
        name: String,
        points: i64,
    },
    ContestQso(ContestQsoHookContext),
    WsjtxDecode(DecodeHookContext),
    SpotBadge {
        dx_call: String,
        band: String,
        freq_khz: f64,
        badge: String,
    },
    SpotAlert(SpotAlertHookContext),
}

impl PluginHook {
    /// Name of the script function this event calls.
    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            Self::QsoLogged(_) => "on_qso_logged",
            Self::BandOpened(_) => "on_band_opened",
            Self::WorkspaceChanged(_) => "on_workspace_changed",
            Self::DxSpot { .. } => "on_dx_spot",
            Self::RigState { .. } => "on_rig_state",
            Self::PotaInfo { .. } => "on_pota_info",
            Self::SotaInfo { .. } => "on_sota_info",
            Self::ContestQso(_) => "on_contest_qso",
            Self::WsjtxDecode(_) => "on_wsjtx_decode",
            Self::SpotBadge { .. } => "on_spot_badge",
            Self::SpotAlert(_) => "on_spot_alert",
        }
    }

    fn run(&self, engine: &PluginEngine) {
        match self {
            Self::QsoLogged(ctx) => engine.run_on_qso_logged(ctx),
            Self::BandOpened(band) => engine.run_on_band_opened(band),
            Self::WorkspaceChanged(name) => engine.run_on_workspace_changed(name),
            Self::DxSpot {
                spotter,
                dx_call,
                freq_khz,
                band,
                comment,
                is_ft8,
            } => engine.run_on_dx_spot(spotter, dx_call, *freq_khz, band, comment, *is_ft8),
            Self::RigState {
                freq_mhz,
                mode,
                connected,
            } => engine.run_on_rig_state(*freq_mhz, mode, *connected),
            Self::PotaInfo {
                reference,
                name,
                active,
            } => engine.run_on_pota_info(reference, name, *active),
            Self::SotaInfo {
                reference,
                name,
                points,
            } => engine.run_on_sota_info(reference, name, *points),
            Self::ContestQso(ctx) => engine.run_on_contest_qso(ctx),
            Self::WsjtxDecode(ctx) => engine.run_on_wsjtx_decode(ctx),
            Self::SpotBadge {
                dx_call,
                band,
                freq_khz,
                badge,
            } => engine.run_on_spot_badge(dx_call, band, *freq_khz, badge),
            Self::SpotAlert(alert) => engine.run_on_spot_alert(alert),
        }
    }
}

enum Job {
    SetEnabled(bool),
    SetDisabled(HashSet<String>),
    LoadDir(PathBuf),
    Startup(Arc<PluginSnapshot>),
    Hook(PluginHook, Arc<PluginSnapshot>),
    Eval(EvalJob),
}

/// `PluginHost::eval`: źródło, migawka z chwili wywołania i flaga anulowania ustawiana, gdy
/// wywołujący przestał czekać (przeterminowany skrypt nie wykonuje się z opóźnieniem).
struct EvalJob {
    source: String,
    snapshot: Arc<PluginSnapshot>,
    cancelled: Arc<AtomicBool>,
    reply: mpsc::Sender<Result<(), PluginEvalError>>,
}

#[derive(Default)]
struct Queue {
    jobs: VecDeque<Job>,
    /// Number of `Job::Hook` entries in `jobs`.
    events: usize,
    /// The worker is waiting with nothing to do.
    idle: bool,
    /// The worker thread was started (set under the queue lock, read by `wait_idle`).
    started: bool,
    shutdown: bool,
    dropped_since_report: u64,
    last_drop_report: Option<Instant>,
}

type WakeFn = Arc<dyn Fn() + Send + Sync>;

struct Shared {
    queue: Mutex<Queue>,
    signal: Condvar,
    dropped_total: AtomicU64,
    enabled: AtomicBool,
    /// Reloads queued but not finished: hooks are unknown until the scripts are compiled.
    loads_pending: AtomicUsize,
    /// `shutdown()` ran: no hook may run any more.
    stopped: AtomicBool,
    infos: RwLock<Arc<Vec<PluginInfo>>>,
    hooks: RwLock<Arc<HashSet<String>>>,
    wake: RwLock<Option<WakeFn>>,
}

impl Shared {
    fn lock_queue(&self) -> std::sync::MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wake(&self) {
        let wake = self
            .wake
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(wake) = wake {
            wake();
        }
    }
}

/// Runs plugin scripts on a dedicated worker thread; see the module documentation.
pub struct PluginHost {
    shared: Arc<Shared>,
    state: Arc<PluginState>,
    api: Arc<api::ApiState>,
    /// The engine until the worker starts (lazily, on the first job).
    engine: Mutex<Option<PluginEngine>>,
    worker: Mutex<Option<std::thread::JoinHandle<()>>>,
    /// Snapshot set by the interface; each hook event carries the current one.
    ui_snapshot: Mutex<Arc<PluginSnapshot>>,
}

impl Default for PluginHost {
    fn default() -> Self {
        Self::new()
    }
}

impl PluginHost {
    /// Creates the host. No thread runs until the first job is queued.
    #[must_use]
    pub fn new() -> Self {
        let engine = PluginEngine::new();
        Self {
            shared: Arc::new(Shared {
                queue: Mutex::new(Queue::default()),
                signal: Condvar::new(),
                dropped_total: AtomicU64::new(0),
                enabled: AtomicBool::new(engine.is_enabled()),
                loads_pending: AtomicUsize::new(0),
                stopped: AtomicBool::new(false),
                infos: RwLock::new(Arc::new(Vec::new())),
                hooks: RwLock::new(Arc::new(HashSet::new())),
                wake: RwLock::new(None),
            }),
            state: Arc::clone(&engine.state),
            api: Arc::clone(&engine.api),
            engine: Mutex::new(Some(engine)),
            worker: Mutex::new(None),
            ui_snapshot: Mutex::new(Arc::new(PluginSnapshot::default())),
        }
    }

    /// Called by the worker when a script left output or a reload finished.
    pub fn set_wake_signal(&self, wake: impl Fn() + Send + Sync + 'static) {
        *self
            .shared
            .wake
            .write()
            .unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(wake));
    }

    /// Enables or disables running hooks (scripts stay loaded).
    pub fn set_enabled(&self, enabled: bool) {
        self.shared.enabled.store(enabled, Ordering::Release);
        self.push(Job::SetEnabled(enabled));
    }

    pub fn is_enabled(&self) -> bool {
        self.shared.enabled.load(Ordering::Acquire)
    }

    /// Turns single plugins off by name; the others run.
    pub fn set_disabled(&self, disabled: HashSet<String>) {
        // The hook list is out of date until the worker rebuilds it, as during a reload.
        self.shared.loads_pending.fetch_add(1, Ordering::AcqRel);
        self.push(Job::SetDisabled(disabled));
    }

    /// Reloads every `*.rhai` script from `dir` on the worker.
    pub fn load_dir(&self, dir: &Path) {
        self.shared.loads_pending.fetch_add(1, Ordering::AcqRel);
        self.push(Job::LoadDir(dir.to_path_buf()));
    }

    /// Runs `on_startup()` in every plugin (never dropped).
    pub fn run_startup(&self) {
        let snapshot = self.current_snapshot();
        self.push(Job::Startup(snapshot));
    }

    /// Queues a hook event for the worker. Returns at once; skipped when plugins are off or no
    /// loaded script defines the hook.
    pub fn dispatch(&self, hook: PluginHook) {
        if !self.has_hook(hook.name()) {
            return;
        }
        let snapshot = self.current_snapshot();
        self.push(Job::Hook(hook, snapshot));
    }

    /// Queues `on_qso_logged(call_sign, band, mode, freq_mhz, is_atno)`.
    pub fn run_on_qso_logged(&self, ctx: &QsoHookContext) {
        if self.has_hook("on_qso_logged") {
            self.dispatch(PluginHook::QsoLogged(ctx.clone()));
        }
    }

    /// Queues `on_band_opened(band)`.
    pub fn run_on_band_opened(&self, band: &str) {
        if self.has_hook("on_band_opened") {
            self.dispatch(PluginHook::BandOpened(band.to_string()));
        }
    }

    /// Queues `on_workspace_changed(name)`.
    pub fn run_on_workspace_changed(&self, name: &str) {
        if self.has_hook("on_workspace_changed") {
            self.dispatch(PluginHook::WorkspaceChanged(name.to_string()));
        }
    }

    /// Queues `on_dx_spot(spotter, dx_call, freq_khz, band, comment, is_ft8)`.
    pub fn run_on_dx_spot(
        &self,
        spotter: &str,
        dx_call: &str,
        freq_khz: f64,
        band: &str,
        comment: &str,
        is_ft8: bool,
    ) {
        if self.has_hook("on_dx_spot") {
            self.dispatch(PluginHook::DxSpot {
                spotter: spotter.to_string(),
                dx_call: dx_call.to_string(),
                freq_khz,
                band: band.to_string(),
                comment: comment.to_string(),
                is_ft8,
            });
        }
    }

    /// Queues `on_rig_state(freq_mhz, mode, connected)`.
    pub fn run_on_rig_state(&self, freq_mhz: f64, mode: &str, connected: bool) {
        if self.has_hook("on_rig_state") {
            self.dispatch(PluginHook::RigState {
                freq_mhz,
                mode: mode.to_string(),
                connected,
            });
        }
    }

    /// Queues `on_pota_info(reference, name, active)`.
    pub fn run_on_pota_info(&self, reference: &str, name: &str, active: bool) {
        if self.has_hook("on_pota_info") {
            self.dispatch(PluginHook::PotaInfo {
                reference: reference.to_string(),
                name: name.to_string(),
                active,
            });
        }
    }

    /// Queues `on_sota_info(reference, name, points)`.
    pub fn run_on_sota_info(&self, reference: &str, name: &str, points: i64) {
        if self.has_hook("on_sota_info") {
            self.dispatch(PluginHook::SotaInfo {
                reference: reference.to_string(),
                name: name.to_string(),
                points,
            });
        }
    }

    /// Queues `on_contest_qso(call_sign, band, mode, sent, received, contest)`.
    pub fn run_on_contest_qso(&self, ctx: &ContestQsoHookContext) {
        if self.has_hook("on_contest_qso") {
            self.dispatch(PluginHook::ContestQso(ctx.clone()));
        }
    }

    /// Queues `on_wsjtx_decode(call_sign, grid, snr, freq_hz, message, is_cq, mark)`.
    pub fn run_on_wsjtx_decode(&self, ctx: &DecodeHookContext) {
        if self.has_hook("on_wsjtx_decode") {
            self.dispatch(PluginHook::WsjtxDecode(ctx.clone()));
        }
    }

    /// Queues `on_spot_badge(dx_call, band, freq_khz, badge)`.
    pub fn run_on_spot_badge(&self, dx_call: &str, band: &str, freq_khz: f64, badge: &str) {
        if self.has_hook("on_spot_badge") {
            self.dispatch(PluginHook::SpotBadge {
                dx_call: dx_call.to_string(),
                band: band.to_string(),
                freq_khz,
                badge: badge.to_string(),
            });
        }
    }

    /// Queues `on_spot_alert(dx_call, freq_khz, band, mode, status, rules)`.
    pub fn run_on_spot_alert(&self, alert: impl FnOnce() -> SpotAlertHookContext) {
        if self.has_hook("on_spot_alert") {
            self.dispatch(PluginHook::SpotAlert(alert()));
        }
    }

    /// Whether `hook` may run: plugins are on and a loaded script defines it (or a reload is
    /// still running, when the answer is not known yet). Lets callers skip preparing arguments.
    pub fn has_hook(&self, hook: &str) -> bool {
        self.is_enabled()
            && !self.shared.stopped.load(Ordering::Acquire)
            && (self.shared.loads_pending.load(Ordering::Acquire) > 0
                || self
                    .shared
                    .hooks
                    .read()
                    .unwrap_or_else(PoisonError::into_inner)
                    .contains(hook))
    }

    /// Scripts found by the last finished reload (published by the worker).
    pub fn infos(&self) -> Arc<Vec<PluginInfo>> {
        Arc::clone(
            &self
                .shared
                .infos
                .read()
                .unwrap_or_else(PoisonError::into_inner),
        )
    }

    /// Hook events dropped because the queue was full, since the host was created.
    pub fn dropped_events(&self) -> u64 {
        self.shared.dropped_total.load(Ordering::Relaxed)
    }

    /// Sets the state plugin getters see for the next hook events.
    pub fn set_snapshot(&self, snapshot: PluginSnapshot) {
        *self
            .ui_snapshot
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Arc::new(snapshot);
    }

    /// Copy of the snapshot last set by the interface.
    pub fn snapshot(&self) -> PluginSnapshot {
        PluginSnapshot::clone(&self.current_snapshot())
    }

    fn current_snapshot(&self) -> Arc<PluginSnapshot> {
        Arc::clone(
            &self
                .ui_snapshot
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        )
    }

    /// Takes the commands queued by scripts.
    pub fn drain_commands(&self) -> Vec<PluginCommand> {
        std::mem::take(
            &mut *self
                .state
                .commands
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        )
    }

    /// Takes the `notify(...)` messages of scripts.
    pub fn drain_notifications(&self) -> Vec<String> {
        std::mem::take(
            &mut *self
                .state
                .notifications
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        )
    }

    /// Takes the plugin log (script `log(...)` lines and errors).
    pub fn drain_log(&self) -> Vec<String> {
        std::mem::take(
            &mut *self
                .state
                .log
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        )
    }

    /// Number shown to scripts by `qso_count()`.
    pub fn set_qso_count(&self, count: i64) {
        self.state.qso_count.store(count, Ordering::Relaxed);
    }

    /// Answers for `worked_before` and `dxcc_of`.
    pub fn set_queries(&self, queries: Arc<dyn api::PluginQueries>) {
        self.api.set_queries(queries);
    }

    /// Band plan used by `bandplan_mode`.
    pub fn set_bandplan(&self, plan: crate::core::bandplan::BandPlan) {
        self.api.set_bandplan(plan);
    }

    /// Interface language code returned by `language()`.
    pub fn set_language(&self, code: &str) {
        self.api.set_language(code);
    }

    /// Compiles and runs `source` on the worker and waits for the result (tests, previews).
    /// The script runs in the same Rhai sandbox and budgets as plugin files (no file system,
    /// network or process access; no TX rights). Not for the frame loop: unlike every other
    /// method it waits for the script.
    pub fn eval(&self, source: &str) -> Result<(), PluginEvalError> {
        self.eval_with_timeout(source, EVAL_TIMEOUT)
    }

    /// [`Self::eval`] with a chosen wait. The script sees the current interface snapshot; when
    /// the wait ends first, the job is cancelled and never runs later.
    fn eval_with_timeout(&self, source: &str, timeout: Duration) -> Result<(), PluginEvalError> {
        let (reply, result) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        self.push(Job::Eval(EvalJob {
            source: source.to_string(),
            snapshot: self.current_snapshot(),
            cancelled: Arc::clone(&cancelled),
            reply,
        }));
        result.recv_timeout(timeout).unwrap_or_else(|_| {
            cancelled.store(true, Ordering::Release);
            Err(PluginEvalError::Execution(
                "plugin worker did not answer".to_string(),
            ))
        })
    }

    /// Waits until the queue is empty and the worker is idle; `false` on timeout.
    pub fn wait_idle(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut queue = self.shared.lock_queue();
        loop {
            if queue.jobs.is_empty() && (queue.idle || !queue.started || queue.shutdown) {
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            queue = self
                .shared
                .signal
                .wait_timeout(queue, deadline - now)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Stops the worker: queued work is discarded, the running script ends within its time
    /// budget and the thread is joined. Later jobs are ignored. Safe to call more than once.
    pub fn shutdown(&self) {
        // Under the worker lock: `ensure_worker` either ran before (and its thread is joined
        // here) or sees `shutdown` and starts nothing (audyt MED-06).
        let handle = {
            let mut worker = self.worker.lock().unwrap_or_else(PoisonError::into_inner);
            {
                let mut queue = self.shared.lock_queue();
                queue.shutdown = true;
                queue.jobs.clear();
                queue.events = 0;
            }
            // Discarded reloads never finish: hooks are no longer "unknown".
            self.shared.loads_pending.store(0, Ordering::Release);
            self.shared.stopped.store(true, Ordering::Release);
            worker.take()
        };
        self.shared.signal.notify_all();
        if let Some(handle) = handle
            && handle.join().is_err()
        {
            log::error!("plugin worker ended with a panic");
        }
    }

    fn push(&self, job: Job) {
        let mut report = None;
        {
            let mut queue = self.shared.lock_queue();
            if queue.shutdown {
                return;
            }
            if matches!(job, Job::Hook(..)) {
                if queue.events >= EVENT_QUEUE_CAPACITY
                    && let Some(oldest) = queue.jobs.iter().position(|j| matches!(j, Job::Hook(..)))
                {
                    queue.jobs.remove(oldest);
                    queue.events -= 1;
                    queue.dropped_since_report += 1;
                    let total = self.shared.dropped_total.fetch_add(1, Ordering::Relaxed) + 1;
                    let now = Instant::now();
                    if queue
                        .last_drop_report
                        .is_none_or(|last| now.duration_since(last) >= DROP_REPORT_INTERVAL)
                    {
                        report = Some((queue.dropped_since_report, total));
                        queue.dropped_since_report = 0;
                        queue.last_drop_report = Some(now);
                    }
                }
                queue.events += 1;
            }
            queue.jobs.push_back(job);
        }
        if let Some((dropped, total)) = report {
            log::warn!(
                "plugin hook queue full ({EVENT_QUEUE_CAPACITY}): dropped {dropped} oldest event(s), {total} in total"
            );
        }
        self.ensure_worker();
        self.shared.signal.notify_all();
    }

    fn ensure_worker(&self) {
        let mut worker = self.worker.lock().unwrap_or_else(PoisonError::into_inner);
        if worker.is_some() || self.shared.lock_queue().shutdown {
            return;
        }
        let Some(engine) = self
            .engine
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        else {
            return;
        };
        let shared = Arc::clone(&self.shared);
        match std::thread::Builder::new()
            .name("splog-plugins".to_string())
            .spawn(move || worker_loop(engine, &shared))
        {
            Ok(handle) => {
                *worker = Some(handle);
                self.shared.lock_queue().started = true;
            }
            Err(e) => {
                log::error!("cannot start the plugin worker: {e}");
                let mut queue = self.shared.lock_queue();
                queue.shutdown = true;
                queue.jobs.clear();
                queue.events = 0;
            }
        }
    }
}

impl Drop for PluginHost {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn worker_loop(mut engine: PluginEngine, shared: &Shared) {
    loop {
        let job = {
            let mut queue = shared.lock_queue();
            loop {
                if queue.shutdown {
                    queue.idle = true;
                    drop(queue);
                    shared.signal.notify_all();
                    return;
                }
                if let Some(job) = queue.jobs.pop_front() {
                    if matches!(job, Job::Hook(..)) {
                        queue.events -= 1;
                    }
                    queue.idle = false;
                    break job;
                }
                queue.idle = true;
                shared.signal.notify_all();
                queue = shared
                    .signal
                    .wait(queue)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        };

        let reloads = matches!(job, Job::LoadDir(_) | Job::SetDisabled(_));
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            run_job(&mut engine, shared, job);
        }));
        if let Err(panic) = outcome {
            let message = panic
                .downcast_ref::<&str>()
                .map(|s| (*s).to_string())
                .or_else(|| panic.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "unknown panic".to_string());
            engine.reset_call_budget();
            engine.push_log(format!(
                "[plugin worker] hook stopped by a panic: {message}"
            ));
            log::error!("plugin hook panicked: {message}");
            if reloads {
                shared.loads_pending.fetch_sub(1, Ordering::AcqRel);
            }
        }
        if reloads || engine.state.has_output() {
            shared.wake();
        }
    }
}

fn run_job(engine: &mut PluginEngine, shared: &Shared, job: Job) {
    match job {
        Job::SetEnabled(enabled) => engine.set_enabled(enabled),
        Job::SetDisabled(disabled) => {
            engine.set_disabled(disabled);
            *shared.hooks.write().unwrap_or_else(PoisonError::into_inner) =
                Arc::new(engine.hook_names());
            shared.loads_pending.fetch_sub(1, Ordering::AcqRel);
        }
        Job::LoadDir(dir) => {
            engine.load_dir(&dir);
            *shared.infos.write().unwrap_or_else(PoisonError::into_inner) =
                Arc::new(engine.infos().to_vec());
            *shared.hooks.write().unwrap_or_else(PoisonError::into_inner) =
                Arc::new(engine.hook_names());
            shared.loads_pending.fetch_sub(1, Ordering::AcqRel);
        }
        Job::Startup(snapshot) => {
            engine.install_snapshot(snapshot);
            engine.run_startup();
        }
        Job::Hook(hook, snapshot) => {
            engine.install_snapshot(snapshot);
            hook.run(engine);
        }
        Job::Eval(job) => {
            if job.cancelled.load(Ordering::Acquire) {
                return;
            }
            engine.install_snapshot(job.snapshot);
            let result = engine.eval(&job.source);
            // Wybudzenie przed odpowiedzią: gdy `eval()` wraca, interfejs już wie o wyniku
            // skryptu (wcześniej odpowiedź wyprzedzała wybudzenie z pętli workera).
            if engine.state.has_output() {
                shared.wake();
            }
            let _ = job.reply.send(result);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    /// Plugin queries with test behaviour: `SLOW` sleeps, `GATE` blocks once until released,
    /// `PANIC` panics. Everything else answers at once.
    #[derive(Default)]
    struct TestQueries {
        gate: Mutex<Option<mpsc::Receiver<()>>>,
        entered_gate: Mutex<Option<mpsc::Sender<()>>>,
        slow: Duration,
        calls: AtomicUsize,
    }

    impl api::PluginQueries for TestQueries {
        fn worked_before(&self, callsign: &str, _: Option<&str>, _: Option<&str>) -> Option<bool> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            match callsign {
                "PANIC" => panic!("test panic inside a plugin query"),
                "SLOW" => std::thread::sleep(self.slow),
                "GATE" => {
                    let gate = self.gate.lock().unwrap().take();
                    if let Some(gate) = gate {
                        if let Some(entered) = self.entered_gate.lock().unwrap().take() {
                            let _ = entered.send(());
                        }
                        let _ = gate.recv_timeout(Duration::from_secs(10));
                    }
                }
                _ => {}
            }
            Some(false)
        }

        fn dxcc_of(&self, _: &str) -> Option<api::DxccInfo> {
            None
        }
    }

    fn host_with_script(
        source: &str,
        queries: Arc<TestQueries>,
    ) -> (PluginHost, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("test.rhai"), source).unwrap();
        let host = PluginHost::new();
        host.set_queries(queries);
        host.load_dir(dir.path());
        assert!(host.wait_idle(Duration::from_secs(10)));
        assert!(host.infos().iter().all(|i| i.loaded), "{:?}", host.infos());
        (host, dir)
    }

    fn rig_state(i: usize) -> PluginHook {
        PluginHook::RigState {
            freq_mhz: i as f64,
            mode: format!("M{i}"),
            connected: true,
        }
    }

    /// Blocks the worker inside the first hook call until the returned sender is used.
    fn block_worker(host: &PluginHost, queries: &TestQueries) -> mpsc::Sender<()> {
        let (release, gate) = mpsc::channel();
        let (entered_tx, entered) = mpsc::channel();
        *queries.gate.lock().unwrap() = Some(gate);
        *queries.entered_gate.lock().unwrap() = Some(entered_tx);
        host.dispatch(PluginHook::BandOpened("GATE".to_string()));
        entered
            .recv_timeout(Duration::from_secs(10))
            .expect("the worker entered the blocking hook");
        release
    }

    #[test]
    fn v141_host_starts_no_thread_until_the_first_job() {
        let host = PluginHost::new();
        assert!(host.worker.lock().unwrap().is_none());
        // Plugins off or no script defines the hook: nothing is queued, no thread.
        host.run_on_band_opened("20m");
        assert!(host.worker.lock().unwrap().is_none());
        assert!(host.wait_idle(Duration::from_millis(10)));
    }

    /// Queuing hooks from the interface never waits for a script, even one close to the
    /// 50 ms budget, and every queued hook still runs on the worker.
    #[test]
    fn v141_dispatch_from_the_interface_does_not_wait_for_a_slow_script() {
        let queries = Arc::new(TestQueries {
            slow: Duration::from_millis(40),
            ..TestQueries::default()
        });
        let (host, _dir) = host_with_script(
            r#"fn on_rig_state(f, m, c) { worked_before("SLOW"); log("rig " + m); }"#,
            Arc::clone(&queries),
        );

        let started = Instant::now();
        for i in 0..10 {
            host.run_on_rig_state(i as f64, &format!("M{i}"), true);
        }
        let dispatch = started.elapsed();
        assert!(
            dispatch < Duration::from_millis(30),
            "10 dispatches took {dispatch:?} although each script runs ~40 ms"
        );

        assert!(host.wait_idle(Duration::from_secs(10)));
        assert!(
            started.elapsed() >= Duration::from_millis(400),
            "scripts ran on the worker"
        );
        let log = host.drain_log();
        let expected: Vec<String> = (0..10).map(|i| format!("rig M{i}")).collect();
        assert_eq!(log, expected);
        assert_eq!(host.dropped_events(), 0);
    }

    /// A full queue drops the oldest events; the newest ones run, in order.
    #[test]
    fn v141_full_queue_drops_the_oldest_events() {
        let queries = Arc::new(TestQueries::default());
        let (host, _dir) = host_with_script(
            r"
            fn on_band_opened(b) { worked_before(b); }
            fn on_rig_state(f, m, c) { log(m); }
            ",
            Arc::clone(&queries),
        );
        let release = block_worker(&host, &queries);

        let extra = 10;
        for i in 0..EVENT_QUEUE_CAPACITY + extra {
            host.dispatch(rig_state(i));
        }
        // Management is never dropped, even with a full event queue.
        host.set_enabled(true);
        assert_eq!(host.dropped_events(), extra as u64);
        assert_eq!(host.shared.lock_queue().events, EVENT_QUEUE_CAPACITY);

        release.send(()).unwrap();
        assert!(host.wait_idle(Duration::from_secs(10)));
        let log = host.drain_log();
        let expected: Vec<String> = (extra..EVENT_QUEUE_CAPACITY + extra)
            .map(|i| format!("M{i}"))
            .collect();
        assert_eq!(log, expected, "the newest events ran, in order");
    }

    /// Plugin management does not wait for a running script.
    #[test]
    fn v141_management_does_not_wait_for_a_running_script() {
        let queries = Arc::new(TestQueries::default());
        let (host, dir) = host_with_script(
            r#"fn on_band_opened(b) { worked_before(b); notify("done " + b); }"#,
            Arc::clone(&queries),
        );
        let release = block_worker(&host, &queries);

        let started = Instant::now();
        host.set_enabled(false);
        host.set_enabled(true);
        host.load_dir(dir.path());
        host.run_startup();
        let _ = host.infos();
        let _ = host.has_hook("on_band_opened");
        let _ = host.drain_log();
        let _ = host.drain_commands();
        let _ = host.drain_notifications();
        host.set_language("en");
        host.set_snapshot(PluginSnapshot::default());
        let elapsed = started.elapsed();
        assert!(
            elapsed < Duration::from_millis(50),
            "management waited {elapsed:?} for a running script"
        );

        release.send(()).unwrap();
        assert!(host.wait_idle(Duration::from_secs(10)));
        assert_eq!(host.drain_notifications(), ["done GATE"]);
    }

    /// An error, the time budget or a panic in one hook does not stop the worker.
    #[test]
    fn v141_failing_scripts_do_not_stop_the_worker() {
        let queries = Arc::new(TestQueries {
            slow: Duration::from_millis(5),
            ..TestQueries::default()
        });
        let (host, _dir) = host_with_script(
            r#"
            fn on_band_opened(b) {
                if b == "err" { throw "boom"; }
                if b == "slow" { loop { worked_before("SLOW"); } }
                if b == "spin" { loop { } }
                if b == "panic" { worked_before("PANIC"); }
                log("ok " + b);
            }
            "#,
            Arc::clone(&queries),
        );
        let woken = Arc::new(AtomicUsize::new(0));
        let w = Arc::clone(&woken);
        host.set_wake_signal(move || {
            w.fetch_add(1, Ordering::SeqCst);
        });

        let mut cases = vec!["err", "slow", "spin"];
        if cfg!(panic = "unwind") {
            cases.push("panic");
        }
        for case in &cases {
            let started = Instant::now();
            host.run_on_band_opened(case);
            host.run_on_band_opened(&format!("after-{case}"));
            assert!(host.wait_idle(Duration::from_secs(10)));
            assert!(
                started.elapsed() < Duration::from_secs(3),
                "{case} was stopped by its budget"
            );
        }

        let log = host.drain_log();
        for case in &cases {
            assert!(
                log.contains(&format!("ok after-{case}")),
                "the worker went on after {case}: {log:?}"
            );
        }
        assert!(log.iter().any(|l| l.contains("boom")), "{log:?}");
        assert!(
            log.iter().any(|l| l.contains("Script terminated")),
            "the 50 ms budget stopped the slow script: {log:?}"
        );
        if cfg!(panic = "unwind") {
            assert!(log.iter().any(|l| l.contains("panic")), "{log:?}");
        }
        assert_eq!(woken.load(Ordering::SeqCst), 0, "no output, no repaint");

        // Output wakes the interface.
        host.eval(r#"notify("hello");"#).unwrap();
        assert!(woken.load(Ordering::SeqCst) >= 1);
        assert_eq!(host.drain_notifications(), ["hello"]);
    }

    /// Shutdown discards queued work, waits only for the running script and joins the thread.
    #[test]
    fn v141_shutdown_is_clean_and_bounded() {
        let queries = Arc::new(TestQueries {
            slow: Duration::from_millis(5),
            ..TestQueries::default()
        });
        let (host, _dir) = host_with_script(
            r#"fn on_band_opened(b) { loop { worked_before("SLOW"); } }"#,
            Arc::clone(&queries),
        );
        for i in 0..50 {
            host.run_on_band_opened(&format!("{i}"));
        }

        let started = Instant::now();
        host.shutdown();
        let elapsed = started.elapsed();
        assert!(
            elapsed < Duration::from_secs(2),
            "shutdown took {elapsed:?}"
        );
        assert!(host.worker.lock().unwrap().is_none(), "thread joined");
        let calls = queries.calls.load(Ordering::SeqCst);
        assert!(
            calls < 50 * 40,
            "queued hooks were discarded ({calls} calls)"
        );

        // After shutdown everything is a no-op and nothing hangs.
        host.run_on_band_opened("late");
        host.shutdown();
        assert!(host.wait_idle(Duration::from_millis(10)));
        assert!(host.eval("1;").is_err());
        drop(host);
    }

    /// Audyt HIGH-05: `eval()` ma limit czasu 50 ms i świeży limit zapytań przy każdym
    /// wywołaniu, także po błędzie.
    #[test]
    fn v141_audit_eval_has_the_hook_time_and_query_budget() {
        let queries = Arc::new(TestQueries {
            slow: Duration::from_millis(5),
            ..TestQueries::default()
        });
        let (host, _dir) = host_with_script(
            r"fn on_band_opened(b) { worked_before(b); }",
            Arc::clone(&queries),
        );
        // 200 zapytań po 5 ms to ~1 s bez limitu czasu; z budżetem 50 ms skrypt kończy się
        // wcześnie błędem.
        let started = Instant::now();
        let result = host.eval(r#"loop { worked_before("SLOW"); }"#);
        let elapsed = started.elapsed();
        assert!(result.is_err(), "the time budget stops eval");
        assert!(
            elapsed < Duration::from_millis(500),
            "eval ran {elapsed:?} past its budget"
        );
        // Termin jest sprawdzany co 256 operacji, więc zapytań jest więcej niż 50 ms / 5 ms,
        // ale bez limitu czasu skrypt zużyłby cały limit zapytań (200, ~1 s).
        assert!(
            queries.calls.load(Ordering::SeqCst) < api::MAX_QUERIES_PER_CALL as usize,
            "the time budget ended eval before the query budget"
        );

        // Każde wywołanie dostaje pełny limit zapytań (150 + 150 > 200).
        let fast = Arc::new(TestQueries::default());
        host.set_queries(Arc::clone(&fast) as Arc<dyn api::PluginQueries>);
        for _ in 0..2 {
            host.eval(r#"for i in 0..150 { worked_before("SP9EVAL"); }"#)
                .unwrap();
        }
        assert_eq!(fast.calls.load(Ordering::SeqCst), 300);
        assert!(host.eval("throw 1;").is_err());
        host.eval(r#"for i in 0..150 { worked_before("SP9EVAL"); }"#)
            .unwrap();
        assert_eq!(
            fast.calls.load(Ordering::SeqCst),
            450,
            "the budget is closed after an error"
        );
    }

    /// Audyt HIGH-05: `eval()` widzi bieżącą migawkę interfejsu, a przeterminowane `eval()`
    /// nie wykonuje się później.
    #[test]
    fn v141_audit_eval_sees_the_current_snapshot_and_is_cancelled_on_timeout() {
        let queries = Arc::new(TestQueries::default());
        let (host, _dir) = host_with_script(
            r"fn on_band_opened(b) { worked_before(b); }",
            Arc::clone(&queries),
        );
        host.set_snapshot(PluginSnapshot {
            my_call: "SP1EVAL".to_string(),
            ..PluginSnapshot::default()
        });
        host.eval("log(my_call());").unwrap();
        assert_eq!(host.drain_log(), ["SP1EVAL"]);

        let release = block_worker(&host, &queries);
        let result = host.eval_with_timeout(r#"notify("late");"#, Duration::from_millis(50));
        assert!(result.is_err(), "the caller stopped waiting");
        release.send(()).unwrap();
        assert!(host.wait_idle(Duration::from_secs(10)));
        assert!(
            host.drain_notifications().is_empty(),
            "a timed-out eval never runs later"
        );
    }

    /// Audyt MED-06: po `shutdown()` żaden hak nie jest „możliwy” (także gdy przeładowanie
    /// skryptów zostało odrzucone), a nowy wątek nie startuje.
    #[test]
    fn v141_audit_has_hook_is_false_after_shutdown() {
        let queries = Arc::new(TestQueries::default());
        let (host, dir) = host_with_script(
            r"fn on_band_opened(b) { worked_before(b); }",
            Arc::clone(&queries),
        );
        assert!(host.has_hook("on_band_opened"));
        let release = block_worker(&host, &queries);
        host.load_dir(dir.path());
        assert!(
            host.has_hook("on_unknown_hook"),
            "unknown while the reload is pending"
        );

        host.shutdown();
        drop(release);
        assert_eq!(host.shared.loads_pending.load(Ordering::Acquire), 0);
        assert!(!host.has_hook("on_band_opened"));
        assert!(!host.has_hook("on_unknown_hook"));
        host.run_on_band_opened("late");
        host.load_dir(dir.path());
        assert!(
            host.worker.lock().unwrap().is_none(),
            "no thread after shutdown"
        );
        assert!(host.wait_idle(Duration::from_millis(10)));
    }

    /// Each hook sees the snapshot of the moment it was raised, not a later one.
    #[test]
    fn v141_hooks_see_the_snapshot_of_their_dispatch() {
        let queries = Arc::new(TestQueries::default());
        let (host, _dir) = host_with_script(
            r"
            fn on_band_opened(b) { worked_before(b); }
            fn on_rig_state(f, m, c) { log(my_call()); }
            ",
            Arc::clone(&queries),
        );
        let release = block_worker(&host, &queries);
        for call in ["SP1AAA", "SP2BBB"] {
            host.set_snapshot(PluginSnapshot {
                my_call: call.to_string(),
                ..PluginSnapshot::default()
            });
            host.dispatch(rig_state(0));
        }
        host.set_snapshot(PluginSnapshot::default());
        release.send(()).unwrap();
        assert!(host.wait_idle(Duration::from_secs(10)));
        assert_eq!(host.drain_log(), ["SP1AAA", "SP2BBB"]);
    }
}
