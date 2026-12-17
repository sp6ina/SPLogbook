// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Wozniak (SP6INA)

//! Moduł statystyk i wykresów QSO — wykresy pasmo/emisja/godzina/miesiąc/QSL

use crate::core::database::DbError;
use crate::core::i18n::{Msg, key, tr};
use crate::gui::app::{DrillFilter, QslDrillStatus, SpLogApp};
use crate::gui::state::Tile;
use crate::gui::theme::ThemeExt;
use eframe::egui;

pub fn render_statistics_window(app: &mut SpLogApp, ctx: &egui::Context) {
    let lang = app.gui.appearance.language;
    let window = egui::Window::new(
        egui::RichText::new(format!("📊 {}", tr(key::STATS_WINDOW_TITLE, lang)))
            .size(12.0)
            .strong(),
    )
    .default_size([780.0, 580.0])
    .min_size([500.0, 400.0])
    .resizable(true);
    app.show_module_window(ctx, Tile::Statistics, window, render_statistics_body);
}

/// Treść modułu statystyk: okno albo kafelek pulpitu.
pub fn render_statistics_body(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let lang = app.gui.appearance.language;

    let palette = ui.palette();
    ui.horizontal(|ui| {
        ui.heading(
            egui::RichText::new(tr(key::STATS_CENTER_TITLE, lang))
                .size(15.0)
                .color(palette.accent),
        );
    });
    ui.add_space(2.0);

    // Zakładki statystyk
    ui.horizontal(|ui| {
        ui.selectable_value(
            &mut app.log_view.stats_tab,
            0,
            format!("📅 {}", tr(key::STATS_TAB_MONTHLY, lang)),
        );
        ui.selectable_value(
            &mut app.log_view.stats_tab,
            1,
            format!("📻 {}", tr(key::STATS_TAB_BANDS, lang)),
        );
        ui.selectable_value(
            &mut app.log_view.stats_tab,
            2,
            format!("📡 {}", tr(key::STATS_TAB_MODES, lang)),
        );
        ui.selectable_value(
            &mut app.log_view.stats_tab,
            3,
            format!("⏰ {}", tr(key::STATS_TAB_HOURLY, lang)),
        );
        ui.selectable_value(
            &mut app.log_view.stats_tab,
            4,
            format!("🌍 {}", tr(key::STATS_TAB_COUNTRIES, lang)),
        );
        ui.selectable_value(
            &mut app.log_view.stats_tab,
            5,
            format!("📬 {}", tr(key::STATS_TAB_QSL, lang)),
        );
    });
    ui.separator();

    // `10B.1b` (`B-05`): błąd zapytań — komunikat i „Ponów” zamiast trwałych zer.
    let current = StatsCacheKey {
        journal_id: app.active_journal.id.clone(),
        revision: app.log_view.log_revision,
    };
    let failure = stats_slot()
        .failed
        .as_ref()
        .filter(|(k, _)| *k == current)
        .map(|(_, error)| error.clone());
    if let Some(error) = failure {
        ui.horizontal(|ui| {
            ui.colored_label(palette.danger, error);
            if ui.button(tr(key::COMMON_RETRY, lang)).clicked() {
                retry_stats();
            }
        });
        ui.separator();
    }

    match app.log_view.stats_tab {
        0 => render_tab_monthly(app, ui),
        1 => render_tab_bands(app, ui),
        2 => render_tab_modes(app, ui),
        3 => render_tab_hourly(app, ui),
        4 => render_tab_countries(app, ui),
        _ => render_tab_qsl(app, ui),
    }
    // `v1.5.0` #6c (O3a): po serii zapisów kafelek odświeża się sam po odliczeniu debounce.
    if let Some(remaining) = stats_slot().repaint_after.take() {
        ui.ctx().request_repaint_after(remaining);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct StatsCacheKey {
    journal_id: String,
    revision: u64,
}

#[derive(Clone, Default)]
struct StatsCacheData {
    band: Vec<(String, i64)>,
    mode: Vec<(String, i64)>,
    monthly: Vec<(String, i64)>,
    hourly: Vec<(u32, i64)>,
    countries: Vec<(String, i64)>,
    qsl: (i64, i64, i64, i64),
}

/// Cache statystyk: wynik dla klucza (dziennik, rewizja) i klucz liczony właśnie w tle.
#[derive(Default)]
struct StatsSlot {
    ready: Option<(StatsCacheKey, StatsCacheData)>,
    pending: Option<StatsCacheKey>,
    /// Komunikaty błędów zapytań do pokazania w pasku stanu (wątek UI).
    errors: Vec<String>,
    /// Debounce (`v1.5.0` #6c, O3a): klucz nowej rewizji tego samego dziennika i chwila jej
    /// pierwszego zauważenia; każda kolejna rewizja przesuwa odliczanie.
    waiting: Option<(StatsCacheKey, std::time::Instant)>,
    /// Pozostały czas odliczania do odświeżenia kafelka bez wejścia użytkownika.
    repaint_after: Option<std::time::Duration>,
    /// `10B.1b` (`B-05`): zapytania dla klucza zawiodły (np. `Suspended` w trakcie podmiany
    /// pliku) — wynik nie jest zapisywany w `ready`, kafelek pokazuje błąd i „Ponów”, a ten
    /// klucz nie jest liczony ponownie bez decyzji operatora.
    failed: Option<(StatsCacheKey, String)>,
    /// Pokolenie cache (`B-05`): rośnie przy każdym unieważnieniu (zmiana dziennika, podmiana
    /// pliku bazy, zamknięcie programu) — wynik spóźnionego wątku `stats` jest odrzucany.
    generation: u64,
    /// Wątek `stats` w toku (dołączany przy zamknięciu programu).
    worker: Option<std::thread::JoinHandle<()>>,
}

/// Odstęp od ostatniej zmiany rewizji do ponownego liczenia statystyk tego samego dziennika
/// (`v1.5.0` #6c, O3a): seria zapisów nie uruchamia pełnych zapytań (~2–3 s przy 500k QSO)
/// po każdym QSO.
pub const STATS_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(1500);

/// Decyzja cache statystyk dla bieżącego klucza.
#[derive(Debug, PartialEq, Eq)]
enum StatsPlan {
    /// Wynik dla klucza jest gotowy albo właśnie liczony.
    Current,
    /// Uruchomić zapytania teraz.
    Spawn,
    /// Pokazać poprzedni wynik tego dziennika i odświeżyć po tym czasie.
    Wait(std::time::Duration),
    /// Zapytania dla klucza zawiodły — czekamy na „Ponów” (`B-05`).
    Failed,
}

impl StatsSlot {
    /// Pierwsze otwarcie (brak wyniku tego dziennika) i zmiana dziennika — od razu; nowa
    /// rewizja dziennika z wynikiem w cache — [`STATS_DEBOUNCE`] po ostatniej zmianie.
    fn plan(&mut self, key: &StatsCacheKey, now: std::time::Instant) -> StatsPlan {
        if self.failed.as_ref().is_some_and(|(k, _)| k == key) {
            return StatsPlan::Failed;
        }
        if self.ready.as_ref().is_some_and(|(k, _)| k == key) || self.pending.as_ref() == Some(key)
        {
            self.waiting = None;
            return StatsPlan::Current;
        }
        // Wynik tego dziennika w cache albo pierwsze zapytanie już w toku.
        let has_journal_result = self
            .ready
            .as_ref()
            .map(|(k, _)| k)
            .into_iter()
            .chain(self.pending.as_ref())
            .any(|k| k.journal_id == key.journal_id);
        if !has_journal_result {
            self.waiting = None;
            return StatsPlan::Spawn;
        }
        let since = match self.waiting.as_ref() {
            Some((k, since)) if k == key => *since,
            _ => {
                self.waiting = Some((key.clone(), now));
                now
            }
        };
        let elapsed = now.saturating_duration_since(since);
        if elapsed >= STATS_DEBOUNCE {
            self.waiting = None;
            StatsPlan::Spawn
        } else {
            StatsPlan::Wait(STATS_DEBOUNCE.saturating_sub(elapsed))
        }
    }
}

static STATS_CACHE: std::sync::OnceLock<std::sync::Mutex<StatsSlot>> = std::sync::OnceLock::new();

fn stats_slot() -> std::sync::MutexGuard<'static, StatsSlot> {
    STATS_CACHE
        .get_or_init(|| std::sync::Mutex::new(StatsSlot::default()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Unieważnia cache statystyk, np. przy zmianie aktywnego dziennika (DATA-005) i po podmianie
/// pliku bazy (`10B.1b`, `B-05`). Wątek w toku zostaje (dołącza go [`shutdown_stats_worker`]),
/// ale jego wynik należy już do starego pokolenia i jest odrzucany.
pub fn invalidate_stats_cache() {
    let mut slot = stats_slot();
    let generation = slot.generation.wrapping_add(1);
    let worker = slot.worker.take();
    *slot = StatsSlot {
        generation,
        worker,
        ..StatsSlot::default()
    };
}

/// Zamknięcie programu (`B-05`): unieważnia cache i czeka najwyżej `timeout` na wątek `stats`
/// (po zamknięciu `DbHandle` jego zapytanie kończy się od razu). Zwraca `true`, gdy wątku nie
/// ma albo został dołączony.
pub fn shutdown_stats_worker(timeout: std::time::Duration) -> bool {
    invalidate_stats_cache();
    let Some(worker) = stats_slot().worker.take() else {
        return true;
    };
    let deadline = std::time::Instant::now() + timeout;
    while !worker.is_finished() {
        if std::time::Instant::now() >= deadline {
            log::warn!("the statistics worker is still running at exit; detached");
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let _ = worker.join();
    true
}

/// Wynik wątku `stats` w slocie (`10B.1b`, `B-05`): tylko bieżące pokolenie i oczekiwany
/// klucz; błąd (np. `Suspended` przy podmianie pliku) nie zapisuje wyzerowanych statystyk jako
/// wyniku klucza, tylko stan błędu do „Ponów”.
fn store_stats_result(
    slot: &mut StatsSlot,
    generation: u64,
    job: StatsCacheKey,
    data: StatsCacheData,
    errors: Vec<String>,
) {
    if slot.generation != generation || slot.pending.as_ref() != Some(&job) {
        return;
    }
    slot.pending = None;
    if let Some(first) = errors.first() {
        slot.failed = Some((job, first.clone()));
    } else {
        slot.ready = Some((job, data));
    }
    slot.errors = errors;
}

/// „Ponów” po błędzie statystyk (`B-05`).
fn retry_stats() {
    stats_slot().failed = None;
}

/// Wyniki zapytań statystyk (każde może zawieść osobno, jak dawniej).
struct StatsQueries {
    band: Result<Vec<(String, i64)>, DbError>,
    mode: Result<Vec<(String, i64)>, DbError>,
    monthly: Result<Vec<(String, i64)>, DbError>,
    hourly: Result<Vec<(u32, i64)>, DbError>,
    countries: Result<Vec<(String, i64)>, DbError>,
    qsl: Result<(i64, i64, i64, i64), DbError>,
}

/// Dane i komunikaty błędów z wyników zapytań.
fn stats_data(
    queried: Result<StatsQueries, DbError>,
    lang: crate::core::i18n::Language,
) -> (StatsCacheData, Vec<String>) {
    let mut errors = Vec::new();
    let Ok(q) = queried.map_err(|e| {
        errors.push(Msg::new(key::STATS_ERR_OPEN_LOG).arg("err", &e).text(lang));
    }) else {
        return (StatsCacheData::default(), errors);
    };
    let mut fail = |msg: crate::core::i18n::Key, e: &DbError| {
        errors.push(Msg::new(msg).arg("err", e).text(lang));
    };
    let band = q.band.unwrap_or_else(|e| {
        fail(key::STATS_ERR_BANDS, &e);
        vec![]
    });
    let mode = q.mode.unwrap_or_else(|e| {
        fail(key::STATS_ERR_MODES, &e);
        vec![]
    });
    let monthly = match q.monthly {
        Ok(mut v) => {
            v.reverse();
            v
        }
        Err(e) => {
            fail(key::STATS_ERR_MONTHS, &e);
            vec![]
        }
    };
    let hourly = q.hourly.unwrap_or_else(|e| {
        fail(key::STATS_ERR_HOURS, &e);
        vec![]
    });
    let countries = q.countries.unwrap_or_else(|e| {
        fail(key::STATS_ERR_COUNTRIES, &e);
        vec![]
    });
    let qsl = q.qsl.unwrap_or_else(|e| {
        fail(key::STATS_ERR_QSL, &e);
        (0, 0, 0, 0)
    });
    let data = StatsCacheData {
        band,
        mode,
        monthly,
        hourly,
        countries,
        qsl,
    };
    (data, errors)
}

/// Zapytania statystyk w jednym zadaniu puli. `cancelled` jest sprawdzane przed każdym z nich
/// (`10B.1b`, `B-05`): podmiana pliku bazy i zamknięcie programu czekają najwyżej na jedno
/// zapytanie, a nie na całą serię (~2–3 s przy 500k QSO).
fn query_stats(
    db: &crate::core::database::DbHandle,
    journal_id: String,
    cancelled: impl Fn() -> bool + Send + 'static,
) -> Result<StatsQueries, DbError> {
    db.read_blocking(move |db| {
        let go_on = || {
            if cancelled() {
                crate::core::database::cancelled_read()
            } else {
                Ok(())
            }
        };
        go_on()?;
        let band = db.stats_qso_per_band_for_journal(&journal_id);
        go_on()?;
        let mode = db.stats_qso_per_mode_for_journal(&journal_id);
        go_on()?;
        let monthly = db.stats_qso_per_month_for_journal(&journal_id);
        go_on()?;
        let hourly = db.stats_activity_by_hour_for_journal(&journal_id);
        go_on()?;
        let countries = db.stats_top_countries_for_journal(&journal_id, 15);
        go_on()?;
        let qsl = db.stats_qsl_summary_for_journal(&journal_id);
        Ok(StatsQueries {
            band: band.map_err(DbError::Sqlite),
            mode: mode.map_err(DbError::Sqlite),
            monthly: monthly.map_err(DbError::Sqlite),
            hourly: hourly.map_err(DbError::Sqlite),
            countries: countries.map_err(DbError::Sqlite),
            qsl: qsl.map_err(DbError::Sqlite),
        })
    })
}

/// Statystyki zawsze z całego aktywnego dziennika (H-17) — zapytaniami SQL `stats.rs` przez
/// pulę RO `DbHandle` (`v1.5.0` #5, O12), z cache po rewizji widoku dziennika. Zapytania przy
/// 500k QSO trwają do ~2 s, więc liczy je wątek w tle; do czasu wyniku zakładka pokazuje
/// poprzedni stan tego dziennika (albo pusty), a wynik budzi UI.
fn get_cached_stats(app: &mut SpLogApp) -> StatsCacheData {
    let key = StatsCacheKey {
        journal_id: app.active_journal.id.clone(),
        revision: app.log_view.log_revision,
    };
    let mut slot = stats_slot();
    if let Some(error) = std::mem::take(&mut slot.errors).pop() {
        app.gui.chrome.status_message = Some(error);
    }
    let plan = slot.plan(&key, std::time::Instant::now());
    if let StatsPlan::Wait(remaining) = plan {
        slot.repaint_after = Some(remaining);
    }
    if let Some((cached_key, cached_data)) = slot.ready.as_ref()
        && *cached_key == key
    {
        return cached_data.clone();
    }
    if plan == StatsPlan::Spawn {
        slot.pending = Some(key.clone());
        let db = app.services.db.clone();
        let wake = std::sync::Arc::clone(&app.runtime.egui_ctx);
        let lang = app.gui.appearance.language;
        let job = key.clone();
        let generation = slot.generation;
        let spawned = std::thread::Builder::new()
            .name("stats".to_string())
            .spawn(move || {
                let cancelled = move || stats_slot().generation != generation;
                let queried = query_stats(&db, job.journal_id.clone(), cancelled);
                let (data, errors) = stats_data(queried, lang);
                store_stats_result(&mut stats_slot(), generation, job, data, errors);
                if let Ok(guard) = wake.lock()
                    && let Some(ctx) = guard.as_ref()
                {
                    ctx.request_repaint();
                }
            });
        match spawned {
            Ok(worker) => slot.worker = Some(worker),
            Err(e) => {
                log::error!("the statistics worker could not start: {e}");
                slot.pending = None;
            }
        }
    }
    slot.ready
        .as_ref()
        .filter(|(k, _)| k.journal_id == key.journal_id)
        .map(|(_, d)| d.clone())
        .unwrap_or_default()
}

/// Counts sorted by count (descending), ties by key, like `GROUP BY … ORDER BY cnt DESC`.
#[cfg(test)]
fn ranked<K: Ord>(counts: std::collections::HashMap<K, i64>) -> Vec<(K, i64)> {
    let mut ranked: Vec<(K, i64)> = counts.into_iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    ranked
}

/// Leading integer of a text, like SQLite `CAST(text AS INTEGER)`.
#[cfg(test)]
fn sqlite_leading_int(text: &str) -> i64 {
    let digits: String = text
        .trim_start()
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse().unwrap_or(0)
}

/// The statistics of the journal from full rows, with the same semantics as the
/// `stats_*_for_journal` queries (wzorzec testu zgodności SQL).
#[cfg(test)]
fn stats_from_rows(rows: &[crate::core::qso::QsoRecord]) -> StatsCacheData {
    use std::collections::HashMap;
    let mut band: HashMap<String, i64> = HashMap::new();
    let mut mode: HashMap<String, i64> = HashMap::new();
    let mut monthly: HashMap<String, i64> = HashMap::new();
    let mut hourly: HashMap<u32, i64> = HashMap::new();
    let mut countries: HashMap<String, i64> = HashMap::new();
    let mut qsl = (0_i64, 0_i64, 0_i64, 0_i64);
    for q in rows {
        *band.entry(q.band.clone()).or_default() += 1;
        *mode.entry(q.mode.clone()).or_default() += 1;
        let date: Vec<char> = q.qso_date.chars().filter(|c| *c != '-').collect();
        if date.len() >= 6 {
            let year: String = date.get(..4).unwrap_or_default().iter().collect();
            let month: String = date.get(4..6).unwrap_or_default().iter().collect();
            *monthly.entry(format!("{year}-{month}")).or_default() += 1;
        }
        let time: String = q.time_on.chars().filter(|c| *c != ':').collect();
        if time.chars().count() >= 2 {
            let hour_text: String = time.chars().take(2).collect();
            if let Ok(hour) = u32::try_from(sqlite_leading_int(&hour_text)) {
                *hourly.entry(hour).or_default() += 1;
            }
        }
        let country = q.country.clone().unwrap_or_else(|| "Unknown".to_string());
        *countries.entry(country).or_default() += 1;
        qsl.0 += 1;
        qsl.1 += i64::from(q.lotw_qsl_rcvd == "Y");
        qsl.2 += i64::from(q.eqsl_qsl_rcvd == "Y");
        qsl.3 += i64::from(q.qsl_rcvd == "Y");
    }
    let mut monthly: Vec<(String, i64)> = monthly.into_iter().collect();
    monthly.sort_by(|a, b| a.0.cmp(&b.0));
    let keep_from = monthly.len().saturating_sub(24);
    let monthly = monthly.split_off(keep_from);
    let mut hourly: Vec<(u32, i64)> = hourly.into_iter().collect();
    hourly.sort_unstable();
    let mut countries = ranked(countries);
    countries.truncate(15);
    StatsCacheData {
        band: ranked(band),
        mode: ranked(mode),
        monthly,
        hourly,
        countries,
        qsl,
    }
}

fn get_stats_band(app: &mut SpLogApp) -> Vec<(String, i64)> {
    get_cached_stats(app).band
}

fn get_stats_mode(app: &mut SpLogApp) -> Vec<(String, i64)> {
    get_cached_stats(app).mode
}

fn get_stats_monthly(app: &mut SpLogApp) -> Vec<(String, i64)> {
    get_cached_stats(app).monthly
}

fn get_stats_hourly(app: &mut SpLogApp) -> Vec<(u32, i64)> {
    get_cached_stats(app).hourly
}

fn get_stats_countries(app: &mut SpLogApp) -> Vec<(String, i64)> {
    get_cached_stats(app).countries
}

fn get_stats_qsl(app: &mut SpLogApp) -> (i64, i64, i64, i64) {
    get_cached_stats(app).qsl
}

/// Rysuje pionowy slupek na pozycji x, szerokosci w, wysokosci h (pixels), z kolorem i etykieta.
/// Zwraca indeks klikniętego słupka (dla drill-down do listy QSO).
fn bar_chart_clickable(
    ui: &mut egui::Ui,
    data: &[(String, i64)],
    color: egui::Color32,
    empty_text: &str,
) -> Option<usize> {
    if data.is_empty() {
        ui.label(empty_text);
        return None;
    }
    let palette = ui.palette();
    let max_val = data.iter().map(|(_, v)| *v).max().unwrap_or(1).max(1);
    let chart_h = 220.0f32;
    let bar_w = ((ui.available_width() - 60.0) / data.len() as f32).clamp(4.0, 60.0);
    let total_w = bar_w * data.len() as f32 + 60.0;

    let (resp, painter) =
        ui.allocate_painter(egui::vec2(total_w, chart_h + 40.0), egui::Sense::click());
    let origin = resp.rect.min;

    // Wykrycie kliknięcia konkretnego słupka na podstawie pozycji X
    let mut clicked: Option<usize> = None;
    if resp.clicked()
        && let Some(pos) = resp.interact_pointer_pos()
    {
        let rel = pos.x - origin.x - 30.0;
        if rel >= 0.0 {
            let idx = (rel / bar_w) as usize;
            if idx < data.len() {
                clicked = Some(idx);
            }
        }
    }

    for (i, (label, val)) in data.iter().enumerate() {
        let bar_h = (*val as f32 / max_val as f32) * chart_h;
        let x_pos = origin.x + 30.0 + i as f32 * bar_w;
        let bar_rect = egui::Rect::from_min_size(
            egui::pos2(x_pos + 1.0, origin.y + chart_h - bar_h),
            egui::vec2(bar_w - 2.0, bar_h),
        );
        painter.rect_filled(bar_rect, 2.0, color);

        // Podświetlenie aktywnego (najechany) słupka
        if let Some(pos) = resp.hover_pos() {
            let rel = pos.x - origin.x - 30.0;
            if rel >= 0.0 {
                let idx = (rel / bar_w) as usize;
                if idx == i {
                    painter.rect_stroke(
                        bar_rect,
                        2.0,
                        egui::Stroke::new(1.0_f32, palette.text_primary),
                        egui::StrokeKind::Inside,
                    );
                }
            }
        }

        // Wartość nad słupkiem
        if bar_h > 16.0 {
            painter.text(
                egui::pos2(x_pos + bar_w / 2.0, origin.y + chart_h - bar_h - 2.0),
                egui::Align2::CENTER_BOTTOM,
                format!("{val}"),
                egui::FontId::proportional(10.0),
                palette.text_primary,
            );
        }

        // Etykieta pod słupkiem (rotacja przez skrócenie)
        let short_label: String = label.chars().take(6).collect();
        painter.text(
            egui::pos2(x_pos + bar_w / 2.0, origin.y + chart_h + 4.0),
            egui::Align2::CENTER_TOP,
            &short_label,
            egui::FontId::proportional(9.0),
            palette.text_muted,
        );
    }

    // Linia bazowa
    painter.line_segment(
        [
            egui::pos2(origin.x + 28.0, origin.y + chart_h),
            egui::pos2(origin.x + total_w, origin.y + chart_h),
        ],
        egui::Stroke::new(1.0_f32, palette.border_subtle),
    );

    clicked
}

fn render_tab_monthly(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let lang = app.gui.appearance.language;
    let palette = ui.palette();
    ui.label(egui::RichText::new(tr(key::STATS_MONTHLY_DIST, lang)).strong());
    ui.label(
        egui::RichText::new(tr(key::STATS_DRILLDOWN_HINT, lang))
            .size(10.5)
            .color(palette.text_muted),
    );
    ui.add_space(4.0);
    let data = get_stats_monthly(app);
    let mut clicked: Option<usize> = None;
    egui::ScrollArea::horizontal().show(ui, |ui| {
        clicked = bar_chart_clickable(ui, &data, palette.series(0), tr(key::LOG_NO_RESULTS, lang));
    });
    if let Some(i) = clicked
        && let Some((month, _)) = data.get(i)
    {
        app.drill_down(DrillFilter::Month(month.clone()));
    }
    ui.add_space(8.0);
    // Tabela podsumowania
    ui.separator();
    let total: i64 = data.iter().map(|(_, v)| v).sum();
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(format!(
                "{}: {} QSO ({} m.)",
                tr(key::STATS_TOTAL_QSO_COUNT, lang),
                total,
                data.len()
            ))
            .strong(),
        );
        if let Some((best_month, best_val)) = data.iter().max_by_key(|(_, v)| v) {
            ui.label(format!("  |  MAX: {best_month} ({best_val} QSO)"));
        }
    });
}

fn render_tab_bands(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let lang = app.gui.appearance.language;
    let palette = ui.palette();
    ui.label(egui::RichText::new(tr(key::STATS_BANDS_DIST, lang)).strong());
    ui.label(
        egui::RichText::new(tr(key::STATS_DRILLDOWN_HINT, lang))
            .size(10.5)
            .color(palette.text_muted),
    );
    ui.add_space(4.0);
    let data = get_stats_band(app);
    if let Some(i) =
        bar_chart_clickable(ui, &data, palette.series(1), tr(key::LOG_NO_RESULTS, lang))
        && let Some((band, _)) = data.get(i)
    {
        app.drill_down(DrillFilter::Band(band.clone()));
    }
    ui.separator();
    egui::Grid::new("band_table")
        .striped(true)
        .spacing([20.0, 4.0])
        .show(ui, |ui| {
            ui.label(egui::RichText::new(tr(key::QSO_BAND, lang)).strong());
            ui.label(egui::RichText::new("QSO").strong());
            ui.label(egui::RichText::new("%").strong());
            ui.end_row();
            let total: i64 = data.iter().map(|(_, v)| v).sum::<i64>().max(1);
            for (band, cnt) in &data {
                ui.colored_label(palette.series(1), band);
                ui.label(format!("{cnt}"));
                ui.label(format!("{:.1}%", *cnt as f64 / total as f64 * 100.0));
                ui.end_row();
            }
        });
}

fn render_tab_modes(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let lang = app.gui.appearance.language;
    let palette = ui.palette();
    ui.label(egui::RichText::new(tr(key::STATS_MODES_DIST, lang)).strong());
    ui.label(
        egui::RichText::new(tr(key::STATS_DRILLDOWN_HINT, lang))
            .size(10.5)
            .color(palette.text_muted),
    );
    ui.add_space(4.0);
    let data = get_stats_mode(app);
    if let Some(i) =
        bar_chart_clickable(ui, &data, palette.series(2), tr(key::LOG_NO_RESULTS, lang))
        && let Some((mode, _)) = data.get(i)
    {
        app.drill_down(DrillFilter::Mode(mode.clone()));
    }
    ui.separator();
    egui::Grid::new("mode_table")
        .striped(true)
        .spacing([20.0, 4.0])
        .show(ui, |ui| {
            ui.label(egui::RichText::new(tr(key::QSO_MODE, lang)).strong());
            ui.label(egui::RichText::new("QSO").strong());
            ui.label(egui::RichText::new("%").strong());
            ui.end_row();
            let total: i64 = data.iter().map(|(_, v)| v).sum::<i64>().max(1);
            for (mode, cnt) in &data {
                ui.colored_label(palette.series(2), mode);
                ui.label(format!("{cnt}"));
                ui.label(format!("{:.1}%", *cnt as f64 / total as f64 * 100.0));
                ui.end_row();
            }
        });
}

fn render_tab_hourly(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let lang = app.gui.appearance.language;
    let palette = ui.palette();
    ui.label(egui::RichText::new(tr(key::STATS_ACTIVITY_HISTOGRAM, lang)).strong());
    ui.label(
        egui::RichText::new(tr(key::STATS_DRILLDOWN_HINT, lang))
            .size(10.5)
            .color(palette.text_muted),
    );
    ui.add_space(4.0);
    let raw = get_stats_hourly(app);
    // Uzupełnij brakujące godziny
    let mut hours = vec![(String::new(), 0i64); 24];
    for (hour, cnt) in &raw {
        if (*hour as usize) < 24 {
            hours[*hour as usize] = (format!("{hour:02}:00"), *cnt);
        }
    }
    for (h, item) in hours.iter_mut().enumerate() {
        if item.0.is_empty() {
            item.0 = format!("{h:02}:00");
        }
    }
    let mut clicked: Option<usize> = None;
    egui::ScrollArea::horizontal().show(ui, |ui| {
        clicked = bar_chart_clickable(ui, &hours, palette.series(3), tr(key::LOG_NO_RESULTS, lang));
    });
    if let Some(i) = clicked
        && i < 24
    {
        app.drill_down(DrillFilter::Hour(i as u32));
    }
    ui.separator();
    let peak = hours.iter().enumerate().max_by_key(|(_, (_, v))| v);
    if let Some((h, (_, cnt))) = peak
        && *cnt > 0
    {
        ui.label(format!(
            "{}: {:02}:00–{:02}:00 UTC ({} QSO)",
            tr(key::STATS_PEAK_ACTIVITY, lang),
            h,
            (h + 1) % 24,
            cnt
        ));
    }
}

fn render_tab_countries(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let lang = app.gui.appearance.language;
    let palette = ui.palette();
    ui.label(egui::RichText::new(tr(key::STATS_TOP_COUNTRIES_TITLE, lang)).strong());
    ui.label(
        egui::RichText::new(tr(key::STATS_DRILLDOWN_HINT, lang))
            .size(10.5)
            .color(palette.text_muted),
    );
    ui.add_space(4.0);
    let data = get_stats_countries(app);
    let max_val = data.iter().map(|(_, v)| *v).max().unwrap_or(1).max(1);
    let mut clicked_country: Option<String> = None;

    egui::ScrollArea::vertical().show(ui, |ui| {
        egui::Grid::new("countries_grid")
            .striped(true)
            .spacing([12.0, 4.0])
            .show(ui, |ui| {
                ui.label(egui::RichText::new("#").strong());
                ui.label(egui::RichText::new(tr(key::GEO_COUNTRY, lang)).strong());
                ui.label(egui::RichText::new("QSO").strong());
                ui.label(egui::RichText::new("%").strong());
                ui.end_row();

                for (rank, (country, cnt)) in data.iter().enumerate() {
                    ui.label(format!("{}.", rank + 1));
                    let resp = ui.link(egui::RichText::new(country).color(palette.accent));
                    if resp.clicked() {
                        clicked_country = Some(country.clone());
                    }
                    ui.label(format!("{cnt}"));

                    // Mini progress bar jako wykres
                    let progress = *cnt as f32 / max_val as f32;
                    ui.add(
                        egui::ProgressBar::new(progress)
                            .desired_width(160.0)
                            .fill(palette.accent),
                    );
                    ui.end_row();
                }
            });
    });

    if let Some(country) = clicked_country {
        app.drill_down(DrillFilter::Country(country));
    }
}

fn render_tab_qsl(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let lang = app.gui.appearance.language;
    let palette = ui.palette();
    let (total, lotw, eqsl, paper) = get_stats_qsl(app);
    ui.label(egui::RichText::new(tr(key::STATS_QSL_SUMMARY_TITLE, lang)).strong());
    ui.label(
        egui::RichText::new(tr(key::STATS_DRILLDOWN_HINT, lang))
            .size(10.5)
            .color(palette.text_muted),
    );
    ui.add_space(8.0);

    if total == 0 {
        ui.label(tr(key::LOG_NO_RESULTS, lang));
        return;
    }

    egui::Grid::new("qsl_grid")
        .spacing([20.0, 8.0])
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(format!("{}:", tr(key::STATS_TOTAL_QSO_COUNT, lang))).strong(),
            );
            ui.label(
                egui::RichText::new(format!("{total}"))
                    .size(18.0)
                    .color(palette.text_primary),
            );
            ui.end_row();

            ui.label(
                egui::RichText::new(format!("{}:", tr(key::STATS_LOTW_CONFIRMED_LABEL, lang)))
                    .strong()
                    .color(palette.success),
            );
            ui.label(
                egui::RichText::new(format!(
                    "{} ({:.1}%)",
                    lotw,
                    lotw as f64 / total as f64 * 100.0
                ))
                .color(palette.success),
            );
            ui.end_row();

            ui.label(
                egui::RichText::new(format!("{}:", tr(key::STATS_EQSL_CONFIRMED_LABEL, lang)))
                    .strong()
                    .color(palette.accent),
            );
            ui.label(
                egui::RichText::new(format!(
                    "{} ({:.1}%)",
                    eqsl,
                    eqsl as f64 / total as f64 * 100.0
                ))
                .color(palette.accent),
            );
            ui.end_row();

            ui.label(
                egui::RichText::new(format!("{}:", tr(key::STATS_PAPER_QSL_LABEL, lang)))
                    .strong()
                    .color(palette.warning),
            );
            ui.label(
                egui::RichText::new(format!(
                    "{} ({:.1}%)",
                    paper,
                    paper as f64 / total as f64 * 100.0
                ))
                .color(palette.warning),
            );
            ui.end_row();

            let unconfirmed = total.saturating_sub(lotw.max(eqsl).max(paper)).max(0);
            ui.label(
                egui::RichText::new(format!("{}:", tr(key::STATS_UNCONFIRMED_LABEL, lang)))
                    .strong()
                    .color(palette.text_muted),
            );
            ui.label(
                egui::RichText::new(format!(
                    "{} ({:.1}%)",
                    unconfirmed,
                    unconfirmed as f64 / total as f64 * 100.0
                ))
                .color(palette.text_muted),
            );
            ui.end_row();
        });

    ui.add_space(12.0);
    ui.separator();

    // Wizualizacja słupkowa
    ui.label(egui::RichText::new(tr(key::STATS_VISUALIZATION_LABEL, lang)).strong());
    ui.add_space(4.0);

    let unconfirmed = total.saturating_sub(lotw.max(eqsl).max(paper)).max(0);
    let bar_data = vec![
        ("LoTW".to_string(), lotw),
        ("eQSL".to_string(), eqsl),
        (tr(key::STATS_QSL_PAPER, lang).to_string(), paper),
        (tr(key::STATS_QSL_NONE, lang).to_string(), unconfirmed),
    ];
    if let Some(i) =
        bar_chart_clickable(ui, &bar_data, palette.accent, tr(key::LOG_NO_RESULTS, lang))
    {
        let filter = match i {
            0 => QslDrillStatus::Lotw,
            1 => QslDrillStatus::Eqsl,
            2 => QslDrillStatus::Paper,
            _ => QslDrillStatus::None,
        };
        app.drill_down(DrillFilter::Qsl(filter));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::database::LogDatabase;
    use crate::core::qso::QsoRecord;

    fn stats_key(journal: &str, revision: u64) -> StatsCacheKey {
        StatsCacheKey {
            journal_id: journal.to_string(),
            revision,
        }
    }

    /// `v1.5.0` #6c (O3a): pierwsze otwarcie i zmiana dziennika — od razu; seria zmian
    /// rewizji tego samego dziennika — dopiero `STATS_DEBOUNCE` po ostatniej zmianie.
    #[test]
    fn v150_stats_debounce_waits_after_revisions_but_not_on_first_open_or_journal_change() {
        use std::time::Duration;
        let t0 = std::time::Instant::now();
        let ms = |n: u64| t0 + Duration::from_millis(n);
        let mut slot = StatsSlot::default();

        // Pierwsze otwarcie: brak wyniku — natychmiast.
        assert_eq!(slot.plan(&stats_key("A", 1), ms(0)), StatsPlan::Spawn);
        slot.pending = Some(stats_key("A", 1));
        assert_eq!(slot.plan(&stats_key("A", 1), ms(1)), StatsPlan::Current);
        // Mutacja w trakcie pierwszego zapytania: już debounce (zapytanie w toku).
        assert_eq!(
            slot.plan(&stats_key("A", 2), ms(10)),
            StatsPlan::Wait(STATS_DEBOUNCE)
        );
        slot.pending = None;
        slot.ready = Some((stats_key("A", 1), StatsCacheData::default()));
        slot.waiting = None;

        // Seria zapisów co 400 ms: każda rewizja przesuwa odliczanie, nic nie startuje.
        for (n, at) in [(2, 100), (3, 500), (4, 900), (5, 1300)] {
            let plan = slot.plan(&stats_key("A", n), ms(at));
            assert_eq!(plan, StatsPlan::Wait(STATS_DEBOUNCE), "revision {n}");
            // Kolejne klatki tej samej rewizji odliczają pozostały czas.
            assert_eq!(
                slot.plan(&stats_key("A", n), ms(at + 300)),
                StatsPlan::Wait(Duration::from_millis(1200))
            );
        }
        // Tuż przed upływem 1,5 s od ostatniej zmiany — nadal czeka; po nim — startuje.
        assert_eq!(
            slot.plan(&stats_key("A", 5), ms(1300 + 1499)),
            StatsPlan::Wait(Duration::from_millis(1))
        );
        assert_eq!(
            slot.plan(&stats_key("A", 5), ms(1300 + 1500)),
            StatsPlan::Spawn
        );
        slot.pending = Some(stats_key("A", 5));
        assert_eq!(slot.plan(&stats_key("A", 5), ms(2900)), StatsPlan::Current);

        // Zmiana dziennika: wynik innego dziennika się nie liczy — od razu.
        assert_eq!(slot.plan(&stats_key("B", 5), ms(3000)), StatsPlan::Spawn);
        assert!(slot.waiting.is_none());
    }

    fn by_count<K: Ord + Clone>(mut rows: Vec<(K, i64)>) -> Vec<(K, i64)> {
        rows.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        rows
    }

    #[test]
    fn in_memory_statistics_match_the_sql_statistics() {
        let db = LogDatabase::open_in_memory().unwrap();
        let samples = [
            (
                "SP1AA",
                "20m",
                "CW",
                "20261101",
                "1200",
                Some("Poland"),
                "Y",
                "N",
                "N",
            ),
            (
                "SP2BB",
                "20m",
                "SSB",
                "2026-11-02",
                "12:30",
                Some("Poland"),
                "N",
                "Y",
                "N",
            ),
            (
                "DL1CC",
                "40m",
                "CW",
                "20261015",
                "0005",
                Some("Germany"),
                "N",
                "N",
                "Y",
            ),
            (
                "OK1DD", "40m", "FT8", "20250301", "235959", None, "Y", "Y", "Y",
            ),
            (
                "G1EE",
                "15m",
                "FT8",
                "20240101",
                "7",
                Some(""),
                "N",
                "N",
                "N",
            ),
            (
                "JA1FF",
                "15m",
                "CW",
                "2023",
                "1",
                Some("Japan"),
                "N",
                "N",
                "N",
            ),
        ];
        for (i, (call, band, mode, date, time, country, lotw, eqsl, paper)) in
            samples.iter().enumerate()
        {
            for repeat in 0..=(i % 3) {
                let mut q = QsoRecord::new(format!("{call}{repeat}"), *band, *mode);
                q.qso_date = (*date).to_string();
                q.time_on = format!("{time}{repeat}");
                q.country = country.map(str::to_string);
                q.lotw_qsl_rcvd = (*lotw).to_string();
                q.eqsl_qsl_rcvd = (*eqsl).to_string();
                q.qsl_rcvd = (*paper).to_string();
                db.insert_qso(&q).unwrap();
            }
        }
        let mut rows = db.get_all_qsos_for_journal("DEFAULT").unwrap();
        rows.reverse();
        let memory = stats_from_rows(&rows);

        assert_eq!(
            by_count(memory.band.clone()),
            by_count(db.stats_qso_per_band_for_journal("DEFAULT").unwrap())
        );
        assert_eq!(
            by_count(memory.mode.clone()),
            by_count(db.stats_qso_per_mode_for_journal("DEFAULT").unwrap())
        );
        let mut sql_monthly = db.stats_qso_per_month_for_journal("DEFAULT").unwrap();
        sql_monthly.reverse();
        assert_eq!(memory.monthly, sql_monthly);
        assert_eq!(
            memory.hourly,
            db.stats_activity_by_hour_for_journal("DEFAULT").unwrap()
        );
        assert_eq!(
            by_count(memory.countries.clone()),
            by_count(db.stats_top_countries_for_journal("DEFAULT", 15).unwrap())
        );
        assert_eq!(
            memory.qsl,
            db.stats_qsl_summary_for_journal("DEFAULT").unwrap()
        );
    }

    /// `10B.1b` (`B-05`): błąd zapytań nie zapisuje zer jako wyniku klucza — slot przechodzi
    /// w stan błędu (bez ponownego liczenia w każdej klatce), „Ponów” liczy od nowa, a wynik
    /// spóźnionego wątku starego pokolenia (podmiana pliku, zamknięcie) jest odrzucany.
    #[test]
    fn b_05_failed_statistics_are_not_cached_and_can_be_retried() {
        let key = StatsCacheKey {
            journal_id: "DEFAULT".to_string(),
            revision: 7,
        };
        let now = std::time::Instant::now();
        let mut slot = StatsSlot::default();
        assert_eq!(slot.plan(&key, now), StatsPlan::Spawn);
        slot.pending = Some(key.clone());
        let mut data = StatsCacheData::default();
        data.band = vec![("20m".to_string(), 3)];
        store_stats_result(
            &mut slot,
            0,
            key.clone(),
            StatsCacheData::default(),
            vec!["database suspended".to_string()],
        );
        assert!(slot.ready.is_none(), "zeros are not the result of the key");
        assert_eq!(
            slot.failed.as_ref().map(|(k, e)| (k, e.as_str())),
            Some((&key, "database suspended"))
        );
        assert_eq!(slot.plan(&key, now), StatsPlan::Failed, "no respawn loop");
        assert_eq!(slot.errors, ["database suspended"]);
        // „Ponów”: klucz liczy się od nowa.
        slot.failed = None;
        assert_eq!(slot.plan(&key, now), StatsPlan::Spawn);
        slot.pending = Some(key.clone());
        // Wynik starego pokolenia jest odrzucany.
        slot.generation = 1;
        store_stats_result(&mut slot, 0, key.clone(), data.clone(), Vec::new());
        assert!(slot.ready.is_none() && slot.pending.is_some());
        store_stats_result(&mut slot, 1, key.clone(), data, Vec::new());
        assert_eq!(
            slot.ready.as_ref().map(|(k, d)| (k, d.band.clone())),
            Some((&key, vec![("20m".to_string(), 3)]))
        );
        assert_eq!(slot.plan(&key, now), StatsPlan::Current);
    }

    /// `v1.5.0` #5: statystyki liczy wątek w tle zapytaniami SQL przez pulę RO; wynik po
    /// odświeżeniu jest dokładnie wynikiem zapytania.
    #[test]
    fn v150_statistics_come_from_sql_in_the_background() {
        use crate::gui::app::{AppDeps, AppInit, ShutdownPolicy, SpLogApp};
        use std::sync::{Arc, Mutex};
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("log.db");
        {
            let db = LogDatabase::open(&db_path).unwrap();
            for n in 0..60u32 {
                let band = ["20m", "40m", "15m"][n as usize % 3];
                let mut q = QsoRecord::new(format!("SP{n}STA"), band, "CW");
                q.qso_date = format!("2026{:02}{:02}", 1 + n % 12, 1 + n % 28);
                q.time_on = "120000".to_string();
                db.insert_qso(&q).unwrap();
            }
        }
        let deps = AppDeps {
            log_db: Arc::new(Mutex::new(LogDatabase::open(&db_path).unwrap())),
            prefix_matcher: Arc::new(crate::core::prefix::PrefixMatcher::empty()),
            scp_engine: Arc::new(Mutex::new(crate::core::scp::ScpEngine::new())),
        };
        let init = AppInit {
            config: crate::core::station::AppConfig::default(),
            config_file_path: dir.path().join("station_config.json"),
            active_db_path: db_path,
            shutdown_policy: ShutdownPolicy::None,
        };
        let mut app = SpLogApp::for_tests(init, deps);
        assert!(app.settle_log(std::time::Duration::from_secs(30)));
        let expected = {
            let db = app.services.log_db.lock().unwrap();
            (
                db.stats_qso_per_band_for_journal("DEFAULT").unwrap(),
                db.stats_qsl_summary_for_journal("DEFAULT").unwrap(),
            )
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            let got = (get_stats_band(&mut app), get_stats_qsl(&mut app));
            if got == expected {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "statistics never arrived: {got:?}"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
}
