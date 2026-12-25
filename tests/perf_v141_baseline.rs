// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! STAGE-V141-PERF-BASELINE — opt-in headless benchmark of the GUI path and the data layer
//! on a synthetic 200 000 / 500 000 QSO log (roadmap v3 §5.6, decisions D-13 and D-31).
//!
//! The standard baseline does NOT measure anything: without `SPLOG_RUN_PERF_BASELINE=1` the
//! orchestrator prints `PERF BASELINE NOT REQUESTED` (same pattern as
//! `SPLOG_RUN_SCALE_E2E` in `tests/scale_v140_data_layer.rs`). With the opt-in the run is
//! FAIL-CLOSED on functional errors (a scenario that did not take effect, a failed child
//! process, a missing report). Timings are recorded, never asserted: the first goal is to
//! collect the real spread on the reference runner before any binding threshold (D-13).
//!
//! Design:
//! * The orchestrator generates a deterministic synthetic journal (fixed seed) and synthetic
//!   country files in a temporary directory; no user database, profile or callsign is read.
//! * Every measured run is a fresh child process (this test binary re-executed with
//!   `--exact perf_v141_child_worker`), so each cold start and RSS figure starts from an
//!   empty process. The child gets an isolated profile (`APPDATA`, `LOCALAPPDATA`, `HOME`,
//!   `USERPROFILE`, `XDG_*` point into the temporary directory) through `Command::env`;
//!   the environment of this process is never mutated.
//! * The child drives the production GUI (`SpLogApp::render_main_ui`) headless through
//!   `egui::Context::run_ui` plus `Context::tessellate` (CPU cost of a frame without a GPU
//!   backend), and the production actions (`save_qso`, `save_edited_qso`,
//!   `delete_qso_by_id`, cluster spots through `ClusterState::event_rx`).
//! * D-31 profile: `SPLOG_PERF_CPUS=2` limits the child to two logical CPUs (Linux:
//!   `taskset`, Windows: `SetProcessAffinityMask`); the child verifies the limit and fails
//!   closed when it is not in effect. AVX2 cannot be switched off for libraries with
//!   run-time CPU detection; the report records whether the host has it.
//! * Timing uses `std::time::Instant` only (no new dependency). Startup is measured once per
//!   process and summarised as median / min / max over `SPLOG_PERF_RUNS` processes; frame
//!   times are reported as p50 / p95 / p99 / max per scenario.
//! * The result is a structured JSON report (`SPLOG_PERF_REPORT`, default
//!   `target/perf/perf_v141_baseline.json`).
//!
//! Not covered (recorded in the report): process image loading before `main`, a cold OS
//! file cache, GPU painting, background services started by `SpLogApp::start_background`
//! (CAT, cluster telnet, REST API, WSJT-X link, plugins), online callbook lookups, sounds.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use eframe::egui;
use serde_json::{Map, Value, json};
use splogbook::cluster::telnet::{ClusterEvent, DxSpot};
use splogbook::core::database::LogDatabase;
use splogbook::core::database::search::AdvancedQsoFilter;
use splogbook::core::database::{QsoPage, QsoPageStart};
use splogbook::core::i18n::{key, tr};
use splogbook::core::prefix::PrefixMatcher;
use splogbook::core::qso::QsoRecord;
use splogbook::core::scp::ScpEngine;
use splogbook::core::station::AppConfig;
use splogbook::gui::app::{AppDeps, AppInit, ShutdownPolicy, SpLogApp};
use splogbook::gui::state::StartupStatus;
use splogbook::gui::state::views::Tile;

const OPT_IN_ENV: &str = "SPLOG_RUN_PERF_BASELINE";
const CHILD_ENV: &str = "SPLOG_PERF_CHILD";
const SIZES_ENV: &str = "SPLOG_PERF_SIZES";
const RUNS_ENV: &str = "SPLOG_PERF_RUNS";
const CPUS_ENV: &str = "SPLOG_PERF_CPUS";
const CPU_LIST_ENV: &str = "SPLOG_PERF_CPU_LIST";
const REPORT_ENV: &str = "SPLOG_PERF_REPORT";
const CHILD_DB_ENV: &str = "SPLOG_PERF_DB";
const CHILD_REF_ENV: &str = "SPLOG_PERF_REF_DIR";
const CHILD_OUT_ENV: &str = "SPLOG_PERF_OUT";
const CHILD_WORK_ENV: &str = "SPLOG_PERF_WORK_DIR";
/// `v1.5.0` #8 (8B.1): `1` = the child calls `Context::enable_accesskit()`, i.e. egui builds
/// the AccessKit tree every frame as it does while a screen reader is active (worst case).
/// Unset = no tree, as on a desktop without an assistive technology.
const ACCESSKIT_ENV: &str = "SPLOG_PERF_ACCESSKIT";

fn accesskit_tree_requested() -> bool {
    std::env::var(ACCESSKIT_ENV).is_ok_and(|v| v == "1")
}
const CHILD_TEST_NAME: &str = "perf_v141_child_worker";

const DEFAULT_SIZES: &[usize] = &[200_000, 500_000];
const DEFAULT_RUNS: usize = 3;
const REPORT_SCHEMA: &str = "splogbook.perf.v141.baseline/1";

/// Logical screen of the headless frames (points, scale 1.0).
const SCREEN_W: f32 = 1600.0;
const SCREEN_H: f32 = 900.0;
const FRAME_DT: f64 = 1.0 / 60.0;
/// `v1.5.0` #6c (O4a): limit of the background-work barrier before `log_qso`.
const QUIESCE_LIMIT: Duration = Duration::from_secs(5);

// ---------------------------------------------------------------------------------------
// Deterministic synthetic data
// ---------------------------------------------------------------------------------------

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

/// Synthetic DXCC entity: name, DXCC number, continent, CQ zone, ITU zone, latitude,
/// longitude (east positive), weight in the generated log, prefixes.
struct Entity {
    name: &'static str,
    dxcc: u32,
    continent: &'static str,
    cqz: u32,
    ituz: u32,
    lat: f64,
    lon: f64,
    weight: u32,
    prefixes: &'static [&'static str],
}

const ENTITIES: &[Entity] = &[
    Entity {
        name: "Poland",
        dxcc: 269,
        continent: "EU",
        cqz: 15,
        ituz: 28,
        lat: 52.0,
        lon: 19.0,
        weight: 4,
        prefixes: &["SP", "SQ"],
    },
    Entity {
        name: "Fed. Rep. of Germany",
        dxcc: 230,
        continent: "EU",
        cqz: 14,
        ituz: 28,
        lat: 51.0,
        lon: 10.0,
        weight: 2,
        prefixes: &["DL"],
    },
    Entity {
        name: "England",
        dxcc: 223,
        continent: "EU",
        cqz: 14,
        ituz: 27,
        lat: 52.0,
        lon: -1.0,
        weight: 1,
        prefixes: &["G"],
    },
    Entity {
        name: "France",
        dxcc: 227,
        continent: "EU",
        cqz: 14,
        ituz: 27,
        lat: 46.0,
        lon: 2.0,
        weight: 1,
        prefixes: &["F"],
    },
    Entity {
        name: "Italy",
        dxcc: 248,
        continent: "EU",
        cqz: 15,
        ituz: 28,
        lat: 42.8,
        lon: 12.6,
        weight: 1,
        prefixes: &["I"],
    },
    Entity {
        name: "Spain",
        dxcc: 281,
        continent: "EU",
        cqz: 14,
        ituz: 37,
        lat: 40.4,
        lon: -3.7,
        weight: 1,
        prefixes: &["EA"],
    },
    Entity {
        name: "Czech Republic",
        dxcc: 503,
        continent: "EU",
        cqz: 15,
        ituz: 28,
        lat: 50.0,
        lon: 15.0,
        weight: 1,
        prefixes: &["OK"],
    },
    Entity {
        name: "European Russia",
        dxcc: 54,
        continent: "EU",
        cqz: 16,
        ituz: 29,
        lat: 55.8,
        lon: 37.6,
        weight: 2,
        prefixes: &["UA"],
    },
    Entity {
        name: "Ukraine",
        dxcc: 288,
        continent: "EU",
        cqz: 16,
        ituz: 29,
        lat: 50.0,
        lon: 30.0,
        weight: 1,
        prefixes: &["UR"],
    },
    Entity {
        name: "Hungary",
        dxcc: 239,
        continent: "EU",
        cqz: 15,
        ituz: 28,
        lat: 47.1,
        lon: 19.3,
        weight: 1,
        prefixes: &["HA"],
    },
    Entity {
        name: "United States",
        dxcc: 291,
        continent: "NA",
        cqz: 5,
        ituz: 8,
        lat: 37.5,
        lon: -91.0,
        weight: 3,
        prefixes: &["K", "W", "N"],
    },
    Entity {
        name: "Canada",
        dxcc: 1,
        continent: "NA",
        cqz: 5,
        ituz: 9,
        lat: 45.0,
        lon: -80.0,
        weight: 1,
        prefixes: &["VE"],
    },
    Entity {
        name: "Brazil",
        dxcc: 108,
        continent: "SA",
        cqz: 11,
        ituz: 15,
        lat: -10.0,
        lon: -53.0,
        weight: 1,
        prefixes: &["PY"],
    },
    Entity {
        name: "Japan",
        dxcc: 339,
        continent: "AS",
        cqz: 25,
        ituz: 45,
        lat: 36.4,
        lon: 138.4,
        weight: 1,
        prefixes: &["JA"],
    },
    Entity {
        name: "Australia",
        dxcc: 150,
        continent: "OC",
        cqz: 30,
        ituz: 59,
        lat: -23.7,
        lon: 132.3,
        weight: 1,
        prefixes: &["VK"],
    },
    Entity {
        name: "South Africa",
        dxcc: 462,
        continent: "AF",
        cqz: 38,
        ituz: 57,
        lat: -29.0,
        lon: 24.0,
        weight: 1,
        prefixes: &["ZS"],
    },
];

const BANDS: &[(&str, f64)] = &[
    ("160m", 1.83),
    ("80m", 3.55),
    ("40m", 7.03),
    ("30m", 10.12),
    ("20m", 14.03),
    ("17m", 18.08),
    ("15m", 21.03),
    ("12m", 24.90),
    ("10m", 28.03),
    ("6m", 50.10),
    ("2m", 144.30),
];
const MODES: &[&str] = &["FT8", "FT8", "FT8", "CW", "CW", "SSB", "SSB", "FT4", "RTTY"];
const SEED: u64 = 0x5350_4C4F_4742_4F4B;

/// Writes synthetic `cty.dat` and `cty.csv` covering every generated prefix.
fn write_country_files(dir: &Path) {
    let mut dat = String::new();
    let mut csv = String::new();
    for e in ENTITIES {
        // cty.dat: longitude is west-positive.
        dat.push_str(&format!(
            "{}:{:>5}:{:>5}:{:>5}:{:>9.2}:{:>10.2}:{:>8.1}:  {}:\n    {};\n",
            e.name,
            e.cqz,
            e.ituz,
            e.continent,
            e.lat,
            -e.lon,
            0.0,
            e.prefixes[0],
            e.prefixes.join(",")
        ));
        csv.push_str(&format!(
            "{},{},{},{},{},{},{:.2},{:.2},0.0,{};\n",
            e.prefixes[0],
            e.name,
            e.dxcc,
            e.continent,
            e.cqz,
            e.ituz,
            e.lat,
            -e.lon,
            e.prefixes.join(" ")
        ));
    }
    std::fs::write(dir.join("cty.dat"), dat).expect("PERF FAIL-CLOSED: write cty.dat");
    std::fs::write(dir.join("cty.csv"), csv).expect("PERF FAIL-CLOSED: write cty.csv");
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe as i64 + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// Callsign pool: `(call, entity index)`, weighted by `Entity::weight`.
fn callsign_pool(rng: &mut Rng, distinct: usize) -> Vec<(String, usize)> {
    let weighted: Vec<usize> = ENTITIES
        .iter()
        .enumerate()
        .flat_map(|(i, e)| std::iter::repeat_n(i, e.weight as usize))
        .collect();
    let mut seen = std::collections::HashSet::new();
    let mut calls = Vec::with_capacity(distinct);
    while calls.len() < distinct {
        let entity = weighted[rng.below(weighted.len() as u64) as usize];
        let prefixes = ENTITIES[entity].prefixes;
        let mut call = prefixes[rng.below(prefixes.len() as u64) as usize].to_string();
        call.push(char::from(b'0' + rng.below(10) as u8));
        for _ in 0..=rng.below(3) {
            call.push(char::from(b'A' + rng.below(26) as u8));
        }
        if seen.insert(call.clone()) {
            calls.push((call, entity));
        }
    }
    calls
}

fn synthetic_qso(rng: &mut Rng, pool: &[(String, usize)], journal: &str) -> QsoRecord {
    let u = rng.unit();
    let (call, entity) = &pool[(((pool.len() as f64) * u * u * u) as usize).min(pool.len() - 1)];
    let e = &ENTITIES[*entity];
    let (band, base) = BANDS[rng.below(BANDS.len() as u64) as usize];
    let mode = MODES[rng.below(MODES.len() as u64) as usize];
    let (year, month, day) = civil_from_days(14_975 + rng.below(5_800) as i64);
    let (hh, mm, ss) = (rng.below(24), rng.below(60), rng.below(60));
    let mut qso = QsoRecord::new(call.clone(), band, mode);
    qso.qso_date = format!("{year:04}{month:02}{day:02}");
    qso.time_on = format!("{hh:02}{mm:02}{ss:02}");
    qso.freq = Some(((base + rng.unit() * 0.03) * 1_000_000.0).round() / 1_000_000.0);
    qso.dxcc = Some(e.dxcc);
    qso.country = Some(e.name.to_string());
    qso.continent = Some(e.continent.to_string());
    qso.cqz = Some(e.cqz);
    qso.ituz = Some(e.ituz);
    if rng.unit() < 0.35 {
        qso.name = Some(format!("Op{}", rng.below(5_000)));
    }
    if rng.unit() < 0.25 {
        qso.gridsquare = Some(format!(
            "{}{}{}{}",
            char::from(b'A' + rng.below(18) as u8),
            char::from(b'A' + rng.below(18) as u8),
            rng.below(10),
            rng.below(10)
        ));
    }
    if rng.unit() < 0.10 {
        qso.comment = Some(format!("synthetic comment {}", rng.below(1_000)));
    }
    if rng.unit() < 0.30 {
        qso.lotw_qsl_rcvd = "Y".to_string();
    }
    if rng.unit() < 0.10 {
        qso.qsl_rcvd = "Y".to_string();
    }
    qso.journal_id = Some(journal.to_string());
    qso
}

// ---------------------------------------------------------------------------------------
// Measurement helpers
// ---------------------------------------------------------------------------------------

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

/// Nearest-rank percentile of an ascending slice.
fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return f64::NAN;
    }
    let rank = ((p / 100.0) * sorted.len() as f64).ceil() as usize;
    sorted[rank.clamp(1, sorted.len()) - 1]
}

fn median(values: &[f64]) -> f64 {
    let mut v: Vec<f64> = values.iter().copied().filter(|x| x.is_finite()).collect();
    if v.is_empty() {
        return f64::NAN;
    }
    v.sort_by(f64::total_cmp);
    let mid = v.len() / 2;
    if v.len().is_multiple_of(2) {
        (v[mid - 1] + v[mid]) / 2.0
    } else {
        v[mid]
    }
}

fn distribution(samples_ms: &[f64]) -> Value {
    let mut sorted = samples_ms.to_vec();
    sorted.sort_by(f64::total_cmp);
    let mean = sorted.iter().sum::<f64>() / sorted.len().max(1) as f64;
    json!({
        "n": sorted.len(),
        "p50_ms": round3(percentile(&sorted, 50.0)),
        "p95_ms": round3(percentile(&sorted, 95.0)),
        "p99_ms": round3(percentile(&sorted, 99.0)),
        "max_ms": round3(sorted.last().copied().unwrap_or(f64::NAN)),
        "min_ms": round3(sorted.first().copied().unwrap_or(f64::NAN)),
        "mean_ms": round3(mean),
    })
}

/// Best-of-N plus median for a repeatable operation.
fn repeated(runs: usize, mut f: impl FnMut()) -> Value {
    let mut samples = Vec::with_capacity(runs);
    for _ in 0..runs {
        let started = Instant::now();
        f();
        samples.push(ms(started.elapsed()));
    }
    json!({
        "n": runs,
        "best_ms": round3(samples.iter().copied().fold(f64::INFINITY, f64::min)),
        "median_ms": round3(median(&samples)),
        "max_ms": round3(samples.iter().copied().fold(0.0, f64::max)),
    })
}

fn unix_nanos_now() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos())
}

/// Process memory: `(current resident set, peak resident set, private bytes)` in bytes.
#[cfg(windows)]
fn process_memory() -> Option<(u64, u64, u64)> {
    let mut counters = win::ProcessMemoryCounters {
        cb: std::mem::size_of::<win::ProcessMemoryCounters>() as u32,
        ..Default::default()
    };
    // SAFETY: `counters` is a properly sized, writable PROCESS_MEMORY_COUNTERS structure
    // and the pseudo-handle of the current process is always valid.
    let ok = unsafe {
        win::K32GetProcessMemoryInfo(win::GetCurrentProcess(), &raw mut counters, counters.cb)
    };
    (ok != 0).then_some((
        counters.working_set_size as u64,
        counters.peak_working_set_size as u64,
        counters.pagefile_usage as u64,
    ))
}

#[cfg(target_os = "linux")]
fn process_memory() -> Option<(u64, u64, u64)> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let field = |name: &str| -> Option<u64> {
        let line = status.lines().find(|l| l.starts_with(name))?;
        let kb: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
        Some(kb * 1024)
    };
    Some((field("VmRSS:")?, field("VmHWM:")?, field("RssAnon:")?))
}

#[cfg(not(any(windows, target_os = "linux")))]
fn process_memory() -> Option<(u64, u64, u64)> {
    None
}

/// `(RssFile, RssShmem)` w bajtach (Linux; strony plikowe `mmap` i współdzielone). Na innych
/// systemach `None` — raport ma tam tylko zestaw roboczy i pamięć prywatną.
#[cfg(target_os = "linux")]
fn process_memory_detail() -> Option<(u64, u64)> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let field = |name: &str| -> Option<u64> {
        let line = status.lines().find(|l| l.starts_with(name))?;
        let kb: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
        Some(kb * 1024)
    };
    Some((field("RssFile:")?, field("RssShmem:")?))
}

#[cfg(not(target_os = "linux"))]
fn process_memory_detail() -> Option<(u64, u64)> {
    None
}

/// Próbnik szczytu pamięci prywatnej (Linux: `RssAnon`, Windows: private bytes) co 10 ms w
/// osobnym wątku (`v1.5.0` #6, O16). `VmHWM` obejmuje strony plikowe `mmap`, a jądro nie ma
/// licznika szczytu `RssAnon` — stąd próbkowanie. Szczyt całego biegu i okna (scenariusza).
struct AnonSampler {
    stop: Arc<std::sync::atomic::AtomicBool>,
    run_peak: Arc<std::sync::atomic::AtomicU64>,
    window_peak: Arc<std::sync::atomic::AtomicU64>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl AnonSampler {
    fn start() -> Self {
        use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
        let stop = Arc::new(AtomicBool::new(false));
        let run_peak = Arc::new(AtomicU64::new(0));
        let window_peak = Arc::new(AtomicU64::new(0));
        let thread = {
            let (stop, run_peak, window_peak) = (
                Arc::clone(&stop),
                Arc::clone(&run_peak),
                Arc::clone(&window_peak),
            );
            std::thread::Builder::new()
                .name("perf-mem".to_string())
                .spawn(move || {
                    while !stop.load(Ordering::Relaxed) {
                        if let Some((_, _, private)) = process_memory() {
                            run_peak.fetch_max(private, Ordering::Relaxed);
                            window_peak.fetch_max(private, Ordering::Relaxed);
                        }
                        std::thread::sleep(Duration::from_millis(10));
                    }
                })
                .expect("PERF FAIL-CLOSED: memory sampler")
        };
        Self {
            stop,
            run_peak,
            window_peak,
            thread: Some(thread),
        }
    }

    /// Szczyt od poprzedniego wywołania (okno scenariusza); bieżąca wartość też się liczy.
    fn take_window(&self) -> u64 {
        let now = process_memory().map_or(0, |(_, _, private)| private);
        self.window_peak
            .swap(0, std::sync::atomic::Ordering::Relaxed)
            .max(now)
    }

    /// Zatrzymuje wątek (`join`) i zwraca szczyt całego biegu.
    fn finish(mut self) -> u64 {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            thread
                .join()
                .expect("PERF FAIL-CLOSED: memory sampler join");
        }
        let now = process_memory().map_or(0, |(_, _, private)| private);
        self.run_peak
            .load(std::sync::atomic::Ordering::Relaxed)
            .max(now)
    }
}

impl Drop for AnonSampler {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Migawka pamięci z rozbiciem (MB) i szczytem pamięci prywatnej okna.
fn memory_snapshot(window_peak: u64) -> Value {
    let mb = |b: u64| round3(b as f64 / 1_048_576.0);
    let (file, shmem) = process_memory_detail().map_or((Value::Null, Value::Null), |(f, s)| {
        (json!(mb(f)), json!(mb(s)))
    });
    process_memory().map_or(Value::Null, |(rss, peak, private)| {
        json!({
            "rss_mb": mb(rss),
            "vm_hwm_mb": mb(peak),
            "rss_anon_mb": mb(private),
            "rss_file_mb": file,
            "rss_shmem_mb": shmem,
            "rss_anon_window_peak_mb": mb(window_peak),
        })
    })
}

#[cfg(windows)]
mod win {
    #[repr(C)]
    #[derive(Default)]
    pub struct ProcessMemoryCounters {
        pub cb: u32,
        pub page_fault_count: u32,
        pub peak_working_set_size: usize,
        pub working_set_size: usize,
        pub quota_peak_paged_pool_usage: usize,
        pub quota_paged_pool_usage: usize,
        pub quota_peak_non_paged_pool_usage: usize,
        pub quota_non_paged_pool_usage: usize,
        pub pagefile_usage: usize,
        pub peak_pagefile_usage: usize,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub fn GetCurrentProcess() -> isize;
        pub fn K32GetProcessMemoryInfo(
            process: isize,
            counters: *mut ProcessMemoryCounters,
            cb: u32,
        ) -> i32;
        pub fn SetProcessAffinityMask(process: isize, mask: usize) -> i32;
        pub fn GetProcessAffinityMask(
            process: isize,
            process_mask: *mut usize,
            system_mask: *mut usize,
        ) -> i32;
    }
}

/// CPU list requested for the D-31 profile, e.g. `[0, 2]`.
fn requested_cpu_list() -> Option<Vec<usize>> {
    if let Ok(list) = std::env::var(CPU_LIST_ENV)
        && !list.trim().is_empty()
    {
        let cpus: Vec<usize> = list
            .split(',')
            .map(|c| {
                c.trim()
                    .parse()
                    .unwrap_or_else(|_| panic!("PERF FAIL-CLOSED: invalid {CPU_LIST_ENV}: {list}"))
            })
            .collect();
        assert!(!cpus.is_empty(), "PERF FAIL-CLOSED: empty {CPU_LIST_ENV}");
        return Some(cpus);
    }
    let n: usize = std::env::var(CPUS_ENV)
        .ok()?
        .trim()
        .parse()
        .unwrap_or_else(|_| panic!("PERF FAIL-CLOSED: {CPUS_ENV} must be a positive integer"));
    assert!(n > 0, "PERF FAIL-CLOSED: {CPUS_ENV} must be positive");
    Some((0..n).collect())
}

/// Applies (Windows) and verifies (all platforms) the CPU limit inside the child.
/// Returns the effective number of CPUs the process may run on.
fn enforce_cpu_limit(requested: Option<&[usize]>) -> usize {
    #[cfg(windows)]
    {
        if let Some(cpus) = requested {
            let mask = cpus.iter().fold(0usize, |m, c| m | (1usize << c));
            // SAFETY: plain Win32 calls on the current-process pseudo-handle with valid
            // out-pointers.
            let (set_ok, get_ok, process_mask) = unsafe {
                let process = win::GetCurrentProcess();
                let set_ok = win::SetProcessAffinityMask(process, mask);
                let mut process_mask = 0usize;
                let mut system_mask = 0usize;
                let get_ok = win::GetProcessAffinityMask(
                    process,
                    &raw mut process_mask,
                    &raw mut system_mask,
                );
                (set_ok, get_ok, process_mask)
            };
            assert!(
                set_ok != 0 && get_ok != 0 && process_mask == mask,
                "PERF FAIL-CLOSED: CPU affinity {mask:#x} not in effect (got {process_mask:#x})"
            );
            return process_mask.count_ones() as usize;
        }
    }
    let effective = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
    if let Some(cpus) = requested {
        assert!(
            effective <= cpus.len(),
            "PERF FAIL-CLOSED: CPU limit {} not in effect (available_parallelism = {effective})",
            cpus.len()
        );
    }
    effective
}

fn avx2_detected() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        std::arch::is_x86_feature_detected!("avx2")
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        false
    }
}

// ---------------------------------------------------------------------------------------
// Headless frame harness (child process)
// ---------------------------------------------------------------------------------------

struct Harness {
    ctx: egui::Context,
    app: SpLogApp,
    sim_time: f64,
}

impl Harness {
    /// One full frame of the production GUI: `render_main_ui` + tessellation.
    fn frame(&mut self, events: Vec<egui::Event>) -> f64 {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(SCREEN_W, SCREEN_H),
            )),
            time: Some(self.sim_time),
            predicted_dt: FRAME_DT as f32,
            focused: true,
            events,
            ..Default::default()
        };
        let app = &mut self.app;
        let started = Instant::now();
        let output = self.ctx.run_ui(input, |ui| app.render_main_ui(ui));
        let primitives = self.ctx.tessellate(output.shapes, output.pixels_per_point);
        let elapsed = ms(started.elapsed());
        std::hint::black_box(primitives.len());
        self.sim_time += FRAME_DT;
        elapsed
    }

    fn frames(
        &mut self,
        count: usize,
        mut events: impl FnMut(&mut Self, usize) -> Vec<egui::Event>,
    ) -> Vec<f64> {
        (0..count)
            .map(|i| {
                let ev = events(self, i);
                self.frame(ev)
            })
            .collect()
    }

    /// Centre of the first drawn text equal to `wanted` (one extra frame, not measured).
    fn text_position(&mut self, wanted: &str) -> Option<egui::Pos2> {
        fn walk(shape: &egui::Shape, wanted: &str) -> Option<egui::Pos2> {
            match shape {
                egui::Shape::Text(text) if text.galley.text() == wanted => {
                    Some(text.galley.rect.translate(text.pos.to_vec2()).center())
                }
                egui::Shape::Vec(shapes) => shapes.iter().find_map(|s| walk(s, wanted)),
                _ => None,
            }
        }
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(SCREEN_W, SCREEN_H),
            )),
            time: Some(self.sim_time),
            focused: true,
            ..Default::default()
        };
        let app = &mut self.app;
        let output = self.ctx.run_ui(input, |ui| app.render_main_ui(ui));
        self.sim_time += FRAME_DT;
        output.shapes.iter().find_map(|s| walk(&s.shape, wanted))
    }

    fn journal_len(&self) -> usize {
        self.app.journal_len()
    }

    /// Klatki do osiągnięcia `wanted` (fail-closed po `limit`); między klatkami UI czeka na
    /// sygnał workera najwyżej jedną klatkę (okno bez wejścia odświeża się na `request_repaint`).
    fn frames_until(
        &mut self,
        wanted: impl Fn(&SpLogApp) -> bool,
        limit: Duration,
        what: &str,
    ) -> Vec<f64> {
        let started = Instant::now();
        let mut frames = Vec::new();
        while !wanted(&self.app) {
            assert!(
                started.elapsed() < limit,
                "PERF FAIL-CLOSED: {what} not reached within {limit:?}"
            );
            let slice = Duration::from_secs_f64(FRAME_DT);
            if let Some(loader) = self.app.log.loader.as_ref().filter(|l| l.is_busy()) {
                loader.wait_idle(slice);
            } else if let Some(viewer) = self.app.log.viewer.as_ref() {
                viewer.wait_idle(slice);
            }
            frames.push(self.frame(Vec::new()));
        }
        frames
    }
}

fn synthetic_spot(rng: &mut Rng, pool: &[(String, usize)], n: usize) -> DxSpot {
    let (call, _) = &pool[rng.below(pool.len() as u64) as usize];
    let (band, base) = BANDS[rng.below(BANDS.len() as u64) as usize];
    let received_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    DxSpot {
        spotter: format!("SPOTTER{}", n % 97),
        frequency_khz: ((base + rng.unit() * 0.03) * 1000.0 * 10.0).round() / 10.0,
        dx_call: call.clone(),
        comment: if n.is_multiple_of(3) {
            "FT8 -12 dB".to_string()
        } else {
            "CQ".to_string()
        },
        time_utc: format!("{:02}{:02}Z", (n / 60) % 24, n % 60),
        band: band.to_string(),
        is_ft8: n.is_multiple_of(3),
        is_skimmer: n.is_multiple_of(5),
        received_at,
        coords: None,
        awards: splogbook::cluster::spot_awards::SpotAwards::default(),
        origin: splogbook::cluster::aggregator::SpotOrigin::new(
            splogbook::cluster::aggregator::SpotSource::Telnet,
        ),
        rbn: None,
    }
}

/// `v1.6.0` #1 (1C.1): 50 RBN skimmer lines per second (`-#`, several skimmers per station)
/// through the production line parser and event channel, with the cluster table and its badges
/// on screen and the "needed" snapshot of the journal loaded. Fail-closed when any part of that
/// did not take effect.
fn skimmer_spots_scenario(h: &mut Harness, calls: &[String]) -> Value {
    const STATIONS: usize = 200;
    const SKIMMERS: usize = 40;
    const HF_BANDS: usize = 9;
    assert!(
        h.app.services.db.wait_quiescent(QUIESCE_LIMIT) && h.app.settle_log(READY_LIMIT),
        "PERF FAIL-CLOSED: background work did not finish before the skimmer spots"
    );
    // Time of a full reload of the counters, as after a journal switch (background thread).
    h.app.cluster.needed.request_reload();
    let started = Instant::now();
    assert!(
        h.app.settle_needed(READY_LIMIT),
        "PERF FAIL-CLOSED: the needed counters never loaded"
    );
    let needed_reload_ms = ms(started.elapsed());

    let panel = h.app.views.panel_mut(Tile::Cluster);
    panel.visible = true;
    panel.floating = false;
    h.app.sync_dock_state();
    let id = Tile::Cluster.id().to_string();
    let dock = &mut h.app.gui.workspace.dock_state;
    let path = dock
        .find_tab(&id)
        .expect("PERF FAIL-CLOSED: the cluster tile is not docked");
    let _ = dock.set_active_tab(path);
    h.app.config.cluster_spots.rbn_skimmer_spots = true;
    h.app.cluster.spots.replace_all(Vec::new());
    h.app.cluster.badge_cache.clear();

    let (tx, rx) = std::sync::mpsc::channel();
    h.app.cluster.event_rx = Some(rx);
    let mut budget = 0.0f64;
    let mut sent = 0usize;
    let frames = h.frames(600, |_, _| {
        budget += 50.0 * FRAME_DT;
        while budget >= 1.0 {
            // Consecutive lines: four skimmers hear the same station.
            let station = (sent / 4) % STATIONS;
            let (_, base) = BANDS[station % HF_BANDS];
            let line = format!(
                "DX de SK{}TST-#: {:.1} {} CW {} dB {} WPM CQ {:02}{:02}Z",
                sent % SKIMMERS,
                base * 1000.0 + (station / HF_BANDS) as f64 * 0.3,
                calls[station * calls.len() / STATIONS],
                5 + sent % 30,
                18 + station % 15,
                (sent / 60) % 24,
                sent % 60,
            );
            let spot = splogbook::cluster::telnet::parse_dx_spot(&line)
                .unwrap_or_else(|| panic!("PERF FAIL-CLOSED: skimmer line {line}"));
            tx.send(ClusterEvent::Spot(spot))
                .expect("PERF FAIL-CLOSED: spot channel");
            sent += 1;
            budget -= 1.0;
        }
        Vec::new()
    });

    let spots = &h.app.cluster.spots;
    let merged = spots
        .iter()
        .filter(|s| s.rbn.as_ref().is_some_and(|rbn| rbn.skimmers > 1))
        .count();
    assert!(
        spots.len() > 50 && merged * 2 > spots.len(),
        "PERF FAIL-CLOSED: {merged} of {} spots have several skimmers",
        spots.len()
    );
    let badges = &h.app.cluster.badge_cache;
    let marked = badges
        .values()
        .filter(|badge| {
            badge.rating.assessment.need != splogbook::core::spot_need::SpotNeed::Standard
        })
        .count();
    let journal = &h.app.active_journal.id;
    assert!(
        badges.len() > 5 && h.app.cluster.needed.snapshot(journal).is_some(),
        "PERF FAIL-CLOSED: the cluster table drew {} badges",
        badges.len()
    );
    json!({ "frames": distribution(&frames), "lines_sent": sent, "spots_in_state": spots.len(),
            "spots_with_several_skimmers": merged, "badges": badges.len(),
            "badges_marked": marked, "needed_reload_ms": round3(needed_reload_ms) })
}

/// Bands of the four band map strips and the start of each band (kHz).
const STRIPS: [(&str, f64); 4] = [
    ("80m", 3_500.0),
    ("40m", 7_000.0),
    ("20m", 14_000.0),
    ("15m", 21_000.0),
];

/// Station `n` of the strips: a new entity for even numbers, a call from the journal for odd ones.
fn strip_spot(calls: &[String], n: usize) -> DxSpot {
    let (_, start) = STRIPS[n % STRIPS.len()];
    let khz = start + ((n / STRIPS.len()) % 1_500) as f64 * 0.2;
    let call = if (n / STRIPS.len()).is_multiple_of(2) {
        let letter =
            |shift: usize| char::from(b'A' + ((n / 26_usize.pow(shift as u32)) % 26) as u8);
        format!("T8{}{}{}{}", n % 10, letter(0), letter(1), letter(2))
    } else {
        calls[n % calls.len()].clone()
    };
    let text = format!(
        "DX de SP{}TST: {khz:.1} {call} CW CQ {:02}{:02}Z",
        n % 10,
        (n / 60) % 24,
        n % 60
    );
    splogbook::cluster::telnet::parse_dx_spot(&text)
        .unwrap_or_else(|| panic!("PERF FAIL-CLOSED: cluster line {text}"))
}

/// Four band map strips with 5 000 listed spots, the "needed only" status filter and 50 cluster
/// lines per second. Half of the stations belong to an entity that is not in the journal, so
/// every strip draws hundreds of needed spots and hides as many. Fail-closed when it does not.
fn bandmap_needed_scenario(h: &mut Harness, calls: &[String], work_dir: &Path) -> Value {
    use splogbook::core::bandmap_view::{BandSource, BandmapConfig, BandmapPane};
    const SPOTS: usize = 5_000;
    let dir = work_dir.join("bandmap_countries");
    std::fs::create_dir_all(&dir).expect("PERF FAIL-CLOSED: country directory");
    write_country_files(&dir);
    for (file, line) in [
        (
            "cty.dat",
            "New Entity:   15:   28:  OC:     7.00:   -134.00:     0.0:  T8:\n    T8;\n",
        ),
        (
            "cty.csv",
            "T8,New Entity,22,OC,15,28,7.00,-134.00,0.0,T8;\n",
        ),
    ] {
        let path = dir.join(file);
        let text = std::fs::read_to_string(&path).expect("PERF FAIL-CLOSED: country file");
        std::fs::write(&path, text + line).expect("PERF FAIL-CLOSED: country file");
    }
    let (matcher, _) =
        PrefixMatcher::load_from_country_files(&dir.join("cty.dat"), Some(&dir.join("cty.csv")))
            .expect("PERF FAIL-CLOSED: country files with a new entity");
    h.app.services.prefix_matcher = Arc::new(matcher);

    let panel = h.app.views.panel_mut(Tile::Bandmap);
    panel.visible = true;
    panel.floating = false;
    h.app.sync_dock_state();
    let dock = &mut h.app.gui.workspace.dock_state;
    let path = dock
        .find_tab(&Tile::Bandmap.id().to_string())
        .expect("PERF FAIL-CLOSED: the band map tile is not docked");
    let _ = dock.set_active_tab(path);
    h.app.config.bandmap = BandmapConfig {
        panes: (0..)
            .zip(STRIPS)
            .map(|(id, (band, _))| BandmapPane {
                id,
                source: BandSource::Fixed(band.into()),
                ..BandmapPane::default()
            })
            .collect(),
        ..BandmapConfig::default()
    };
    h.app.config.cluster_spots.max_spots = SPOTS;
    h.app.config.cluster_spots.max_age_minutes = 60;
    h.app.cluster.filter_status = "NEEDED".to_string();
    h.app.cluster.badge_cache.clear();

    let (tx, rx) = std::sync::mpsc::channel();
    h.app.cluster.event_rx = Some(rx);
    h.app
        .cluster
        .spots
        .replace_all((0..SPOTS).map(|n| strip_spot(calls, n)).collect());
    let rebuilds_before = h.app.cluster.statuses.rebuilds;
    let mut budget = 0.0f64;
    let mut sent = 0usize;
    let frames = h.frames(600, |_, _| {
        budget += 50.0 * FRAME_DT;
        while budget >= 1.0 {
            tx.send(ClusterEvent::Spot(strip_spot(calls, SPOTS + sent)))
                .expect("PERF FAIL-CLOSED: spot channel");
            sent += 1;
            budget -= 1.0;
        }
        Vec::new()
    });

    let listed = h.app.cluster.spots.len();
    let strips: Vec<(usize, usize)> = h
        .app
        .config
        .bandmap
        .panes
        .iter()
        .map(|pane| splogbook::gui::bandmap::pane_view(&h.app, pane))
        .map(|view| (view.spots.len(), view.hidden))
        .collect();
    assert!(
        listed > SPOTS * 9 / 10
            && strips
                .iter()
                .all(|(shown, hidden)| *shown > 200 && *hidden > 200),
        "PERF FAIL-CLOSED: {listed} spots listed, strips (shown, hidden): {strips:?}"
    );
    let rebuilds = h.app.cluster.statuses.rebuilds - rebuilds_before;
    assert!(
        rebuilds > 100 && rebuilds <= 700,
        "PERF FAIL-CLOSED: the spots were assessed {rebuilds} times"
    );
    json!({ "frames": distribution(&frames), "lines_sent": sent, "spots_in_state": listed,
            "strips_shown": strips.iter().map(|s| s.0).collect::<Vec<_>>(),
            "assessed_lists": rebuilds,
            "strips_hidden": strips.iter().map(|s| s.1).collect::<Vec<_>>() })
}

/// `v1.6.0` #1 (1C.3): a running CQ WW session with 3 000 QSOs, the four strips of
/// [`bandmap_needed_scenario`] and the open spot list of the contest window, 5 000 spots and 50
/// cluster lines per second; then 40 contest QSOs saved from the entry form. Fail-closed when the
/// contest statuses are not on screen.
fn contest_scenario(h: &mut Harness, calls: &[String]) -> Value {
    use splogbook::gui::state::spot_mark::SpotRating;
    const SPOTS: usize = 5_000;
    const SESSION_QSOS: usize = 3_000;
    const CONTEST: &str = "CQ World Wide DX Contest (CW)";
    const CONTEST_BANDS: [&str; 6] = ["160m", "80m", "40m", "20m", "15m", "10m"];
    /// Frames after a saved QSO in which its background work may still arrive.
    const FRAMES_AFTER_SAVE: usize = 4;

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("PERF FAIL-CLOSED: clock")
        .as_secs() as i64;
    let journal = h.app.active_journal.id.clone();
    let rows: Vec<QsoRecord> = (0..SESSION_QSOS)
        .map(|n| {
            let at = now - 40 * 3_600 + 45 * n as i64;
            let (year, month, day) = civil_from_days(at / 86_400);
            let second = at % 86_400;
            let band = CONTEST_BANDS[n % CONTEST_BANDS.len()];
            let mut qso = QsoRecord::new(calls[n % calls.len()].clone(), band, "CW");
            qso.qso_date = format!("{year:04}{month:02}{day:02}");
            qso.time_on = format!(
                "{:02}{:02}{:02}",
                second / 3_600,
                second / 60 % 60,
                second % 60
            );
            if let Some(country) = h.app.services.prefix_matcher.lookup(&qso.callsign) {
                qso.dxcc = Some(country.dxcc);
                qso.cqz = Some(country.cqz);
                qso.continent = Some(country.continent);
                qso.srx_string = Some(format!("599 {:02}", country.cqz));
            }
            qso.contest_id = Some("CQ-WW-CW".to_string());
            qso.journal_id = Some(journal.clone());
            qso
        })
        .collect();
    let inserted = h
        .app
        .services
        .db
        .write_blocking(move |db| db.batch_insert_qsos(&rows))
        .expect("PERF FAIL-CLOSED: contest QSOs");
    assert_eq!(
        inserted, SESSION_QSOS,
        "PERF FAIL-CLOSED: partial contest log"
    );
    h.app.config.station.callsign = "SP1TST".to_string();
    h.app.contest.name = CONTEST.to_string();
    h.app.start_contest_session();
    if let Some(session) = h.app.contest.session.as_mut() {
        session.started_at = now - 48 * 3_600;
    }
    let started = Instant::now();
    assert!(
        h.app.settle_log(READY_LIMIT) && h.app.settle_needed(READY_LIMIT),
        "PERF FAIL-CLOSED: the contest session never loaded"
    );
    let session_load_ms = ms(started.elapsed());

    let panel = h.app.views.panel_mut(Tile::Contest);
    panel.visible = true;
    panel.floating = true;
    let _ = h.frames(3, |_, _| Vec::new());
    let list = tr(key::CONTEST_SPOT_LIST, h.app.gui.appearance.language);
    let header = h
        .text_position(list)
        .expect("PERF FAIL-CLOSED: the contest window has no spot list");
    let _ = h.frame(vec![egui::Event::PointerMoved(header)]);
    for pressed in [true, false] {
        let _ = h.frame(vec![egui::Event::PointerButton {
            pos: header,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }]);
    }

    let (tx, rx) = std::sync::mpsc::channel();
    h.app.cluster.event_rx = Some(rx);
    h.app
        .cluster
        .spots
        .replace_all((0..SPOTS).map(|n| strip_spot(calls, n)).collect());
    h.app.cluster.filter_contest = "ALL".to_string();
    let mut budget = 0.0f64;
    let mut sent = 0usize;
    let mut feed = |_: &mut Harness, _: usize| {
        budget += 50.0 * FRAME_DT;
        while budget >= 1.0 {
            tx.send(ClusterEvent::Spot(strip_spot(calls, SPOTS + sent)))
                .expect("PERF FAIL-CLOSED: spot channel");
            sent += 1;
            budget -= 1.0;
        }
        Vec::new()
    };
    let frames = h.frames(600, &mut feed);
    let fill = tr(key::CONTEST_SPOT_FILL_ENTRY, h.app.gui.appearance.language);
    assert!(
        h.text_position(fill).is_some(),
        "PERF FAIL-CLOSED: the spot list of the contest window is closed"
    );
    let rated = |app: &SpLogApp, wanted: fn(&SpotRating) -> bool| {
        let list = &app.cluster.statuses.list;
        list.iter().filter(|rating| wanted(rating)).count()
    };
    let mults = rated(&h.app, |r| r.contest.is_some_and(|need| need.is_mult()));
    let dupes = rated(&h.app, |r| {
        r.contest.is_some_and(|need| !need.is_workable())
    });
    assert!(
        mults > 1_000
            && dupes > 10
            && rated(&h.app, |r| r.contest.is_none()) == 0
            && h.app.cluster.spots.len() > SPOTS * 9 / 10,
        "PERF FAIL-CLOSED: {mults} multipliers and {dupes} duplicates among {} spots",
        h.app.cluster.spots.len()
    );

    // Every second QSO is with the entity of half of the spots.
    let before = h.journal_len();
    let mut save_actions = Vec::new();
    let mut save_frames = Vec::new();
    for n in 0..40 {
        let band = CONTEST_BANDS[n % CONTEST_BANDS.len()];
        h.app.entry.callsign = if n % 2 == 0 {
            format!("T8{}Z{}", n % 10, char::from(b'A' + (n / 2) as u8))
        } else {
            unique_test_call(100 + n)
        };
        h.app.entry.band = band.to_string();
        h.app.entry.mode = "CW".to_string();
        h.app.entry.rst_sent = "599".to_string();
        h.app.entry.rst_rcvd = "599".to_string();
        let started = Instant::now();
        h.app.save_qso();
        save_actions.push(ms(started.elapsed()));
        let after = h.frames(FRAMES_AFTER_SAVE, &mut feed);
        save_frames.push(after.into_iter().fold(0.0, f64::max));
        let _ = h.app.settle_needed(READY_LIMIT);
    }
    assert_eq!(
        h.journal_len(),
        before + 40,
        "PERF FAIL-CLOSED: not every contest QSO was stored"
    );
    json!({ "frames": distribution(&frames), "session_qsos": SESSION_QSOS,
            "spots_in_state": h.app.cluster.spots.len(), "multipliers": mults,
            "dupes": dupes, "session_load_ms": round3(session_load_ms),
            "session_loads": h.app.cluster.contest.session.loads(),
            "save_action": distribution(&save_actions),
            "worst_frame_after_save": distribution(&save_frames) })
}

fn unique_test_call(i: usize) -> String {
    // `PA` + digit + two letters; the generated pool never uses `PA`.
    format!(
        "PA{}{}{}",
        i % 10,
        char::from(b'A' + ((i / 10) % 26) as u8),
        char::from(b'A' + ((i / 260) % 26) as u8)
    )
}

/// Limit gotowości dziennika i dyplomów w pomiarze (fail-closed).
const READY_LIMIT: Duration = Duration::from_secs(120);

/// `id` QSO na pozycji `position` indeksu (od najnowszego).
fn nth_id(app: &SpLogApp, position: usize) -> i64 {
    app.log_index()
        .and_then(|index| index.entry_at(position))
        .map(|entry| entry.id)
        .expect("PERF FAIL-CLOSED: index position")
}

/// 50 enabled alert rules; together they use every kind of condition.
fn alert_rules() -> Vec<splogbook::core::spot_alert::StoredRule> {
    let rules: Vec<Value> = (0..50)
        .map(|n: usize| {
            let band = STRIPS[n % STRIPS.len()].0;
            let when = match n % 10 {
                0 => json!({ "needs": ["atno"], "continents": ["OC", "EU", "AS"] }),
                1 => json!({ "calls": [format!("T8{}*", n / 10), "*/P"], "excluded_calls": ["T8?A*"] }),
                2 => json!({ "needs": ["new_band", "new_slot"], "bands": [band], "modes": ["cw"] }),
                3 => json!({ "lotw": { "max_days": 365, "base_call": true }, "needs": ["atno", "unconfirmed"] }),
                4 => json!({ "contest": ["double_mult", "mult", "possible_mult"] }),
                5 => json!({ "humans_only": true, "min_reports": 2, "spotter_continents": ["EU"] }),
                6 => json!({ "comment": "cq", "sources": ["telnet"], "bands": [band] }),
                7 => json!({ "max_skimmer_km": 1500, "sources": ["rbn"] }),
                8 => json!({ "awards": ["pota", "sota"], "countries": [291, 269, 230] }),
                _ => json!({ "own_call": true }),
            };
            json!({ "id": 100 + n, "name": format!("Rule {n}"), "enabled": true, "when": when,
                    "action": { "toast": true, "sound": null, "repeat_minutes": 15 } })
        })
        .collect();
    serde_json::from_value(Value::Array(rules)).expect("PERF FAIL-CLOSED: alert rules")
}

/// `v1.6.0` #1 (1D): 5 000 spots, 50 fresh cluster lines per second, 50 enabled alert rules, a
/// **synthetic** list of 300 000 LoTW users and the open alert window with the rule preview, in
/// the contest session of [`contest_scenario`]. Fail-closed when the rules do not work, the list
/// is not loaded or nothing alerts.
fn alerts_scenario(h: &mut Harness, calls: &[String]) -> Value {
    use std::fmt::Write as _;
    const SPOTS: usize = 5_000;
    const LOTW_USERS: usize = 300_000;

    let fresh = |n: usize| {
        let mut spot = strip_spot(calls, n);
        let seconds = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("PERF FAIL-CLOSED: clock")
            .as_secs()
            % 86_400;
        spot.time_utc = format!("{:02}{:02}", seconds / 3_600, seconds / 60 % 60);
        spot
    };
    let sampler = AnonSampler::start();
    let _ = h.frames(30, |_, _| Vec::new());
    let before_list = memory_snapshot(sampler.take_window());
    let mut list = String::new();
    for call in calls {
        let _ = writeln!(list, "{call},2026-11-02,10:00:00");
    }
    for n in calls.len()..LOTW_USERS {
        let letter = |shift: u32| char::from(b'A' + (n / 26_usize.pow(shift) % 26) as u8);
        let (prefix, digit) = (["W", "DL", "JA", "G"][n % 4], n / 17_576 % 10);
        let _ = writeln!(
            list,
            "{prefix}{digit}{}{}{}{},2025-{:02}-{:02},12:00:00",
            letter(0),
            letter(1),
            letter(2),
            n / 175_760,
            n % 12 + 1,
            n % 28 + 1
        );
    }
    let path = h
        .app
        .database_dir()
        .join(splogbook::core::lotw_users::FILE_NAME);
    std::fs::write(&path, list).expect("PERF FAIL-CLOSED: LoTW list");
    h.app.cluster.alerts.lotw.reload();
    let started = Instant::now();
    let mut load_frames = Vec::new();
    while h.app.cluster.alerts.lotw.users().is_none() {
        assert!(
            started.elapsed() < READY_LIMIT,
            "PERF FAIL-CLOSED: the LoTW list never loaded: {:?}",
            h.app.cluster.alerts.lotw.error()
        );
        load_frames.extend(h.frames(1, |_, _| Vec::new()));
    }
    let lotw_load_ms = ms(started.elapsed());
    let _ = h.frames(30, |_, _| Vec::new());
    let after_list = memory_snapshot(sampler.take_window());
    let users = h
        .app
        .cluster
        .alerts
        .lotw
        .users()
        .map_or(0, splogbook::core::lotw_users::LotwUsers::len);

    h.app.config.spot_alerts.rules = alert_rules();
    let active = h.app.config.spot_alerts.active().count();
    assert_eq!(active, 50, "PERF FAIL-CLOSED: {active} rules work");
    h.app.config.notifications.spot_alerts = true;
    h.app.cluster.alerts.window.open = true;
    h.app.cluster.alerts.window.selected = 0;

    let (tx, rx) = std::sync::mpsc::channel();
    h.app.cluster.event_rx = Some(rx);
    h.app
        .cluster
        .spots
        .replace_all((0..SPOTS).map(fresh).collect());
    let mut budget = 0.0f64;
    let mut sent = 0usize;
    let frames = h.frames(600, |_, _| {
        budget += 50.0 * FRAME_DT;
        while budget >= 1.0 {
            tx.send(ClusterEvent::Spot(fresh(SPOTS + sent)))
                .expect("PERF FAIL-CLOSED: spot channel");
            sent += 1;
            budget -= 1.0;
        }
        Vec::new()
    });
    let with_alerts = memory_snapshot(sampler.finish());
    let alerts = &h.app.cluster.alerts;
    let (recorded, matching) = (
        alerts.engine.history().len(),
        alerts.window.preview.matching,
    );
    let title = tr(key::ALERTS_PREVIEW_TITLE, h.app.gui.appearance.language);
    assert!(
        users > LOTW_USERS * 9 / 10
            && recorded == splogbook::core::spot_alert::engine::HISTORY_LIMIT
            && matching > 1_000
            && !alerts.window.preview.pending
            && h.app.cluster.spots.len() > SPOTS * 9 / 10,
        "PERF FAIL-CLOSED: {users} LoTW users, {recorded} alerts, {matching} spots in the preview"
    );
    assert!(
        h.text_position(title).is_some(),
        "PERF FAIL-CLOSED: the preview is not on screen"
    );
    json!({ "frames": distribution(&frames), "lines_sent": sent,
            "spots_in_state": h.app.cluster.spots.len(), "enabled_rules": active,
            "alerts_in_history": recorded, "preview_matching": matching,
            "lotw_users_synthetic": users, "lotw_load_ms": round3(lotw_load_ms),
            "lotw_load_frames": distribution(&load_frames),
            "memory_before_lotw": before_list, "memory_with_lotw": after_list,
            "memory_with_alerts": with_alerts })
}

#[allow(clippy::too_many_lines)]
fn run_child() -> Value {
    let mem_sampler = AnonSampler::start();
    let mut memory_by_scenario = Map::new();
    let cpu_request = requested_cpu_list();
    let effective_cpus = enforce_cpu_limit(cpu_request.as_deref());

    let db_path = PathBuf::from(std::env::var(CHILD_DB_ENV).expect("PERF FAIL-CLOSED: child db"));
    let ref_dir =
        PathBuf::from(std::env::var(CHILD_REF_ENV).expect("PERF FAIL-CLOSED: child ref dir"));
    let work_dir =
        PathBuf::from(std::env::var(CHILD_WORK_ENV).expect("PERF FAIL-CLOSED: child work dir"));

    // ---- Cold start, in the order of `src/main.rs` (reference data, DB, SCP, config, app).
    let t0 = Instant::now();
    let (prefix_matcher, _) = PrefixMatcher::load_from_country_files(
        &ref_dir.join("cty.dat"),
        Some(&ref_dir.join("cty.csv")),
    )
    .expect("PERF FAIL-CLOSED: synthetic country files");
    assert!(
        prefix_matcher.has_data(),
        "PERF FAIL-CLOSED: empty prefix matcher"
    );
    let t_prefix = t0.elapsed();

    let db = LogDatabase::open(&db_path).expect("PERF FAIL-CLOSED: open db");
    let expected_rows = db
        .count_qsos_for_journal("DEFAULT")
        .expect("PERF FAIL-CLOSED: count");
    let t_db = t0.elapsed();

    // `v1.5.0` #5 (O10), jak `main.rs`: przed pierwszą klatką SCP jest pusty — MASTER.SCP i
    // znaki dziennika dosiewa worker `log-load` (razem z `LogIndex` i dyplomami).
    let scp = ScpEngine::new();
    let t_scp = t0.elapsed();

    // No network in the benchmark: the debounced online callbook lookup is off.
    let config = AppConfig {
        qrz_auto_lookup: false,
        ..AppConfig::default()
    };
    let init = AppInit {
        config,
        config_file_path: work_dir.join("station_config.json"),
        active_db_path: db_path.clone(),
        shutdown_policy: ShutdownPolicy::None,
    };
    let deps = AppDeps {
        log_db: Arc::new(Mutex::new(db)),
        prefix_matcher: Arc::new(prefix_matcher),
        scp_engine: Arc::new(Mutex::new(scp)),
    };
    let mut app = SpLogApp::for_tests(init, deps);
    // An existing operator: no first-run wizard; no alert sounds.
    app.gui.chrome.show_welcome_wizard = false;
    app.config.notifications.spot_alerts = false;
    app.config.notifications.qso_saved_sound = false;
    app.config.notifications.band_opening = false;
    let ctx = egui::Context::default();
    if accesskit_tree_requested() {
        ctx.enable_accesskit();
    }
    app.set_egui_ctx(ctx.clone());
    app.configure_egui(&ctx);
    let t_build = t0.elapsed();

    let mut h = Harness {
        ctx,
        app,
        sim_time: 0.0,
    };
    assert!(
        h.app.log_index().is_none(),
        "PERF FAIL-CLOSED: build must not load the journal (O10)"
    );

    let first_frame_ms = h.frame(Vec::new());
    let t_first = t0.elapsed();
    let first_frame_unix_nanos = unix_nanos_now();

    // Gotowość dziennika: `LogIndex` + pierwsza strona + SCP (fail-closed z limitem czasu).
    let mut startup_frames = vec![first_frame_ms];
    startup_frames.extend(h.frames_until(
        |app| app.startup_status() != StartupStatus::LoadingLog,
        READY_LIMIT,
        "log readiness",
    ));
    let t_ready = t0.elapsed();
    let ready_unix_nanos = unix_nanos_now();
    let frames_to_ready = startup_frames.len();
    let journal_rows = h.journal_len();
    assert_eq!(
        journal_rows, expected_rows,
        "PERF FAIL-CLOSED: the index does not hold the whole journal"
    );
    assert_eq!(
        h.app.log_view_total(),
        journal_rows,
        "PERF FAIL-CLOSED: the first page is not the whole journal view"
    );
    // `v1.5.0` #10 (10B.1): GUI has no journal buffer any more; the bounded page cache is the
    // only row store of the view.
    assert!(
        h.app.log.pages.len() <= splogbook::core::log_index::page_cache::PAGE_CACHE_ROWS
            && h.app.log.pages.len() < journal_rows,
        "PERF FAIL-CLOSED: the GUI holds the whole journal in memory"
    );
    let log_index_bytes = h.app.log_index().map_or(0, |i| i.memory_bytes());
    let mem_log_ready = process_memory();
    memory_by_scenario.insert(
        "startup_log_ready".into(),
        memory_snapshot(mem_sampler.take_window()),
    );

    // Dyplomy (stary `AwardsEngine` do Bramki #6) — informacyjnie.
    let awards_frames = h.frames_until(
        |app| app.startup_status() == StartupStatus::Ready,
        READY_LIMIT,
        "awards readiness",
    );
    let t_awards = t0.elapsed();
    let awards_unix_nanos = unix_nanos_now();
    let mem_start = process_memory();
    memory_by_scenario.insert(
        "startup_awards_ready".into(),
        memory_snapshot(mem_sampler.take_window()),
    );

    let mut scenarios = Map::new();
    let mut rng = Rng(SEED ^ 0xC0FF_EE00);
    let pool = callsign_pool(&mut rng, 5_000);
    let pool_of_calls: Vec<String> = pool.iter().map(|(call, _)| call.clone()).collect();

    // ---- Idle frames (event-driven repaint of an unchanged screen).
    let idle = h.frames(120, |_, _| Vec::new());
    scenarios.insert("idle".into(), distribution(&idle));
    memory_by_scenario.insert("idle".into(), memory_snapshot(mem_sampler.take_window()));

    // ---- Scroll: mouse wheel over the log column of the default layout.
    let centre = egui::pos2(SCREEN_W * 0.5, SCREEN_H * 0.55);
    let scroll = h.frames(120, |_, i| {
        let dy = if (i / 30).is_multiple_of(2) {
            -60.0
        } else {
            60.0
        };
        vec![
            egui::Event::PointerMoved(centre),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, dy),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    });
    scenarios.insert("scroll_wheel".into(), distribution(&scroll));
    memory_by_scenario.insert(
        "scroll_wheel".into(),
        memory_snapshot(mem_sampler.take_window()),
    );

    // ---- Page flips of the logbook table.
    let pages = (journal_rows / h.app.log_view.page_size.max(1)).max(1);
    let page_flip = h.frames(120, |h, i| {
        h.app.log_view.page = (i * 37) % pages;
        Vec::new()
    });
    h.app.log_view.page = 0;
    scenarios.insert("page_flip".into(), distribution(&page_flip));
    memory_by_scenario.insert(
        "page_flip".into(),
        memory_snapshot(mem_sampler.take_window()),
    );

    // ---- Typing a callsign into the QSO entry (SCP, worked-before, prefix lookup).
    h.ctx
        .memory_mut(|m| m.request_focus(egui::Id::new("qso_entry_callsign")));
    h.frame(Vec::new());
    let typed = "SP5ABC";
    let mut typing_reached_field = false;
    let typing = h.frames(120, |h, i| {
        if !h.app.entry.callsign.is_empty() {
            typing_reached_field = true;
        }
        let step = i % (typed.len() * 2);
        if step < typed.len() {
            vec![egui::Event::Text(typed[step..=step].to_string())]
        } else {
            vec![egui::Event::Key {
                key: egui::Key::Backspace,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }]
        }
    });
    assert!(
        typing_reached_field,
        "PERF FAIL-CLOSED: typed text never reached the QSO callsign field"
    );
    h.app.entry.callsign.clear();
    h.ctx.memory_mut(egui::Memory::stop_text_input);
    scenarios.insert("typing_callsign".into(), distribution(&typing));
    memory_by_scenario.insert(
        "typing_callsign".into(),
        memory_snapshot(mem_sampler.take_window()),
    );

    // ---- Typing into the logbook filter: a keystroke every frame (stress). `v1.5.0` #5: the
    // filter runs on the `log-view` worker (latest wins), so a frame never waits for it;
    // results that land while typing are counted, and the narrowed view is checked
    // fail-closed on the settled result after typing.
    let filter_text = [
        "S", "SP", "SP5", "SP", "S", "", "D", "DL", "DL1", "DL", "D", "",
    ];
    let mut narrowed_while_typing = 0usize;
    let filter = h.frames(120, |h, i| {
        if !h.app.log_view.search_query.is_empty() && h.app.log_view_total() < h.journal_len() {
            narrowed_while_typing += 1;
        }
        h.app.log_view.search_query = filter_text[i % filter_text.len()].to_string();
        Vec::new()
    });
    h.app.log_view.search_query = "SP5".to_string();
    assert!(
        h.app.settle_log(READY_LIMIT),
        "PERF FAIL-CLOSED: the filter result never arrived"
    );
    h.frame(Vec::new());
    let narrowed_total = h.app.log_view_total();
    assert!(
        narrowed_total > 0 && narrowed_total < h.journal_len(),
        "PERF FAIL-CLOSED: the logbook filter never narrowed the view"
    );
    h.app.log_view.search_query.clear();
    assert!(h.app.settle_log(READY_LIMIT));
    h.frame(Vec::new());
    let mut filter_typing = distribution(&filter);
    filter_typing["frames_with_narrowed_result"] = json!(narrowed_while_typing);
    filter_typing["settled_sp5_rows"] = json!(narrowed_total);
    scenarios.insert("filter_typing".into(), filter_typing);
    memory_by_scenario.insert(
        "filter_typing".into(),
        memory_snapshot(mem_sampler.take_window()),
    );

    // ---- Czas wyniku filtra (worker `log-view`): od zmiany zapytania do gotowego wyniku.
    let mut filter_result = Vec::new();
    for query in ["S", "SP", "SP5", "SP5A", "DL1", "JO", "QRP"] {
        h.app.log_view.search_query = query.to_string();
        let started = Instant::now();
        assert!(
            h.app.settle_log(READY_LIMIT),
            "PERF FAIL-CLOSED: filter {query} never finished"
        );
        filter_result.push(ms(started.elapsed()));
    }
    h.app.log_view.search_query.clear();
    assert!(h.app.settle_log(READY_LIMIT));
    scenarios.insert("filter_result_latency".into(), distribution(&filter_result));
    memory_by_scenario.insert(
        "filter_result_latency".into(),
        memory_snapshot(mem_sampler.take_window()),
    );

    // ---- Switching tiles: Log / Statistics / Awards share the central leaf.
    // Modules open floating by default; the operator docks them next to the log.
    for tile in [Tile::Statistics, Tile::Awards] {
        let panel = h.app.views.panel_mut(tile);
        panel.visible = true;
        panel.floating = false;
    }
    h.app.sync_dock_state();
    let tabs = [Tile::Statistics, Tile::Awards, Tile::Log];
    for tile in tabs {
        assert!(
            h.app
                .gui
                .workspace
                .dock_state
                .find_tab(&tile.id().to_string())
                .is_some(),
            "PERF FAIL-CLOSED: tile {} not docked",
            tile.id()
        );
    }
    let tile_switch = h.frames(90, |h, i| {
        let id = tabs[i % tabs.len()].id().to_string();
        if let Some(path) = h.app.gui.workspace.dock_state.find_tab(&id) {
            let _ = h.app.gui.workspace.dock_state.set_active_tab(path);
        }
        Vec::new()
    });
    if let Some(path) = h
        .app
        .gui
        .workspace
        .dock_state
        .find_tab(&Tile::Log.id().to_string())
    {
        let _ = h.app.gui.workspace.dock_state.set_active_tab(path);
    }
    scenarios.insert("tile_switch".into(), distribution(&tile_switch));
    memory_by_scenario.insert(
        "tile_switch".into(),
        memory_snapshot(mem_sampler.take_window()),
    );

    // ---- 50 cluster spots per second through the production event channel.
    let (spot_tx, spot_rx) = std::sync::mpsc::channel();
    h.app.cluster.event_rx = Some(spot_rx);
    let spots_before = h.app.cluster.spots.len();
    let mut spot_budget = 0.0f64;
    let mut sent = 0usize;
    let spots = h.frames(600, |_, _| {
        spot_budget += 50.0 * FRAME_DT;
        while spot_budget >= 1.0 {
            spot_tx
                .send(ClusterEvent::Spot(synthetic_spot(&mut rng, &pool, sent)))
                .expect("PERF FAIL-CLOSED: spot channel");
            sent += 1;
            spot_budget -= 1.0;
        }
        Vec::new()
    });
    assert!(
        h.app.cluster.spots.len() > spots_before,
        "PERF FAIL-CLOSED: spots never reached the cluster state"
    );
    scenarios.insert(
        "spots_50_per_s".into(),
        json!({ "frames": distribution(&spots), "spots_sent": sent,
                "spots_in_state": h.app.cluster.spots.len() }),
    );
    memory_by_scenario.insert(
        "spots_50_per_s".into(),
        memory_snapshot(mem_sampler.take_window()),
    );

    // ---- `v1.5.0` #6c (O4a): scenario isolation. Background work started by the previous
    // scenarios (statistics/award-view queries on the RO pool, `log-view` filters) must not
    // be measured as part of the mutation frames below; fail-closed within 5 s.
    // `v1.5.0` #10 (10B.1, O12): the wait is split into the DbHandle part and the log-view part.
    let quiesce_started = Instant::now();
    let db_quiet = h.app.services.db.wait_quiescent(QUIESCE_LIMIT);
    let db_quiesce_ms = ms(quiesce_started.elapsed());
    let viewer_started = Instant::now();
    let quiet =
        db_quiet
            && h.app.log.viewer.as_ref().is_none_or(|v| {
                v.wait_idle(QUIESCE_LIMIT.saturating_sub(quiesce_started.elapsed()))
            });
    let viewer_idle_ms = ms(viewer_started.elapsed());
    assert!(
        quiet,
        "PERF FAIL-CLOSED: background work did not finish within {QUIESCE_LIMIT:?} before log_qso"
    );
    let quiesce_before_log_qso_ms = ms(quiesce_started.elapsed());

    // ---- Logging QSOs from the entry form (ingest + dupe + awards + view update).
    let before = h.journal_len();
    let mut save_actions = Vec::new();
    let mut save_frames = Vec::new();
    // O12: start offset of every sample and whether the DbHandle had queued or in-flight work
    // just before it (non-blocking probe, outside the measured interval).
    let mut save_offsets = Vec::new();
    let mut save_busy = Vec::new();
    let scenario_started = Instant::now();
    for i in 0..40 {
        h.app.entry.callsign = unique_test_call(i);
        h.app.entry.rst_sent = "599".to_string();
        h.app.entry.rst_rcvd = "599".to_string();
        let busy_before = !h.app.services.db.wait_quiescent(Duration::ZERO);
        let started = Instant::now();
        h.app.save_qso();
        save_actions.push(ms(started.elapsed()));
        save_offsets.push(ms(started.duration_since(scenario_started)));
        save_busy.push(busy_before);
        save_frames.push(h.frame(Vec::new()));
    }
    assert_eq!(
        h.journal_len(),
        before + 40,
        "PERF FAIL-CLOSED: not every QSO was stored"
    );
    scenarios.insert(
        "log_qso".into(),
        json!({ "action": distribution(&save_actions), "next_frame": distribution(&save_frames),
                "quiesce_before_ms": round3(quiesce_before_log_qso_ms),
                "db_quiesce_ms": round3(db_quiesce_ms),
                "viewer_idle_ms": round3(viewer_idle_ms),
                "max_diagnostics": max_diagnostics(&save_actions, &save_offsets, &save_busy) }),
    );
    memory_by_scenario.insert("log_qso".into(), memory_snapshot(mem_sampler.take_window()));

    // ---- Editing QSOs (update + awards rebuild + view update).
    let mut edit_actions = Vec::new();
    let mut edit_frames = Vec::new();
    for i in 0..30 {
        let len = h.journal_len();
        let id = nth_id(&h.app, (i * 7_919) % len);
        let mut qso = h.app.log_rows_by_id(&[id])[&id].as_ref().clone();
        qso.comment = Some(format!("perf edit {i}"));
        h.app.log_view.editing_qso = Some(qso);
        let started = Instant::now();
        h.app.save_edited_qso();
        edit_actions.push(ms(started.elapsed()));
        assert!(
            h.app.log_view.editing_qso.is_none(),
            "PERF FAIL-CLOSED: edit was not applied"
        );
        edit_frames.push(h.frame(Vec::new()));
    }
    scenarios.insert(
        "edit_qso".into(),
        json!({ "action": distribution(&edit_actions), "next_frame": distribution(&edit_frames) }),
    );
    memory_by_scenario.insert(
        "edit_qso".into(),
        memory_snapshot(mem_sampler.take_window()),
    );

    // ---- Deleting QSOs (delete + undo record + awards rebuild + view update).
    let mut delete_actions = Vec::new();
    let mut delete_frames = Vec::new();
    for i in 0..30 {
        let len = h.journal_len();
        let id = nth_id(&h.app, (i * 104_729) % len);
        let started = Instant::now();
        h.app.delete_qso_by_id(id);
        delete_actions.push(ms(started.elapsed()));
        assert_eq!(
            h.journal_len(),
            len - 1,
            "PERF FAIL-CLOSED: delete not applied"
        );
        delete_frames.push(h.frame(Vec::new()));
    }
    scenarios.insert(
        "delete_qso".into(),
        json!({ "action": distribution(&delete_actions), "next_frame": distribution(&delete_frames) }),
    );
    memory_by_scenario.insert(
        "delete_qso".into(),
        memory_snapshot(mem_sampler.take_window()),
    );

    // ---- Data layer: substring search (first page) and full ADIF export.
    let journal_id = h.app.active_journal.id.clone();
    let log_db = h.app.services.log_db.clone();
    let mut search_hits = 0usize;
    let search = repeated(5, || {
        let db = log_db.lock().expect("PERF FAIL-CLOSED: db lock");
        let filter = AdvancedQsoFilter {
            callsign_query: Some("SP5".to_string()),
            journal_id: Some(journal_id.clone()),
            ..Default::default()
        };
        let rows = db
            .search_qsos_advanced(&filter)
            .expect("PERF FAIL-CLOSED: search");
        search_hits = rows.len();
        std::hint::black_box(rows.iter().take(50).count());
    });
    assert!(search_hits > 0, "PERF FAIL-CLOSED: search returned nothing");

    // ---- FTS + pierwsza strona na ścieżce produkcyjnej (O15): filtr zaawansowany `SP5` w
    // silniku `LogIndex` (FTS5 przez pulę RO) i wiersze pierwszej strony (50) przez pulę.
    let mut fts_hits = 0usize;
    let fts_first_page = repeated(5, || {
        h.app.log.pages.clear();
        let index = h.app.log_index().expect("PERF FAIL-CLOSED: index").clone();
        let query = splogbook::core::log_index::query::LogQuery {
            advanced: Some(AdvancedQsoFilter {
                callsign_query: Some("SP5".to_string()),
                journal_id: Some(journal_id.clone()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let found = splogbook::core::log_index::query::run_query(
            &index,
            &query,
            &h.app.services.db,
            &|| false,
        )
        .expect("PERF FAIL-CLOSED: fts query")
        .expect("PERF FAIL-CLOSED: fts result");
        fts_hits = found.total();
        let page = found.page(0, 50).to_vec();
        let rows = h.app.log_rows_by_id(&page);
        assert_eq!(rows.len(), page.len(), "PERF FAIL-CLOSED: first page rows");
    });
    assert_eq!(
        fts_hits, search_hits,
        "PERF FAIL-CLOSED: the production path finds what the SQL search finds"
    );

    // ---- `v1.5.0` #7 (7B.2, O11): strona REST API v1 w SQL przez pulę RO — pierwsza strona,
    // głęboka strona (≈ 4/5 dziennika, ~400k przy 500k) kursorem keyset i ta sama strona
    // przez `OFFSET`; O10: plan i czas strony keyset dla rzadkiej i zerowej frazy FTS.
    let pool_db = h.app.services.db.clone();
    let journal_filter = AdvancedQsoFilter {
        journal_id: Some(journal_id.clone()),
        ..Default::default()
    };
    let page_of = |filter: &AdvancedQsoFilter, start: QsoPageStart, limit: usize| -> QsoPage {
        let filter = filter.clone();
        pool_db
            .read_blocking(move |db| db.search_qsos_page(&filter, start, limit))
            .expect("PERF FAIL-CLOSED: api page")
    };
    let deep_position = h.journal_len() * 4 / 5;
    let deep_cursor = page_of(&journal_filter, QsoPageStart::Offset(deep_position - 1), 1)
        .next
        .expect("PERF FAIL-CLOSED: deep cursor");
    let api_first = repeated(5, || {
        let page = page_of(&journal_filter, QsoPageStart::Offset(0), 50);
        assert!(
            page.rows.len() == 50 && page.next.is_some(),
            "PERF FAIL-CLOSED: first page"
        );
    });
    let mut keyset_ids = Vec::new();
    let api_deep_keyset = repeated(5, || {
        let page = page_of(&journal_filter, QsoPageStart::After(deep_cursor), 50);
        keyset_ids = page.rows.iter().map(|q| q.id).collect::<Vec<_>>();
    });
    let mut offset_ids = Vec::new();
    let api_deep_offset = repeated(5, || {
        let page = page_of(&journal_filter, QsoPageStart::Offset(deep_position), 50);
        offset_ids = page.rows.iter().map(|q| q.id).collect::<Vec<_>>();
    });
    assert!(
        keyset_ids.len() == 50 && keyset_ids == offset_ids,
        "PERF FAIL-CLOSED: the keyset page equals the offset page"
    );
    let rare_call = page_of(&journal_filter, QsoPageStart::After(deep_cursor), 1).rows[0]
        .callsign
        .clone();
    let mut phrase_report = Map::new();
    for (label, text) in [("rare", rare_call.as_str()), ("zero", "QXZQXZQ")] {
        let filter = AdvancedQsoFilter {
            callsign_query: Some(text.to_string()),
            ..journal_filter.clone()
        };
        let mut hits = 0usize;
        let first = repeated(5, || {
            hits = page_of(&filter, QsoPageStart::Offset(0), 50).rows.len();
        });
        let deep = repeated(5, || {
            let _ = page_of(&filter, QsoPageStart::After(deep_cursor), 50);
        });
        let plan_filter = filter.clone();
        let plan = pool_db
            .read_blocking(move |db| {
                db.search_page_plan(&plan_filter, QsoPageStart::After(deep_cursor))
            })
            .expect("PERF FAIL-CLOSED: plan");
        assert!(
            plan.iter()
                .all(|step| !step.starts_with("SCAN qso_records")),
            "PERF FAIL-CLOSED: {label} phrase scans qso_records: {plan:?}"
        );
        phrase_report.insert(
            label.into(),
            json!({ "text_len": text.chars().count(), "first_page_hits": hits,
                    "first_page": first, "keyset_deep_page": deep, "keyset_plan": plan }),
        );
    }
    memory_by_scenario.insert(
        "data_search".into(),
        memory_snapshot(mem_sampler.take_window()),
    );

    // ADI strumieniowo przez pulę RO (jak w programie, `v1.5.0` #5). Sonda w osobnym wątku
    // co ~1 ms bierze blokadę pisarza i mierzy czas oczekiwania: to, ile eksport blokuje zapis.
    let export_path = work_dir.join("export.adi");
    let mut export_bytes = 0u64;
    let mut exported_rows = 0usize;
    let mut lock_waits: Vec<f64> = Vec::new();
    let pool = h.app.services.db.clone();
    let export = repeated(3, || {
        let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let probe = {
            let (log_db, done) = (Arc::clone(&log_db), Arc::clone(&done));
            std::thread::spawn(move || {
                let mut waits = Vec::new();
                while !done.load(std::sync::atomic::Ordering::Relaxed) {
                    let started = Instant::now();
                    drop(log_db.lock().expect("PERF FAIL-CLOSED: probe lock"));
                    waits.push(ms(started.elapsed()));
                    std::thread::sleep(Duration::from_millis(1));
                }
                waits
            })
        };
        let (journal, path) = (journal_id.clone(), export_path.clone());
        let rows = pool
            .read_blocking(move |db| {
                let file = std::fs::File::create(&path)
                    .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
                db.export_journal_adif(&journal, std::io::BufWriter::new(file))
                    .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))
            })
            .expect("PERF FAIL-CLOSED: streaming export");
        done.store(true, std::sync::atomic::Ordering::Relaxed);
        lock_waits.extend(probe.join().expect("PERF FAIL-CLOSED: probe"));
        exported_rows = rows;
        export_bytes = std::fs::metadata(&export_path).map_or(0, |m| m.len());
    });
    let _ = std::fs::remove_file(&export_path);
    assert_eq!(
        exported_rows,
        h.journal_len(),
        "PERF FAIL-CLOSED: the export did not write the whole journal"
    );
    assert!(
        !lock_waits.is_empty(),
        "PERF FAIL-CLOSED: writer-lock probe never ran"
    );

    memory_by_scenario.insert(
        "export_adif".into(),
        memory_snapshot(mem_sampler.take_window()),
    );
    let awards_bytes = h
        .app
        .services
        .awards_engine
        .lock()
        .expect("PERF FAIL-CLOSED: awards")
        .memory_bytes();
    let mem_end = process_memory();
    let rss_anon_peak = mem_sampler.finish();
    // Last, so that the figures above stay comparable with the earlier reports.
    scenarios.insert(
        "skimmer_spots_50_per_s".into(),
        skimmer_spots_scenario(&mut h, &pool_of_calls),
    );
    scenarios.insert(
        "bandmap_needed_50_per_s".into(),
        bandmap_needed_scenario(&mut h, &pool_of_calls, &work_dir),
    );
    scenarios.insert(
        "contest_50_per_s".into(),
        contest_scenario(&mut h, &pool_of_calls),
    );
    scenarios.insert(
        "alerts_50_per_s".into(),
        alerts_scenario(&mut h, &pool_of_calls),
    );
    let mem_json = |m: Option<(u64, u64, u64)>| {
        m.map_or(Value::Null, |(rss, peak, private)| {
            json!({ "rss_bytes": rss, "peak_rss_bytes": peak, "private_bytes": private })
        })
    };

    let startup_sorted = {
        let mut s = startup_frames.clone();
        s.extend(awards_frames.iter().copied());
        s.sort_by(f64::total_cmp);
        s
    };
    json!({
        "journal_rows": journal_rows,
        "effective_cpus": effective_cpus,
        "startup": {
            "prefix_matcher_ms": round3(ms(t_prefix)),
            "db_open_ms": round3(ms(t_db - t_prefix)),
            "scp_seed_ms": round3(ms(t_scp - t_db)),
            "app_build_ms": round3(ms(t_build - t_scp)),
            "first_frame_ms": round3(first_frame_ms),
            "to_first_frame_ms": round3(ms(t_first)),
            "to_ready_ms": round3(ms(t_ready)),
            "to_awards_ready_ms": round3(ms(t_awards)),
            "frames_to_ready": frames_to_ready,
            "frames_to_awards_ready": frames_to_ready + awards_frames.len(),
            "max_startup_frame_ms": round3(startup_sorted.last().copied().unwrap_or(f64::NAN)),
            "first_frame_unix_nanos": first_frame_unix_nanos.to_string(),
            "ready_unix_nanos": ready_unix_nanos.to_string(),
            "awards_unix_nanos": awards_unix_nanos.to_string(),
        },
        "log_index_bytes": log_index_bytes,
        "awards_bytes": awards_bytes,
        "rss_anon_peak_bytes": rss_anon_peak,
        "memory_by_scenario": memory_by_scenario,
        "memory_detail_end": memory_snapshot(0),
        "memory_log_ready": mem_json(mem_log_ready),
        "memory_after_start": mem_json(mem_start),
        "memory_end": mem_json(mem_end),
        "scenarios": scenarios,
        "data_layer": {
            "search_callsign_substring_first_page": search,
            "search_hits": search_hits,
            "fts_first_page": fts_first_page,
            "fts_hits": fts_hits,
            "api_keyset_first_page": api_first,
            "api_keyset_deep_page": api_deep_keyset,
            "api_offset_deep_page": api_deep_offset,
            "api_deep_position": deep_position,
            "fts_phrase_keyset": phrase_report,
            "export_adif_full": export,
            "export_adif_writer_lock_wait_ms": distribution(&lock_waits),
            "export_adif_bytes": export_bytes,
        },
    })
}

#[test]
fn perf_v141_child_worker() {
    if std::env::var(CHILD_ENV).ok().as_deref() != Some("1") {
        // Not a measurement: this entry point is only executed by the orchestrator below.
        return;
    }
    let out = PathBuf::from(std::env::var(CHILD_OUT_ENV).expect("PERF FAIL-CLOSED: child out"));
    let result = run_child();
    std::fs::write(
        &out,
        serde_json::to_vec_pretty(&result).expect("PERF FAIL-CLOSED: child json"),
    )
    .expect("PERF FAIL-CLOSED: write child result");
}

// ---------------------------------------------------------------------------------------
// Orchestrator
// ---------------------------------------------------------------------------------------

fn parse_sizes() -> Vec<usize> {
    match std::env::var(SIZES_ENV) {
        Ok(raw) if !raw.trim().is_empty() => raw
            .split(',')
            .map(|s| {
                let n: usize = s
                    .trim()
                    .parse()
                    .unwrap_or_else(|_| panic!("PERF FAIL-CLOSED: invalid {SIZES_ENV}: {raw}"));
                assert!(
                    (1_000..=2_000_000).contains(&n),
                    "PERF FAIL-CLOSED: {SIZES_ENV} entries must be within 1000..=2000000"
                );
                n
            })
            .collect(),
        _ => DEFAULT_SIZES.to_vec(),
    }
}

fn parse_runs() -> usize {
    std::env::var(RUNS_ENV).ok().map_or(DEFAULT_RUNS, |raw| {
        let n: usize = raw
            .trim()
            .parse()
            .unwrap_or_else(|_| panic!("PERF FAIL-CLOSED: invalid {RUNS_ENV}: {raw}"));
        assert!(
            (1..=20).contains(&n),
            "PERF FAIL-CLOSED: {RUNS_ENV} must be 1..=20"
        );
        n
    })
}

/// Generates the pristine synthetic journal; returns `(rows, generation seconds, bytes)`.
fn generate_database(db_path: &Path, qso_count: usize) -> (usize, f64, u64) {
    let started = Instant::now();
    let db = LogDatabase::open(db_path).expect("PERF FAIL-CLOSED: create db");
    let journal = db
        .get_active_journal()
        .expect("PERF FAIL-CLOSED: active journal");
    let mut rng = Rng(SEED);
    let pool = callsign_pool(&mut rng, qso_count * 11 / 40);
    let mut identities = std::collections::HashSet::new();
    let data: Vec<QsoRecord> = (0..qso_count)
        .map(|_| synthetic_qso(&mut rng, &pool, &journal.id))
        .filter(|qso| identities.insert(qso.identity().canonical_key()))
        .collect();
    let inserted = db
        .batch_insert_qsos(&data)
        .expect("PERF FAIL-CLOSED: batch insert");
    assert_eq!(inserted, data.len(), "PERF FAIL-CLOSED: partial insert");
    assert!(
        inserted > qso_count * 99 / 100,
        "PERF FAIL-CLOSED: too few unique rows ({inserted})"
    );
    drop(db);
    let conn = rusqlite::Connection::open(db_path).expect("PERF FAIL-CLOSED: raw open");
    conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
        .expect("PERF FAIL-CLOSED: checkpoint");
    drop(conn);
    let bytes = std::fs::metadata(db_path).map_or(0, |m| m.len());
    (inserted, started.elapsed().as_secs_f64(), bytes)
}

fn remove_db_files(path: &Path) {
    for suffix in ["", "-wal", "-shm"] {
        let mut p = path.as_os_str().to_owned();
        p.push(suffix);
        let _ = std::fs::remove_file(PathBuf::from(p));
    }
}

fn spawn_child(
    root: &Path,
    run_db: &Path,
    ref_dir: &Path,
    out: &Path,
    cpu_list: Option<&[usize]>,
) -> u128 {
    let exe = std::env::current_exe().expect("PERF FAIL-CLOSED: current exe");
    let profile = root.join("profile");
    let work = root.join("work");
    for dir in [&profile, &work] {
        std::fs::create_dir_all(dir).expect("PERF FAIL-CLOSED: profile dir");
    }
    let test_args = [
        CHILD_TEST_NAME,
        "--exact",
        "--nocapture",
        "--test-threads=1",
    ];

    #[cfg(target_os = "linux")]
    let mut cmd = if let Some(cpus) = cpu_list {
        let list: Vec<String> = cpus.iter().map(ToString::to_string).collect();
        let mut c = Command::new("taskset");
        c.arg("-c").arg(list.join(",")).arg(&exe).args(test_args);
        c
    } else {
        let mut c = Command::new(&exe);
        c.args(test_args);
        c
    };
    #[cfg(not(target_os = "linux"))]
    let mut cmd = {
        let _ = cpu_list;
        let mut c = Command::new(&exe);
        c.args(test_args);
        c
    };

    cmd.env(CHILD_ENV, "1")
        .env(CHILD_DB_ENV, run_db)
        .env(CHILD_REF_ENV, ref_dir)
        .env(CHILD_OUT_ENV, out)
        .env(CHILD_WORK_ENV, &work)
        .env("APPDATA", profile.join("AppData").join("Roaming"))
        .env("LOCALAPPDATA", profile.join("AppData").join("Local"))
        .env("USERPROFILE", &profile)
        .env("HOME", &profile)
        .env("XDG_DATA_HOME", profile.join("data"))
        .env("XDG_CONFIG_HOME", profile.join("config"))
        .env("XDG_CACHE_HOME", profile.join("cache"))
        .env("XDG_STATE_HOME", profile.join("state"))
        .current_dir(&work);
    let spawned_at = unix_nanos_now();
    let status = cmd
        .status()
        .unwrap_or_else(|e| panic!("PERF FAIL-CLOSED: cannot start child process: {e}"));
    assert!(
        status.success(),
        "PERF FAIL-CLOSED: child process failed with {status}"
    );
    spawned_at
}

/// Median / min / max of a numeric field across child runs.
fn summarize(runs: &[Value], pointer: &str) -> Value {
    let values: Vec<f64> = runs
        .iter()
        .filter_map(|r| r.pointer(pointer).and_then(Value::as_f64))
        .collect();
    if values.is_empty() {
        return Value::Null;
    }
    json!({
        "median": round3(median(&values)),
        "min": round3(values.iter().copied().fold(f64::INFINITY, f64::min)),
        "max": round3(values.iter().copied().fold(f64::NEG_INFINITY, f64::max)),
    })
}

fn summary_median(summary: &Value, key: &str) -> f64 {
    summary
        .get(key)
        .and_then(|v| v.get("median"))
        .and_then(Value::as_f64)
        .unwrap_or(f64::NAN)
}

const FRAME_SCENARIOS: &[(&str, &str)] = &[
    ("idle", "/scenarios/idle"),
    ("scroll_wheel", "/scenarios/scroll_wheel"),
    ("page_flip", "/scenarios/page_flip"),
    ("typing_callsign", "/scenarios/typing_callsign"),
    ("filter_typing", "/scenarios/filter_typing"),
    ("filter_result_latency", "/scenarios/filter_result_latency"),
    ("tile_switch", "/scenarios/tile_switch"),
    ("spots_50_per_s", "/scenarios/spots_50_per_s/frames"),
    (
        "skimmer_spots_50_per_s",
        "/scenarios/skimmer_spots_50_per_s/frames",
    ),
    (
        "bandmap_needed_50_per_s",
        "/scenarios/bandmap_needed_50_per_s/frames",
    ),
    ("contest_50_per_s", "/scenarios/contest_50_per_s/frames"),
    (
        "contest_save_action",
        "/scenarios/contest_50_per_s/save_action",
    ),
    (
        "contest_worst_frame_after_save",
        "/scenarios/contest_50_per_s/worst_frame_after_save",
    ),
    ("alerts_50_per_s", "/scenarios/alerts_50_per_s/frames"),
    (
        "alerts_lotw_load_frames",
        "/scenarios/alerts_50_per_s/lotw_load_frames",
    ),
    ("log_qso_next_frame", "/scenarios/log_qso/next_frame"),
    ("edit_qso_next_frame", "/scenarios/edit_qso/next_frame"),
    ("delete_qso_next_frame", "/scenarios/delete_qso/next_frame"),
    ("log_qso_action", "/scenarios/log_qso/action"),
    ("edit_qso_action", "/scenarios/edit_qso/action"),
    ("delete_qso_action", "/scenarios/delete_qso/action"),
];

fn build_summary(runs: &[Value]) -> Value {
    let mut s = Map::new();
    for key in [
        "prefix_matcher_ms",
        "db_open_ms",
        "scp_seed_ms",
        "app_build_ms",
        "first_frame_ms",
        "to_first_frame_ms",
        "to_ready_ms",
        "to_awards_ready_ms",
        "frames_to_ready",
        "frames_to_awards_ready",
        "spawn_to_first_frame_ms",
        "spawn_to_ready_ms",
        "spawn_to_awards_ready_ms",
    ] {
        s.insert(key.into(), summarize(runs, &format!("/startup/{key}")));
    }
    for (key, pointer) in [
        ("rss_anon_peak_mb", "/rss_anon_peak_mb"),
        ("awards_mb", "/awards_mb"),
        ("vm_hwm_end_mb", "/memory_detail_end/vm_hwm_mb"),
        ("rss_file_end_mb", "/memory_detail_end/rss_file_mb"),
        ("rss_shmem_end_mb", "/memory_detail_end/rss_shmem_mb"),
        ("rss_anon_end_mb", "/memory_detail_end/rss_anon_mb"),
        ("rss_log_ready_mb", "/memory_log_ready/rss_mb"),
        ("private_log_ready_mb", "/memory_log_ready/private_mb"),
        ("log_index_mb", "/log_index_mb"),
        ("rss_after_start_mb", "/memory_after_start/rss_mb"),
        ("peak_rss_after_start_mb", "/memory_after_start/peak_rss_mb"),
        ("private_after_start_mb", "/memory_after_start/private_mb"),
        ("rss_end_mb", "/memory_end/rss_mb"),
        ("peak_rss_end_mb", "/memory_end/peak_rss_mb"),
    ] {
        s.insert(key.into(), summarize(runs, pointer));
    }
    for (name, pointer) in FRAME_SCENARIOS {
        let mut m = Map::new();
        for p in ["p50_ms", "p95_ms", "p99_ms", "max_ms"] {
            m.insert(p.into(), summarize(runs, &format!("{pointer}/{p}")));
        }
        s.insert((*name).to_string(), Value::Object(m));
    }
    for (key, pointer) in [
        (
            "search_substring_first_page_ms",
            "/data_layer/search_callsign_substring_first_page/median_ms",
        ),
        (
            "export_adif_full_ms",
            "/data_layer/export_adif_full/median_ms",
        ),
        ("fts_first_page_ms", "/data_layer/fts_first_page/median_ms"),
        (
            "api_keyset_first_page_ms",
            "/data_layer/api_keyset_first_page/median_ms",
        ),
        (
            "api_keyset_deep_page_ms",
            "/data_layer/api_keyset_deep_page/median_ms",
        ),
        (
            "api_offset_deep_page_ms",
            "/data_layer/api_offset_deep_page/median_ms",
        ),
        (
            "fts_rare_keyset_deep_ms",
            "/data_layer/fts_phrase_keyset/rare/keyset_deep_page/median_ms",
        ),
        (
            "fts_zero_keyset_deep_ms",
            "/data_layer/fts_phrase_keyset/zero/keyset_deep_page/median_ms",
        ),
        (
            "export_writer_lock_wait_p99_ms",
            "/data_layer/export_adif_writer_lock_wait_ms/p99_ms",
        ),
        (
            "export_writer_lock_wait_max_ms",
            "/data_layer/export_adif_writer_lock_wait_ms/max_ms",
        ),
    ] {
        s.insert(key.into(), summarize(runs, pointer));
    }
    Value::Object(s)
}

fn nested_median(summary: &Value, scenario: &str, field: &str) -> f64 {
    summary
        .get(scenario)
        .and_then(|v| v.get(field))
        .and_then(|v| v.get("median"))
        .and_then(Value::as_f64)
        .unwrap_or(f64::NAN)
}

/// §5.6 hypotheses, informational (roadmap v3, before the D-13 budgets were approved; no
/// assertion). The binding budgets are in [`d13_budgets`]. `v1.5.0` #10 (10B.1, O7): the peak
/// `RssAnon` is no longer compared with the after-start hypothesis (120 / 180 MB) — its budget
/// is 250 / 350 MB (OWNER O14, 2026-12-11).
fn hypothesis_check(qso_count: usize, summary: &Value) -> Value {
    let big = qso_count > 300_000;
    let pick = |small: f64, large: f64| if big { large } else { small };
    let frame_p99 = ["scroll_wheel", "typing_callsign", "spots_50_per_s"]
        .iter()
        .map(|s| nested_median(summary, s, "p99_ms"))
        .fold(f64::NAN, f64::max);
    let edit_delete = nested_median(summary, "edit_qso_action", "p50_ms").max(nested_median(
        summary,
        "delete_qso_action",
        "p50_ms",
    ));
    let rows = [
        (
            "cold_start_to_interactive_frame_ms",
            summary_median(summary, "spawn_to_first_frame_ms"),
            pick(350.0, 550.0),
        ),
        (
            "log_readiness_ms",
            summary_median(summary, "spawn_to_ready_ms"),
            pick(1_500.0, 3_000.0),
        ),
        (
            "full_readiness_ms",
            summary_median(summary, "spawn_to_awards_ready_ms"),
            pick(1_500.0, 3_000.0),
        ),
        // §5.6 hypothesis 120 / 180 MB (the binding D-13 budget is 130 / 180 MB, d13_budgets).
        (
            "private_after_start_mb",
            summary_median(summary, "private_after_start_mb"),
            pick(120.0, 180.0),
        ),
        (
            "frame_p99_scroll_typing_spots_ms",
            frame_p99,
            pick(8.0, 16.0),
        ),
        (
            "save_qso_ms",
            nested_median(summary, "log_qso_action", "p50_ms"),
            pick(5.0, 10.0),
        ),
        ("edit_or_delete_ms", edit_delete, pick(10.0, 15.0)),
        (
            "fts_first_page_ms",
            summary_median(summary, "fts_first_page_ms"),
            pick(15.0, 40.0),
        ),
        (
            "export_adif_full_ms",
            summary_median(summary, "export_adif_full_ms"),
            pick(3_000.0, 8_000.0),
        ),
    ];
    Value::Array(
        rows.iter()
            .map(|(name, measured, hypothesis)| {
                json!({
                    "metric": name,
                    "kind": "§5.6 hypothesis, informational",
                    "measured_median": round3(*measured),
                    "hypothesis": hypothesis,
                    "ratio": round3(measured / hypothesis),
                    "within_hypothesis": measured <= hypothesis,
                })
            })
            .collect(),
    )
}

/// O12 (`v1.5.0` #10, 10B.1): where the maximum `log_qso` action sample lies — its index,
/// start offset within the scenario, the three slowest samples and whether the DbHandle had
/// queued or in-flight work just before each (diagnostics only, no assertion).
fn max_diagnostics(actions: &[f64], offsets: &[f64], busy: &[bool]) -> Value {
    let sample = |i: usize| {
        json!({
            "index": i,
            "ms": actions.get(i).copied().map(round3),
            "offset_ms": offsets.get(i).copied().map(round3),
            "busy_before": busy.get(i).copied(),
        })
    };
    let mut order: Vec<usize> = (0..actions.len()).collect();
    order.sort_by(|&a, &b| actions[b].total_cmp(&actions[a]).then(a.cmp(&b)));
    let max = order.first().copied();
    json!({
        "max_index": max,
        "max_ms": max.and_then(|i| actions.get(i)).copied().map(round3),
        "max_offset_ms": max.and_then(|i| offsets.get(i)).copied().map(round3),
        "max_busy_before": max.and_then(|i| busy.get(i)).copied(),
        "top3": order.iter().take(3).map(|&i| sample(i)).collect::<Vec<_>>(),
        "busy_before_samples": busy.iter().filter(|b| **b).count(),
    })
}

/// Binding D-13 budgets (OWNER 2026-12-07, peak clarified by O14 2026-12-11; roadmap progress
/// log §3), 200k / 500k on the D-31 profile: `met` per budget and an overall flag. Reported
/// only — the nightly job turns blocking after the 7-night rule (`v1.5.0` #10, 10B.1, O7).
/// `Key -> CAT / PTT OFF` is measured by `tests/perf_v150_cat_latency.rs`.
fn d13_budgets(qso_count: usize, summary: &Value) -> Value {
    let big = qso_count > 300_000;
    let pick = |small: f64, large: f64| if big { large } else { small };
    let rows: [(&str, f64, f64, &str); 19] = [
        (
            "cold_start_to_interactive_frame_ms",
            summary_median(summary, "spawn_to_first_frame_ms"),
            pick(350.0, 550.0),
            "median",
        ),
        (
            "full_readiness_ms",
            summary_median(summary, "spawn_to_awards_ready_ms"),
            pick(1_500.0, 3_000.0),
            "median",
        ),
        (
            "memory_after_start_mb",
            summary_median(summary, "private_after_start_mb"),
            pick(130.0, 180.0),
            "median; RssAnon (Linux) / private bytes (Windows)",
        ),
        (
            "rss_anon_peak_mb",
            summary_median(summary, "rss_anon_peak_mb"),
            pick(250.0, 350.0),
            "median; peak RssAnon / private bytes, 10 ms sampler (O14)",
        ),
        (
            "frame_p99_scroll_ms",
            nested_median(summary, "scroll_wheel", "p99_ms"),
            10.0,
            "median of p99",
        ),
        (
            "frame_p99_typing_ms",
            nested_median(summary, "typing_callsign", "p99_ms"),
            10.0,
            "median of p99",
        ),
        (
            "frame_p99_spots_50_per_s_ms",
            nested_median(summary, "spots_50_per_s", "p99_ms"),
            10.0,
            "median of p99",
        ),
        (
            "frame_p99_filter_typing_ms",
            nested_median(summary, "filter_typing", "p99_ms"),
            16.0,
            "median of p99",
        ),
        (
            "frame_max_tile_switch_ms",
            nested_median(summary, "tile_switch", "max_ms"),
            50.0,
            "median of max",
        ),
        (
            "frame_p99_after_save_ms",
            nested_median(summary, "log_qso_next_frame", "p99_ms"),
            16.0,
            "median of p99",
        ),
        (
            "frame_p99_after_edit_ms",
            nested_median(summary, "edit_qso_next_frame", "p99_ms"),
            16.0,
            "median of p99",
        ),
        (
            "frame_p99_after_delete_ms",
            nested_median(summary, "delete_qso_next_frame", "p99_ms"),
            16.0,
            "median of p99",
        ),
        (
            "save_qso_p50_ms",
            nested_median(summary, "log_qso_action", "p50_ms"),
            pick(5.0, 10.0),
            "median of p50",
        ),
        (
            "edit_qso_p50_ms",
            nested_median(summary, "edit_qso_action", "p50_ms"),
            pick(10.0, 15.0),
            "median of p50",
        ),
        (
            "delete_qso_p50_ms",
            nested_median(summary, "delete_qso_action", "p50_ms"),
            pick(10.0, 15.0),
            "median of p50",
        ),
        (
            "fts_first_page_ms",
            summary_median(summary, "fts_first_page_ms"),
            pick(15.0, 40.0),
            "median",
        ),
        (
            "export_adif_full_ms",
            summary_median(summary, "export_adif_full_ms"),
            pick(3_000.0, 8_000.0),
            "median",
        ),
        (
            "export_writer_lock_wait_max_ms",
            summary_median(summary, "export_writer_lock_wait_max_ms"),
            250.0,
            "median of max; continuous database lock during the export",
        ),
        (
            "frame_p99_idle_ms",
            nested_median(summary, "idle", "p99_ms"),
            pick(2.3, 3.4) * 1.15,
            "median of p99; regression <= 15% vs the 1.4.0 baseline (Windows 11, 2.3 / 3.4 ms)",
        ),
    ];
    let budgets: Vec<Value> = rows
        .iter()
        .map(|(name, measured, limit, basis)| {
            json!({
                "budget": name,
                "measured": round3(*measured),
                "limit": round3(*limit),
                "basis": basis,
                "met": *measured <= *limit,
            })
        })
        .collect();
    let all_met = rows.iter().all(|(_, measured, limit, _)| measured <= limit);
    json!({
        "binding": "D-13 (OWNER 2026-12-07, O14 2026-12-11); reported, no assertion until the 7-night rule",
        "all_met": all_met,
        "budgets": budgets,
        "measured_elsewhere": ["key_to_cat_and_ptt_off: tests/perf_v150_cat_latency.rs (idle L1/L2 p99 <= 5 / 10 ms)"],
    })
}

/// Kryteria wyjścia Bramki `v1.5.0` #5 (O2): binarne, z dokładnymi progami. RssAnon i
/// `LogIndex` + internery są wiążące przy 500k (ze starym `AwardsEngine`); brak pełnego
/// dziennika w pamięci pilnuje strażnik architektury i asercja fail-closed w procesie dziecka.
fn o2_exit_criteria(qso_count: usize, summary: &Value) -> Value {
    let big = qso_count > 300_000;
    let pick = |small: f64, large: f64| if big { large } else { small };
    let mut rows = vec![
        (
            "first_frame_ms",
            summary_median(summary, "spawn_to_first_frame_ms"),
            pick(350.0, 550.0),
        ),
        (
            "log_ready_ms",
            summary_median(summary, "spawn_to_ready_ms"),
            pick(1_500.0, 3_000.0),
        ),
        (
            "filter_typing_p99_ms",
            nested_median(summary, "filter_typing", "p99_ms"),
            16.0,
        ),
    ];
    if big {
        rows.push((
            "rss_anon_after_awards_mb",
            summary_median(summary, "private_after_start_mb"),
            420.0,
        ));
        rows.push((
            "log_index_and_interners_mb",
            summary_median(summary, "log_index_mb"),
            32.0,
        ));
    }
    let mut out: Vec<Value> = rows
        .iter()
        .map(|(name, measured, limit)| {
            json!({
                "criterion": name,
                "measured_median": round3(*measured),
                "limit": limit,
                "met": *measured <= *limit,
            })
        })
        .collect();
    out.push(json!({
        "criterion": "no_full_journal_in_memory",
        "measured_median": Value::Null,
        "limit": "guard v150_gui_never_loads_the_whole_journal + child fail-closed assertion",
        "met": true,
    }));
    Value::Array(out)
}

/// Adds MB fields and the spawn-to-first-frame figure to a child result.
fn enrich_child(mut result: Value, spawned_at: u128) -> Value {
    for (src, dst) in [
        ("log_index_bytes", "log_index_mb"),
        ("awards_bytes", "awards_mb"),
        ("rss_anon_peak_bytes", "rss_anon_peak_mb"),
    ] {
        if let Some(bytes) = result.get(src).and_then(Value::as_f64) {
            result[dst] = json!(round3(bytes / 1_048_576.0));
        }
    }
    for key in ["memory_log_ready", "memory_after_start", "memory_end"] {
        if let Some(Value::Object(m)) = result.get_mut(key) {
            for (src, dst) in [
                ("rss_bytes", "rss_mb"),
                ("peak_rss_bytes", "peak_rss_mb"),
                ("private_bytes", "private_mb"),
            ] {
                if let Some(b) = m.get(src).and_then(Value::as_f64) {
                    m.insert(dst.into(), json!(round3(b / 1_048_576.0)));
                }
            }
        }
    }
    let since_spawn = |result: &Value, key: &str| -> f64 {
        let stamp: u128 = result
            .pointer(&format!("/startup/{key}"))
            .and_then(Value::as_str)
            .and_then(|s| s.parse().ok())
            .unwrap_or_else(|| panic!("PERF FAIL-CLOSED: child timestamp {key}"));
        stamp.saturating_sub(spawned_at) as f64 / 1_000_000.0
    };
    let first_ms = since_spawn(&result, "first_frame_unix_nanos");
    let ready_ms = since_spawn(&result, "ready_unix_nanos");
    let awards_ms = since_spawn(&result, "awards_unix_nanos");
    if let Some(Value::Object(st)) = result.get_mut("startup") {
        st.insert("spawn_to_first_frame_ms".into(), json!(round3(first_ms)));
        st.insert("spawn_to_ready_ms".into(), json!(round3(ready_ms)));
        st.insert("spawn_to_awards_ready_ms".into(), json!(round3(awards_ms)));
    }
    result
}

fn git_commit() -> Value {
    if let Ok(sha) = std::env::var("GITHUB_SHA") {
        return json!(sha);
    }
    Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map_or(Value::Null, |o| {
            json!(String::from_utf8_lossy(&o.stdout).trim().to_string())
        })
}

#[test]
fn perf_v141_gui_data_baseline_e2e() {
    if std::env::var(CHILD_ENV).ok().as_deref() == Some("1") {
        return;
    }
    if std::env::var(OPT_IN_ENV).ok().as_deref() != Some("1") {
        eprintln!(
            "PERF BASELINE NOT REQUESTED: set {OPT_IN_ENV}=1 to run the headless GUI + data \
             benchmark (STAGE-V141-PERF-BASELINE)"
        );
        return;
    }
    if cfg!(debug_assertions) {
        panic!(
            "PERF FAIL-CLOSED: the baseline must run on an optimised build \
             (cargo test --release --test perf_v141_baseline)"
        );
    }

    let sizes = parse_sizes();
    let runs = parse_runs();
    let cpu_list = requested_cpu_list();
    let report_path = std::env::var(REPORT_ENV).map_or_else(
        |_| {
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target")
                .join("perf")
                .join("perf_v141_baseline.json")
        },
        PathBuf::from,
    );
    let started = Instant::now();
    let mut size_reports = Vec::new();

    for &qso_count in &sizes {
        let dir = tempfile::tempdir().expect("PERF FAIL-CLOSED: tempdir");
        let root = dir.path();
        let ref_dir = root.join("reference");
        std::fs::create_dir_all(&ref_dir).expect("PERF FAIL-CLOSED: reference dir");
        write_country_files(&ref_dir);
        let pristine = root.join("pristine.db");
        let (rows, generation_s, db_bytes) = generate_database(&pristine, qso_count);
        eprintln!(
            "PERF generated {rows} QSO in {generation_s:.1} s ({:.1} MB)",
            db_bytes as f64 / 1_048_576.0
        );

        let mut child_results = Vec::new();
        for run in 0..runs {
            let run_root = root.join(format!("run{run}"));
            std::fs::create_dir_all(&run_root).expect("PERF FAIL-CLOSED: run dir");
            let run_db = run_root.join("splogbook.db");
            std::fs::copy(&pristine, &run_db).expect("PERF FAIL-CLOSED: copy db");
            let out = run_root.join("result.json");
            let spawned_at = spawn_child(&run_root, &run_db, &ref_dir, &out, cpu_list.as_deref());
            let raw = std::fs::read(&out).expect("PERF FAIL-CLOSED: child result missing");
            let parsed: Value =
                serde_json::from_slice(&raw).expect("PERF FAIL-CLOSED: child result json");
            assert_eq!(
                parsed.get("journal_rows").and_then(Value::as_u64),
                Some(rows as u64),
                "PERF FAIL-CLOSED: child loaded an unexpected journal"
            );
            let enriched = enrich_child(parsed, spawned_at);
            eprintln!(
                "PERF {qso_count} run {run}: first frame {} ms, log ready {} ms, \
                 awards {} ms, RssAnon {} MB (peak {} MB), VmHWM {} MB, LogIndex {} MB, \
                 awards {} MB",
                enriched["startup"]["spawn_to_first_frame_ms"],
                enriched["startup"]["spawn_to_ready_ms"],
                enriched["startup"]["spawn_to_awards_ready_ms"],
                enriched["memory_after_start"]["private_mb"],
                enriched["rss_anon_peak_mb"],
                enriched["memory_detail_end"]["vm_hwm_mb"],
                enriched["log_index_mb"],
                enriched["awards_mb"]
            );
            child_results.push(enriched);
            remove_db_files(&run_db);
            let _ = std::fs::remove_dir_all(&run_root);
        }
        let summary = build_summary(&child_results);
        let hypotheses = hypothesis_check(qso_count, &summary);
        let exit_criteria = o2_exit_criteria(qso_count, &summary);
        let budgets = d13_budgets(qso_count, &summary);
        size_reports.push(json!({
            "d13_budgets": budgets,
            "o2_exit_criteria": exit_criteria,
            "qso_count_requested": qso_count,
            "journal_rows": rows,
            "db_bytes": db_bytes,
            "generation_s": round3(generation_s),
            "summary": summary,
            "hypotheses_5_6": hypotheses,
            "runs": child_results,
        }));
    }

    let report = json!({
        "schema": REPORT_SCHEMA,
        "stage": "STAGE-V141-PERF-BASELINE",
        "gate": "v1.5.0 #10 (10B.1b): after audit pass B, frame-after-save optimizations — D-13 budgets, O12 log_qso diagnostics",
        "generated_unix_s": unix_nanos_now() / 1_000_000_000,
        "app_version": env!("CARGO_PKG_VERSION"),
        "git_commit": git_commit(),
        "host": {
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "logical_cpus": std::thread::available_parallelism().map_or(0, std::num::NonZero::get),
            "cpu_limit_requested": cpu_list,
            "avx2_detected": avx2_detected(),
            "build": if cfg!(debug_assertions) { "debug" } else { "release" },
        },
        "method": {
            "runs_per_size": runs,
            "accesskit_tree": accesskit_tree_requested(),
            "screen_points": [SCREEN_W, SCREEN_H],
            "frame": "egui::Context::run_ui(render_main_ui) + Context::tessellate, CPU only",
            "startup_origin": "child test entry (before reference data load); \
                               spawn_to_first_frame_ms also includes process creation",
            "readiness": "log ready = LogIndex + first view page + SCP (startup_status() != \
                          LoadingLog); awards ready = legacy AwardsEngine rebuilt in log-load; \
                          between frames the UI waits for a worker signal at most one frame",
            "memory_binding": "memory_after_start = after awards ready (legacy AwardsEngine \
                               included, comparable with Step 0); memory_log_ready = before",
            "export": "ADIF streamed through the DbHandle read-only pool; a probe thread takes \
                       the writer lock every ~1 ms and records its wait",
            "aggregation": "per size: median/min/max over runs; per run: nearest-rank \
                            percentiles over frames; data layer best-of-N and median",
            "percentile_note": "nearest-rank: with n <= 100 samples p99 is the maximum sample \
                                (log_qso n=40, edit_qso/delete_qso n=30)",
            "scenario_isolation": "v1.5.0 #6c (O4a): before log_qso the harness waits (<= 5 s, \
                                   fail-closed) for the DbHandle queues/in-flight jobs and the \
                                   log-view worker to go idle; waited time in \
                                   scenarios.log_qso.quiesce_before_ms (v1.5.0 #10 O12: split \
                                   into db_quiesce_ms and viewer_idle_ms; max_diagnostics \
                                   gives index, offset and busy_before of the slowest samples)",
            "memory": "Windows: working set / peak working set / private bytes; \
                       Linux: VmRSS / VmHWM / RssAnon",
            "not_covered": [
                "process image loading before the test entry is only in spawn_to_first_frame_ms",
                "cold OS file cache (the database was just written by the orchestrator)",
                "GPU painting and presentation",
                "SpLogApp::start_background services (CAT, cluster telnet, REST API, WSJT-X link, plugins)",
                "online callbook lookups and alert sounds",
                "run-time AVX2 dispatch inside libraries cannot be disabled (see host.avx2_detected)",
            ],
        },
        "sizes": size_reports,
        "total_s": round3(started.elapsed().as_secs_f64()),
    });
    if let Some(parent) = report_path.parent() {
        std::fs::create_dir_all(parent).expect("PERF FAIL-CLOSED: report dir");
    }
    std::fs::write(
        &report_path,
        serde_json::to_vec_pretty(&report).expect("PERF FAIL-CLOSED: report json"),
    )
    .expect("PERF FAIL-CLOSED: write report");
    eprintln!("PERF REPORT written to {}", report_path.display());
    for size in report["sizes"].as_array().into_iter().flatten() {
        for row in size["d13_budgets"]["budgets"]
            .as_array()
            .into_iter()
            .flatten()
        {
            eprintln!(
                "PERF {:>7} D-13 {:<34} measured {:>10} limit {:>8} {}",
                size["qso_count_requested"],
                row["budget"].as_str().unwrap_or_default(),
                row["measured"],
                row["limit"],
                if row["met"].as_bool() == Some(true) {
                    "MET"
                } else {
                    "NOT MET"
                }
            );
        }
        eprintln!(
            "PERF {:>7} D-13 all budgets met: {}",
            size["qso_count_requested"], size["d13_budgets"]["all_met"]
        );
        for row in size["o2_exit_criteria"].as_array().into_iter().flatten() {
            eprintln!(
                "PERF {:>7} O2 {:<34} measured {:>10} limit {:>6} {}",
                size["qso_count_requested"],
                row["criterion"].as_str().unwrap_or_default(),
                row["measured_median"],
                row["limit"],
                if row["met"].as_bool() == Some(true) {
                    "MET"
                } else {
                    "NOT MET"
                }
            );
        }
        for row in size["hypotheses_5_6"].as_array().into_iter().flatten() {
            eprintln!(
                "PERF {:>7} {:<38} measured {:>10} hypothesis {:>8} {}",
                size["qso_count_requested"],
                row["metric"].as_str().unwrap_or_default(),
                row["measured_median"],
                row["hypothesis"],
                if row["within_hypothesis"].as_bool() == Some(true) {
                    "within"
                } else {
                    "OVER"
                }
            );
        }
    }
}

// ---------------------------------------------------------------------------------------
// Contract guards (always run, no measurement)
// ---------------------------------------------------------------------------------------

#[test]
fn perf_v141_synthetic_country_files_cover_generated_prefixes() {
    let dir = tempfile::tempdir().expect("tempdir");
    write_country_files(dir.path());
    let (matcher, _) = PrefixMatcher::load_from_country_files(
        &dir.path().join("cty.dat"),
        Some(&dir.path().join("cty.csv")),
    )
    .expect("synthetic country files parse");
    let mut rng = Rng(SEED);
    for (call, entity) in callsign_pool(&mut rng, 500) {
        let info = matcher
            .lookup(&call)
            .unwrap_or_else(|| panic!("synthetic call {call} must resolve"));
        assert_eq!(info.dxcc, ENTITIES[entity].dxcc, "{call}");
    }
}

#[test]
fn perf_v141_percentiles_use_nearest_rank() {
    let samples: Vec<f64> = (1..=100).map(f64::from).collect();
    assert!((percentile(&samples, 50.0) - 50.0).abs() < f64::EPSILON);
    assert!((percentile(&samples, 95.0) - 95.0).abs() < f64::EPSILON);
    assert!((percentile(&samples, 99.0) - 99.0).abs() < f64::EPSILON);
    assert!((percentile(&[7.0], 99.0) - 7.0).abs() < f64::EPSILON);
    assert!((median(&[3.0, 1.0, 2.0]) - 2.0).abs() < f64::EPSILON);
    assert!((median(&[4.0, 1.0, 2.0, 3.0]) - 2.5).abs() < f64::EPSILON);
}

#[test]
fn perf_v141_nightly_workflow_contract() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(".github")
        .join("workflows")
        .join("perf-nightly.yml");
    let workflow = std::fs::read_to_string(&path)
        .expect("read .github/workflows/perf-nightly.yml")
        .replace("\r\n", "\n");
    for required in [
        "schedule:",
        "workflow_dispatch:",
        "permissions:\n  contents: read",
        "toolchain: 1.99.0",
        "SPLOG_RUN_PERF_BASELINE: '1'",
        "SPLOG_PERF_CPUS: '2'",
        "taskset -c 0,1 cargo test --release --locked --test perf_v141_baseline",
        // v1.5.0 #9 (9B.2): benchmark opóźnień CAT w tym samym limicie CPU i w tym samym artefakcie.
        "SPLOG_RUN_CAT_LATENCY: '1'",
        "taskset -c 0,1 cargo test --release --locked --test perf_v150_cat_latency",
        "target/perf/perf_v150_cat_latency.json",
        "actions/upload-artifact@",
        "if-no-files-found: error",
    ] {
        assert!(
            workflow.contains(required),
            "perf-nightly.yml must contain: {required}"
        );
    }
    for forbidden in [
        "pull_request",
        "push:",
        "continue-on-error",
        "|| true",
        "contents: write",
    ] {
        assert!(
            !workflow.contains(forbidden),
            "perf-nightly.yml must not contain: {forbidden}"
        );
    }
    let ci = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join(".github")
            .join("workflows")
            .join("ci.yml"),
    )
    .expect("read ci.yml");
    assert!(
        !ci.contains(OPT_IN_ENV),
        "the PR/push CI must not run the timing benchmark"
    );
}
