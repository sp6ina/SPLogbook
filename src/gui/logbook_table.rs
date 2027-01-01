// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Wozniak (SP6INA)

use crate::core::database::delta::BATCH_DELTA_LIMIT;
use crate::core::i18n::{Language, Msg, key, tr};
use crate::gui::a11y;
use crate::gui::app::SpLogApp;
use crate::gui::app::app_history::reverse_label;
use crate::gui::log_grid::{self, GridView};
use crate::gui::qso_entry::{STANDARD_BANDS, STANDARD_MODES};
use crate::gui::removal::Removal;
use crate::gui::shortcuts::AppAction;
use crate::gui::state::log_view::EditingText;
use crate::gui::theme::{
    SPACE_MD, SPACE_XL, TEXT_BODY, TEXT_SUBHEADING, ThemeExt, danger_button, mono_table_cell,
    primary_button, secondary_button, section_header,
};
use crate::gui::window_footer;
use eframe::egui;
use egui_extras::{Column, TableBuilder};

pub fn render_logbook_window(app: &mut SpLogApp, ctx: &egui::Context) {
    if !app.views.panel_log.visible {
        return;
    }
    let lang = app.gui.appearance.language;
    if app.views.panel_log.floating {
        let mut still_open = true;
        let mut dock_back = false;
        let ((), captured_geo) = app.show_floating_viewport(
            ctx,
            egui::ViewportId::from_hash_of("logbook_viewport"),
            format!(
                "📋 {} ({} QSO) - SPLogbook",
                tr(key::TAB_LOGBOOK, lang),
                app.journal_len()
            ),
            [900.0, 560.0],
            [500.0, 280.0],
            app.views.panel_log.saved_pos,
            app.views.panel_log.saved_size,
            |app, ui| {
                egui::Panel::top("logbook_vp_bar").show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let palette = ui.palette();
                        if crate::gui::theme::dock_button(
                            ui,
                            &palette,
                            tr(key::WINDOW_DOCK, lang),
                            tr(key::WINDOW_DOCK_TOOLTIP, lang),
                        )
                        .clicked()
                        {
                            dock_back = true;
                        }
                        ui.separator();
                        if a11y::named(ui.button("🔄"), tr(key::BTN_REFRESH, lang)).clicked() {
                            app.reload_qsos();
                        }
                        if ui
                            .button(format!("⚙ {}", tr(key::COLUMNS_TITLE, lang)))
                            .clicked()
                        {
                            app.gui.windows.show_column_settings = true;
                        }
                        a11y::named(
                            ui.add(
                                egui::TextEdit::singleline(&mut app.log_view.search_query)
                                    .id(egui::Id::new("log_filter_input"))
                                    .hint_text(tr(key::QSO_SEARCH, lang))
                                    .desired_width(200.0),
                            ),
                            tr(key::QSO_SEARCH, lang),
                        );
                        let palette = ui.palette();
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(
                                egui::RichText::new(format!(
                                    "{}: {} QSO",
                                    tr(key::LOG_TOTAL_QSOS, lang),
                                    app.journal_len()
                                ))
                                .size(11.0)
                                .color(palette.text_muted),
                            );
                        });
                    });
                });
                egui::CentralPanel::default().show(ui, |ui| {
                    render_logbook_body(app, ui);
                });
                if ui.ctx().input(|i| i.viewport().close_requested()) {
                    still_open = false;
                }
            },
        );
        if let Some((pos, size)) = captured_geo
            && (app.views.panel_log.saved_pos != Some(pos)
                || app.views.panel_log.saved_size != Some(size))
        {
            app.views.panel_log.saved_pos = Some(pos);
            app.views.panel_log.saved_size = Some(size);
            app.save_station_config();
        }
        if dock_back {
            app.dock_tile("log");
            app.save_station_config();
        }
        if !still_open {
            app.views.panel_log.visible = false;
            app.views.panel_log.floating = false;
            app.save_station_config();
        }
        return;
    }
    let mut open = app.views.panel_log.visible;
    let screen = ctx.content_rect();
    let right_w = 360.0_f32.min((screen.width() - 500.0).max(200.0));
    let mid_w = (screen.width() - 488.0 - right_w - 20.0).max(380.0);
    let default_pos = [screen.min.x + 488.0, screen.min.y + 8.0];
    let default_size = [mid_w, (screen.height() * 0.56).max(340.0)];
    let mut win = egui::Window::new(
        egui::RichText::new(format!(
            "   📋 {} ({} QSO)",
            tr(key::TAB_LOGBOOK, lang),
            app.journal_len()
        ))
        .size(12.0)
        .strong(),
    )
    .open(&mut open)
    .min_size([400.0, 240.0])
    .resizable(true)
    .collapsible(true)
    .constrain_to(screen);
    if app.gui.workspace.reset_layout_requested {
        win = win.current_pos(default_pos).default_size(default_size);
    } else if let Some(pos) = app.views.panel_log.saved_pos {
        let sz = app.views.panel_log.saved_size.unwrap_or(default_size);
        win = win.current_pos(pos).default_size(sz);
    } else {
        win = win.default_pos(default_pos).default_size(default_size);
    }
    let win_res = win.show(ctx, |ui| {
        ui.horizontal(|ui| {
            if a11y::named(ui.button("🔄"), tr(key::BTN_REFRESH, lang)).clicked() {
                app.reload_qsos();
            }
            if ui
                .button(format!("⚙ {}", tr(key::COLUMNS_TITLE, lang)))
                .clicked()
            {
                app.gui.windows.show_column_settings = true;
            }
            a11y::named(
                ui.add(
                    egui::TextEdit::singleline(&mut app.log_view.search_query)
                        .id(egui::Id::new("log_filter_input"))
                        .hint_text(tr(key::QSO_SEARCH, lang))
                        .desired_width(180.0),
                ),
                tr(key::QSO_SEARCH, lang),
            );
            let palette = ui.palette();
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    egui::RichText::new(format!(
                        "{}: {} QSO",
                        tr(key::LOG_TOTAL_QSOS, lang),
                        app.journal_len()
                    ))
                    .size(11.0)
                    .color(palette.text_muted),
                );
            });
        });
        ui.separator();
        render_logbook_body(app, ui);
    });
    if let Some(ref res) = win_res {
        crate::gui::render_titlebar_popout_button_if(
            ctx,
            "logbook_popout_btn",
            res.response.layer_id,
            res.response.rect,
            &mut app.views.panel_log.floating,
            true,
            app.gui.appearance.language,
        );
        if app.views.panel_log.floating {
            app.save_station_config();
        }
        if res.response.dragged() || res.response.drag_stopped() {
            let rect = res.response.rect;
            let new_pos = [rect.min.x, rect.min.y];
            let new_size = [rect.width(), rect.height()];
            if app.views.panel_log.saved_pos != Some(new_pos)
                || app.views.panel_log.saved_size != Some(new_size)
            {
                app.views.panel_log.saved_pos = Some(new_pos);
                app.views.panel_log.saved_size = Some(new_size);
            }
            if res.response.drag_stopped() {
                app.save_station_config();
            }
        }
    }
    if !open {
        app.views.panel_log.visible = false;
        app.save_station_config();
    }
}

pub fn col_display_name(
    col_id: &str,
    default_label: &str,
    lang: crate::core::i18n::Language,
) -> String {
    match col_id {
        "nr" => "Nr".to_string(),
        "date" => tr(key::QSO_DATE, lang).to_string(),
        "time" => tr(key::QSO_TIME, lang).to_string(),
        "callsign" => tr(key::QSO_CALLSIGN, lang).to_string(),
        "band" => tr(key::QSO_BAND, lang).to_string(),
        "mode" => tr(key::QSO_MODE, lang).to_string(),
        "rst_s" => tr(key::QSO_RST_SENT, lang).to_string(),
        "rst_r" => tr(key::QSO_RST_RCVD, lang).to_string(),
        "country" => tr(key::GEO_COUNTRY, lang).to_string(),
        "name" => tr(key::QSO_NAME, lang).to_string(),
        "qsl" => "QSL".to_string(),
        "freq" => tr(key::QSO_FREQ, lang).to_string(),
        "cqz" => tr(key::GEO_CQ_ZONE, lang).to_string(),
        "iota" => tr(key::QSO_IOTA, lang).to_string(),
        "comment" => tr(key::QSO_COMMENT, lang).to_string(),
        _ => default_label.to_string(),
    }
}

const SORT_UP: &str = " ⏶";
const SORT_DOWN: &str = " ⏷";

/// O tyle kolumna może być szersza niż w ustawieniach, zanim jej nazwa zajmie dwa wiersze.
const HEADER_EXTRA: f32 = 25.0;

/// Nazwa kolumny w nagłówku (w razie potrzeby w dwóch wierszach) i szerokość, w której mieści
/// się cała, także ze strzałką sortowania.
fn header_text(ui: &egui::Ui, id: &str, label: &str, least: f32) -> (String, f32) {
    let arrow = sort_col_id_for(id).map_or("", |_| SORT_DOWN);
    let room = |text: &str| crate::gui::text_room::button(ui, text);
    let one_line = room(&format!("{label}{arrow}"));
    let split = label
        .match_indices(' ')
        .map(|(at, _)| {
            let (first, second) = (&label[..at], &label[at + 1..]);
            let width = room(first).max(room(&format!("{second}{arrow}")));
            (format!("{first}\n{second}"), width)
        })
        .min_by(|a, b| a.1.total_cmp(&b.1));
    match split {
        Some((text, width)) if one_line > least + HEADER_EXTRA => (text, width.max(least)),
        _ => (label.to_string(), one_line.max(least)),
    }
}

/// Nagłówek kolumny: cała nazwa, a w kolumnie zwężonej przez operatora skrócona, z dymkiem.
struct HeaderName<'a> {
    full: &'a str,
    text: &'a str,
    need: f32,
}

impl HeaderName<'_> {
    fn fits(&self, ui: &egui::Ui) -> bool {
        ui.available_width() + 1.0 >= self.need
    }

    fn label(&self, ui: &egui::Ui, arrow: &str) -> egui::RichText {
        let text = if self.fits(ui) { self.text } else { self.full };
        egui::RichText::new(format!("{text}{arrow}")).strong()
    }

    /// Dwa wiersze to nie skrót: egui skraca do jednego wiersza, gdy się go o to nie poprosi.
    fn wrap(&self, ui: &egui::Ui) -> egui::TextWrapMode {
        if self.fits(ui) {
            egui::TextWrapMode::Extend
        } else {
            egui::TextWrapMode::Truncate
        }
    }
}

fn sort_header_btn(
    ui: &mut egui::Ui,
    name: &HeaderName<'_>,
    col_id: u8,
    sort_col: u8,
    sort_asc: bool,
) -> (bool, bool) {
    let arrow = if sort_col == col_id {
        if sort_asc { SORT_UP } else { SORT_DOWN }
    } else {
        ""
    };
    let (fits, wrap) = (name.fits(ui), name.wrap(ui));
    // Poza kolejnością `Tab`: z klawiatury nagłówek obsługuje tabela.
    let button = egui::Button::new(name.label(ui, arrow))
        .sense(egui::Sense::CLICK)
        .wrap_mode(wrap);
    let mut response = ui.add(button);
    if !fits {
        response = response.on_hover_text(name.full);
    }
    let clicked = response.clicked();
    if clicked {
        if sort_col == col_id {
            (true, !sort_asc)
        } else {
            (true, false)
        }
    } else {
        (false, sort_asc)
    }
}

/// Nazwa kolumny `id` z ustawień tabeli.
pub(crate) fn column_name(
    config: &crate::core::station::AppConfig,
    id: &str,
    lang: Language,
) -> String {
    let column = config.logbook_columns.iter().find(|column| column.id == id);
    col_display_name(id, column.map_or("", |column| &column.label), lang)
}

pub(crate) fn sort_col_id_for(col_id: &str) -> Option<u8> {
    match col_id {
        "date" => Some(0),
        "callsign" => Some(1),
        "band" => Some(2),
        "mode" => Some(3),
        "country" => Some(4),
        _ => None,
    }
}

/// Bezalokacyjne sprawdzenie zawierania podciągu bez rozróżniania wielkości liter (ASCII + pełny fallback UTF-8).
#[inline]
pub(crate) fn contains_case_insensitive(haystack: &str, needle_upper: &str) -> bool {
    if needle_upper.is_empty() {
        return true;
    }
    if haystack.len() < needle_upper.len() {
        return false;
    }
    if haystack.is_ascii() && needle_upper.is_ascii() {
        let haystack_bytes = haystack.as_bytes();
        let needle_bytes = needle_upper.as_bytes();
        return haystack_bytes
            .windows(needle_bytes.len())
            .any(|w| w.eq_ignore_ascii_case(needle_bytes));
    }

    // Bezalokacyjny fallback Unicode: okno przesuwne porównuje znaki przez ich
    // rozwinięcie do wielkich liter (char::to_uppercase nie alokuje na stercie).
    for (start, _) in haystack.char_indices() {
        let mut h_chars = haystack[start..].chars();
        let mut n_chars = needle_upper.chars();
        let mut matched = true;
        loop {
            match n_chars.next() {
                None => break,
                Some(nc) => {
                    if let Some(hc) = h_chars.next() {
                        if !hc.to_uppercase().eq(nc.to_uppercase()) {
                            matched = false;
                            break;
                        }
                    } else {
                        matched = false;
                        break;
                    }
                }
            }
        }
        if matched {
            return true;
        }
    }
    false
}

/// Stała szerokość kolumny akcji (✏ 🗑 🔊), niezależna od języka.
const ACTIONS_COLUMN_WIDTH: f32 = 84.0;

/// Stan pusty tabeli logbooka.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogEmptyState {
    /// Dziennik nie zawiera żadnych QSO.
    EmptyLogbook,
    /// Dziennik ma QSO, ale filtr/wyszukiwanie nie zwraca żadnego.
    NoMatches,
}

/// Wyznacza stan pusty: `total` to liczba QSO po filtrach, `journal_has_qsos` — czy dziennik
/// w ogóle zawiera QSO.
#[must_use]
pub fn log_empty_state(total: usize, journal_has_qsos: bool) -> Option<LogEmptyState> {
    if total > 0 {
        None
    } else if journal_has_qsos {
        Some(LogEmptyState::NoMatches)
    } else {
        Some(LogEmptyState::EmptyLogbook)
    }
}

/// Wyśrodkowany komunikat stanu pustego; zwraca `true`, gdy kliknięto „Wyczyść filtr”.
fn render_log_empty_state(
    ui: &mut egui::Ui,
    palette: &crate::gui::theme::Palette,
    lang: crate::core::i18n::Language,
    state: LogEmptyState,
) -> bool {
    let mut clear_filter = false;
    ui.vertical_centered(|ui| {
        ui.add_space(SPACE_XL * 2.0);
        match state {
            LogEmptyState::EmptyLogbook => {
                ui.label(
                    egui::RichText::new(tr(key::LOG_EMPTY_TITLE, lang))
                        .strong()
                        .size(TEXT_SUBHEADING)
                        .color(palette.text_primary),
                );
                ui.add_space(SPACE_MD);
                ui.label(
                    egui::RichText::new(tr(key::LOG_EMPTY_HINT, lang))
                        .size(TEXT_BODY)
                        .color(palette.text_muted),
                );
            }
            LogEmptyState::NoMatches => {
                ui.label(
                    egui::RichText::new(tr(key::LOG_NO_MATCHES_TITLE, lang))
                        .strong()
                        .size(TEXT_SUBHEADING)
                        .color(palette.text_primary),
                );
                ui.add_space(SPACE_MD);
                if ui
                    .add(secondary_button(palette, tr(key::LOG_CLEAR_FILTER, lang)))
                    .clicked()
                {
                    clear_filter = true;
                }
            }
        }
    });
    clear_filter
}

/// Treść jednej komórki tabeli.
fn render_cell(
    ui: &mut egui::Ui,
    qso: &crate::core::qso::QsoRecord,
    column: &str,
    number: Option<usize>,
    palette: &crate::gui::theme::Palette,
) {
    match column {
        "nr" => {
            ui.label(number.map_or_else(|| "—".to_string(), |number| number.to_string()));
        }
        "date" => {
            ui.label(&qso.qso_date);
        }
        "time" => {
            ui.label(mono_table_cell(&qso.time_on));
        }
        "callsign" => {
            let call_color = if qso.lotw_qsl_rcvd == "Y" {
                palette.qsl_rcvd
            } else {
                palette.accent
            };
            ui.label(mono_table_cell(&qso.callsign).strong().color(call_color));
        }
        "band" => {
            ui.label(&qso.band);
        }
        "mode" => {
            ui.label(egui::RichText::new(&qso.mode).color(palette.text_primary));
        }
        "rst_s" => {
            ui.label(&qso.rst_sent);
        }
        "rst_r" => {
            ui.label(&qso.rst_rcvd);
        }
        "country" => {
            ui.label(qso.country.as_deref().unwrap_or("-"));
        }
        "name" => {
            ui.label(qso.name.as_deref().unwrap_or(""));
        }
        "freq" => {
            let freq_str = qso
                .freq
                .as_ref()
                .map(std::string::ToString::to_string)
                .unwrap_or_default();
            ui.label(mono_table_cell(freq_str));
        }
        "cqz" => {
            let cqz_str = qso
                .cqz
                .as_ref()
                .map(std::string::ToString::to_string)
                .unwrap_or_default();
            ui.label(cqz_str);
        }
        "iota" => {
            ui.label(qso.iota.as_deref().unwrap_or(""));
        }
        "comment" => {
            ui.label(qso.comment.as_deref().unwrap_or(""));
        }
        _ => {
            ui.label("");
        }
    }
}

/// Wiersze bieżącej strony: `id` wyniku silnika `LogIndex` i wiersze z cache stron
/// (`v1.5.0` #5).
struct PageRows {
    ids: Vec<i64>,
    rows: std::collections::HashMap<i64, std::sync::Arc<crate::core::qso::QsoRecord>>,
    /// Zakres strony, o który zapytano w tej klatce.
    read: std::ops::Range<usize>,
}

/// Numer chronologiczny wiersza z `LogIndex`.
fn qso_number(
    qso: &crate::core::qso::QsoRecord,
    index: Option<&crate::core::log_index::LogIndex>,
) -> Option<usize> {
    let id = qso.id?;
    let chrono = crate::core::database::schema::chrono_utc(&qso.qso_date, &qso.time_on)
        .unwrap_or(crate::core::log_index::NO_CHRONO);
    index?.number_of((chrono, id))
}

/// Komunikat o nieudanym odczycie wierszy z „Ponów”.
pub(crate) fn render_page_error(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let Some(error) = app.log.page_error.clone() else {
        return;
    };
    let lang = app.gui.appearance.language;
    let text = Msg::new(key::LOG_LOAD_ERROR).arg("err", &error).text(lang);
    ui.horizontal_wrapped(|ui| {
        let label = ui.colored_label(ui.palette().danger, &text);
        a11y::live_text(&label, egui::accesskit::Live::Polite, &text);
        if ui.button(tr(key::COMMON_RETRY, lang)).clicked() {
            app.log.page_error = None;
            ui.ctx().request_repaint();
        }
    });
}

pub fn render_logbook_body(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let lang = app.gui.appearance.language;
    let palette = ui.palette();

    // `10B.1b` (`B-12`): budowa indeksu zawiodła — komunikat i „Ponów” zamiast spinnera.
    if app.log.index.is_none()
        && let Some(error) = app.log.index_error.clone()
    {
        let mut retry = false;
        ui.horizontal(|ui| {
            ui.colored_label(
                palette.danger,
                Msg::new(key::LOG_LOAD_ERROR).arg("err", &error).text(lang),
            );
            retry = ui.button(tr(key::COMMON_RETRY, lang)).clicked();
        });
        if retry {
            app.request_log_load(crate::core::log_index::loader::steps::ALL);
        }
        return;
    }
    // `F-LOW-13`: zapytanie widoku zawiodło. Filtr i przyciski zostają, bo przyczyną może być
    // sam filtr.
    if let Some(error) = app.log.view_error.clone() {
        ui.horizontal_wrapped(|ui| {
            a11y::live_text(
                &ui.colored_label(
                    palette.danger,
                    Msg::new(key::LOG_LOAD_ERROR).arg("err", &error).text(lang),
                ),
                egui::accesskit::Live::Polite,
                &error,
            );
            if ui.button(tr(key::COMMON_RETRY, lang)).clicked() {
                app.log.submitted = None;
                app.log.result_key = None;
            }
        });
    }
    render_page_error(app, ui);
    // `v1.5.0` #5: wiersze tabeli to wynik silnika `LogIndex` z workera `log-view`.
    if app.log.result.is_none()
        && app.startup_status() == crate::gui::state::StartupStatus::LoadingLog
    {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(tr(key::LOG_LOADING, lang));
        });
        return;
    }
    let total = app.log_view_total();
    app.sync_grid(log_grid::is_in_use(app, ui.ctx()));
    log_grid::handle_keys(app, ui.ctx());
    let mut window = app.log_view.pagination_window(total);

    // Aktywny filtr drill-down ze statystyk — widoczny pasek z przyciskiem czyszczenia
    if let Some(ref d) = app.log_view.drill_filter {
        let label = d.label(lang);
        let mut clear = false;
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(format!(
                    "🔎 {}: {}",
                    tr(key::STATS_DRILLDOWN_FILTER, lang),
                    label
                ))
                .size(12.0)
                .color(palette.accent),
            );
            if a11y::named(ui.small_button("✖"), tr(key::STATS_DRILLDOWN_CLEAR, lang))
                .on_hover_text(tr(key::STATS_DRILLDOWN_CLEAR, lang))
                .clicked()
            {
                clear = true;
            }
        });
        ui.add_space(2.0);
        if clear {
            app.clear_drill_down();
        }
    }

    // Pasek paginacji — wszystkie obliczenia pochodzą z centralnego modelu.
    ui.horizontal(|ui| {
        ui.label(tr(key::LOG_ROWS_PER_PAGE, lang));
        for &size in &crate::gui::state::log_view::LOG_PAGE_SIZES {
            let lbl = if size == 0 {
                tr(key::LOG_ALL_ROWS, lang).to_string()
            } else {
                size.to_string()
            };
            if ui
                .selectable_label(app.log_view.page_size == size, &lbl)
                .clicked()
            {
                app.log_view.page_size = size;
                app.log_view.page = 0;
                window = app.log_view.pagination_window(total);
            }
        }
        ui.separator();
        if let Some(first) = window.first_row_number() {
            ui.label(format!("{}-{} / {}", first, window.end, window.total_items));
        } else {
            ui.label(tr(key::LOG_NO_RESULTS, lang));
        }
        if app.log_view.page_size > 0 {
            let previous = window.previous_page();
            if a11y::named(
                ui.add_enabled(previous.is_some(), egui::Button::new("◀")),
                tr(key::A11Y_PAGE_PREVIOUS, lang),
            )
            .clicked()
                && let Some(page) = previous
            {
                app.log_view.page = page;
                window = app.log_view.pagination_window(total);
            }
            match window.one_based_page() {
                Some(page) => ui.label(format!("{page}/{}", window.page_count)),
                None => ui.label("0/0"),
            };
            let next = window.next_page();
            if a11y::named(
                ui.add_enabled(next.is_some(), egui::Button::new("▶")),
                tr(key::A11Y_PAGE_NEXT, lang),
            )
            .clicked()
                && let Some(page) = next
            {
                app.log_view.page = page;
                window = app.log_view.pagination_window(total);
            }
        }
        ui.separator();
        if ui
            .add_enabled(
                app.log_view.history.undo_hint().is_some(),
                egui::Button::new(format!("↩ {}", tr(key::LOG_UNDO, lang))),
            )
            .on_hover_ui(|ui| {
                ui.label(reverse_label(app, true));
            })
            .clicked()
        {
            app.perform_undo();
        }
        if ui
            .add_enabled(
                app.log_view.history.redo_hint().is_some(),
                egui::Button::new(format!("↪ {}", tr(key::LOG_REDO, lang))),
            )
            .on_hover_ui(|ui| {
                ui.label(reverse_label(app, false));
            })
            .clicked()
        {
            app.perform_redo();
        }
        if ui.button(tr(key::HISTORY_MENU, lang)).clicked() {
            app.log_view.history.window.open(None);
        }
    });
    ui.separator();

    // Pasek operacji masowych (widoczny, gdy cokolwiek zaznaczono)
    if !app.log_view.selected_qso_ids.is_empty() {
        ui.horizontal(|ui| {
            let count = app.log_view.selected_qso_ids.len();
            ui.label(
                egui::RichText::new(
                    Msg::new(key::LOG_SELECTED_COUNT)
                        .arg("count", count)
                        .text(lang),
                )
                .color(palette.accent),
            );
            if ui
                .add(danger_button(
                    &palette,
                    format!("🗑 {}", tr(key::QSO_DELETE, lang)),
                ))
                .clicked()
            {
                app.log_view.confirm_bulk_delete = true;
            }
            if ui.button(tr(key::BULK_TITLE, lang)).clicked() {
                app.open_bulk_edit();
            }
            if a11y::named(ui.button("✖"), tr(key::LOG_CLEAR_SELECTION, lang))
                .on_hover_text(tr(key::LOG_CLEAR_SELECTION, lang))
                .clicked()
            {
                app.log_view.selected_qso_ids.clear();
            }
        });
        ui.separator();
    }

    // Stan pusty: osobny komunikat dla pustego dziennika i dla braku dopasowań filtra.
    if let Some(empty) = log_empty_state(total, app.journal_len() > 0)
        && !app.log_view.confirm_bulk_delete
    {
        if render_log_empty_state(ui, &palette, lang, empty) {
            app.log_view.search_query.clear();
            app.clear_drill_down();
            // `10B.1b` (`B-11`): „Wyczyść filtr” zdejmuje też filtr zaawansowany.
            app.clear_advanced_filter();
            app.gui.dialogs.advanced_filter_dialog.is_filtered_active = false;
        }
        app.log_view.grid.focus_requested = false;
        return;
    }

    // Wyznacz zakres strony — model normalizuje page i gwarantuje start <= end <= total.
    let page = {
        let ids: Vec<i64> = app
            .log
            .result
            .as_ref()
            .and_then(|r| window.slice_of(&r.ids))
            .map(<[i64]>::to_vec)
            .unwrap_or_default();
        // Strona do `PREFETCH_PAGE_ROWS` wierszy jest czytana w całości; dłuższa („wszystkie”)
        // tylko wokół wierszy widocznych w poprzedniej klatce.
        let (lo, hi) = if ids.len() <= crate::gui::app::app_log::PREFETCH_PAGE_ROWS {
            (0, ids.len())
        } else {
            let (first, last) = app.log.visible_rows;
            let lo = first.saturating_sub(64).min(ids.len());
            (lo, last.saturating_add(64).min(ids.len()).max(lo))
        };
        let rows = app.log_rows_by_id(ids.get(lo..hi).unwrap_or_default());
        PageRows {
            ids,
            rows,
            read: lo..hi,
        }
    };
    let index_snapshot = app.log.index.clone();
    let mut visible_rows: Option<(usize, usize)> = None;
    let mut missing_rows = false;

    let mut qso_to_edit: Option<i64> = None;
    let mut qso_id_to_delete: Option<i64> = None;
    let mut audio_to_play: Option<String> = None;
    let mut new_sc = app.log_view.sort_column;
    let mut new_sa = app.log_view.sort_asc;

    // Snapshot widocznych kolumn (id, wyświetlana etykieta, szerokość)
    let visible_cols: Vec<(String, String, f32)> = app
        .config
        .logbook_columns
        .iter()
        .filter(|c| c.visible)
        .map(|c| {
            (
                c.id.clone(),
                col_display_name(&c.id, &c.label, lang),
                c.width,
            )
        })
        .collect();

    // Identyfikatory QSO na bieżącej stronie (do zaznaczania zbiorowego)
    let page_ids: Vec<i64> = page.ids.clone();
    let all_selected = !page_ids.is_empty()
        && page_ids
            .iter()
            .all(|id| app.log_view.selected_qso_ids.contains(id));
    let mut toggle_page = false;

    let row_height = 22.0;

    // H-13: tabela jest celem kontekstu fokusu `LogTable` (osiągalna klawiszem Tab). Klik w
    // wiersz nie zabiera fokusu, więc globalne skróty działają dalej.
    let table_focus = ui.interact(
        ui.available_rect_before_wrap(),
        egui::Id::new("logbook_table"),
        egui::Sense::focusable_noninteractive(),
    );

    log_grid::keep_focus(app, &table_focus);
    let mut grid = GridView::new(app, ui.ctx(), palette);
    let mut editor = app.log_view.grid.cell.take();
    let mut cell_changed = false;
    // Klik wybiera komórkę i nie zabiera fokusu (H-13), dwuklik otwiera jej edycję.
    let (pressed, double) = ui.input(|i| {
        let button = egui::PointerButton::Primary;
        (
            i.pointer.button_clicked(button),
            i.pointer.button_double_clicked(button),
        )
    });
    let mut clicked: Option<(i64, String)> = None;
    let mut toggled: Option<i64> = None;
    let selected_ids = &app.log_view.selected_qso_ids;
    let is_selected = |id: Option<i64>| id.is_some_and(|id| selected_ids.contains(&id));
    let headers: Vec<String> = visible_cols
        .iter()
        .map(|(id, _, _)| log_grid::header_name(app, id))
        .collect();
    let scroll_to = app
        .log_view
        .grid
        .scroll
        .then(|| app.log_view.grid.position.checked_sub(window.start))
        .flatten()
        .filter(|row| *row < page.ids.len());

    let row_pitch = row_height + ui.spacing().item_spacing.y;
    // Szerokości kolumn są pamiętane osobno dla każdego języka: nazwy mają różną długość.
    let columns: Vec<(String, f32)> = visible_cols
        .iter()
        .map(|(id, label, width)| header_text(ui, id, label, *width))
        .collect();
    let two_lines = columns.iter().any(|(text, _)| text.contains('\n'));
    let second_line = ui.text_style_height(&egui::TextStyle::Button);
    let header_height = 22.0 + if two_lines { second_line } else { 0.0 };
    let mut table = TableBuilder::new(ui)
        .id_salt(("logbook_table", lang.code()))
        .striped(true)
        .resizable(true)
        .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
        .column(Column::exact(ACTIONS_COLUMN_WIDTH).clip(true))
        .column(Column::exact(24.0));
    for (_, width) in &columns {
        table = table.column(
            Column::initial(*width)
                .at_least(28.0)
                .clip(true)
                .resizable(true),
        );
    }

    if let Some(row) = scroll_to {
        table = table.scroll_to_row(row, None);
    }

    let shown = table
        .header(header_height, |mut header| {
            // Zwarty nagłówek ("⚙") — pełna nazwa w wybranym języku w tooltipie, aby długie
            // tłumaczenia (np. FR „Actions disponibles”) nie wypychały kolumny Znak.
            header.col(|ui| {
                ui.label(egui::RichText::new("⚙").strong())
                    .on_hover_text(tr(key::LEDGER_COL_ACTIONS, lang));
            });
            header.col(|ui| {
                let name = || tr(key::A11Y_LOG_SELECT_ALL, lang).to_string();
                toggle_page = log_grid::row_checkbox(ui, all_selected, name);
            });
            for (((id, label, _w), spoken), (text, need)) in
                visible_cols.iter().zip(&headers).zip(&columns)
            {
                header.col(|ui| {
                    let name = HeaderName {
                        full: label,
                        text,
                        need: *need,
                    };
                    if let Some(sc_id) = sort_col_id_for(id) {
                        let (clicked, sort_asc) = sort_header_btn(ui, &name, sc_id, new_sc, new_sa);
                        if clicked {
                            new_sc = sc_id;
                            new_sa = sort_asc;
                        }
                    } else {
                        let wrap = name.wrap(ui);
                        ui.add(egui::Label::new(name.label(ui, "")).wrap_mode(wrap));
                    }
                    grid.mark_cell(ui, None, id, || spoken.clone());
                });
            }
        })
        .body(|body| {
            body.rows(row_height, page.ids.len(), |mut row| {
                let position = row.index();
                visible_rows = Some(visible_rows.map_or((position, position + 1), |(a, b)| {
                    (a.min(position), b.max(position + 1))
                }));
                // P-12: the row is borrowed, not cloned; a copy is made only for the edit
                // or delete action that was actually clicked.
                // F-16: `get` jest jedynym dostępem do wiersza (bez indeksowania slice).
                let PageRows { ids, rows, read } = &page;
                let Some(qso) = ids.get(position).and_then(|id| rows.get(id)) else {
                    // Wiersz spoza doczytanego zakresu: następna klatka go doczyta. Wiersz, o
                    // który już pytano, nie pojawi się od samego rysowania.
                    missing_rows |= !read.contains(&position);
                    row.col(|ui| {
                        ui.label("…");
                    });
                    return;
                };
                let qso: &crate::core::qso::QsoRecord = qso;
                let qso_id = qso.id;

                row.col(|ui| {
                    ui.horizontal(|ui| {
                        if a11y::named_with(log_grid::row_button(ui, "✏"), || {
                            format!("{}: {}", tr(key::LOG_EDIT_TOOLTIP, lang), qso.callsign)
                        })
                        .on_hover_text(tr(key::LOG_EDIT_TOOLTIP, lang))
                        .clicked()
                        {
                            qso_to_edit = qso_id;
                        }
                        if a11y::named_with(log_grid::row_button(ui, "🗑"), || {
                            format!("{}: {}", tr(key::LOG_DELETE_TOOLTIP, lang), qso.callsign)
                        })
                        .on_hover_text(tr(key::LOG_DELETE_TOOLTIP, lang))
                        .clicked()
                        {
                            qso_id_to_delete = qso_id;
                        }
                        if let Some(ref audio_path) = qso.audio_file
                            && a11y::named_with(log_grid::row_button(ui, "🔊"), || {
                                format!("{}: {}", tr(key::A11Y_LOG_PLAY_AUDIO, lang), qso.callsign)
                            })
                            .clicked()
                        {
                            audio_to_play = Some(audio_path.clone());
                        }
                    });
                });

                row.col(|ui| {
                    if let Some(id) = qso_id {
                        let name = || {
                            format!(
                                "{}: {} {} {}",
                                tr(key::A11Y_LOG_SELECT_ROW, lang),
                                qso.callsign,
                                qso.qso_date,
                                qso.time_on
                            )
                        };
                        if log_grid::row_checkbox(ui, is_selected(qso_id), name) {
                            toggled = Some(id);
                        }
                    }
                });

                for (col_id, label, _w) in &visible_cols {
                    let (_, cell) = row.col(|ui| {
                        let editor = editor.as_mut().filter(|cell| {
                            Some(cell.id) == qso_id && cell.field.column() == col_id
                        });
                        if let Some(editor) = editor {
                            cell_changed |=
                                log_grid::render_cell_editor(ui, editor, &palette, label);
                            return;
                        }
                        let number = (col_id == "nr")
                            .then(|| qso_number(qso, index_snapshot.as_ref()))
                            .flatten();
                        if col_id == "qsl" {
                            crate::gui::services_view::state_cell(ui, qso, lang);
                        } else {
                            render_cell(ui, qso, col_id, number, &palette);
                        }
                        grid.mark_cell(ui, qso_id, col_id, || {
                            let value = match number {
                                Some(number) => number.to_string(),
                                None => log_grid::cell_text(qso, col_id, lang),
                            };
                            let selected = is_selected(qso_id);
                            log_grid::spoken_cell(label, &value, &qso.callsign, selected, lang)
                        });
                    });
                    // Etykiety przejmują klik (da się w nich zaznaczyć tekst), więc liczy się
                    // miejsce wskaźnika, a nie klik komórki.
                    if (pressed || double) && cell.contains_pointer() {
                        clicked = qso_id.map(|id| (id, col_id.clone()));
                    }
                }
            });
        });
    app.log.rows_per_screen = (shown.inner_rect.height() / row_pitch).floor() as usize;

    grid.describe_table(&table_focus);
    app.log_view.grid.cell = editor;
    if scroll_to.is_some() {
        app.log_view.grid.scroll = false;
    }
    if cell_changed {
        app.note_cell_change();
    }
    if let Some((id, column)) = clicked {
        app.activate_cell(id, &column);
        if double {
            app.edit_active_cell();
        }
    }
    if let Some(id) = toggled
        && !app.log_view.selected_qso_ids.remove(&id)
    {
        app.log_view.selected_qso_ids.insert(id);
    }

    // Zastosuj nowe sortowanie
    app.log_view.sort_column = new_sc;
    app.log_view.sort_asc = new_sa;

    // Zastosuj przełączenie zaznaczenia całej strony
    if toggle_page {
        app.select_page();
    }

    if let Some(rows) = visible_rows {
        app.log.visible_rows = rows;
    }
    if missing_rows {
        ui.ctx().request_repaint();
    }

    if let Some(id) = qso_to_edit {
        app.open_qso_editor(id);
    }
    if let Some(path) = audio_to_play {
        log_grid::play_recording(app, &path);
    }
    if let Some(id) = qso_id_to_delete {
        app.delete_qso_by_id(id);
    }

    // `Esc` w osobnym oknie dziennika; w głównym obsługuje go rejestr skrótów.
    if app.log_view.confirm_bulk_delete
        && ui.ctx().viewport_id() != egui::ViewportId::ROOT
        && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
    {
        app.log_view.confirm_bulk_delete = false;
    }
    if app.log_view.confirm_bulk_delete {
        let count = app.log_view.selected_qso_ids.len();
        let mut open = true;
        let ctx = ui.ctx().clone();
        egui::Window::new(tr(key::QSO_DELETE, lang))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .show(&ctx, |ui| {
                let body = if count > BATCH_DELTA_LIMIT {
                    Msg::new(key::LOG_CONFIRM_LARGE_DELETE_BODY).arg("limit", BATCH_DELTA_LIMIT)
                } else {
                    Msg::new(key::LOG_CONFIRM_BULK_DELETE_BODY)
                        .arg("key", app.shortcut_label(AppAction::Undo))
                };
                ui.label(body.arg("count", count).text(lang));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let delete = ui.add(danger_button(
                        &palette,
                        format!("🗑 {}", tr(key::QSO_DELETE, lang)),
                    ));
                    let cancel = ui.add(secondary_button(&palette, tr(key::BTN_CANCEL, lang)));
                    // Usunięcia ponad limit nie da się cofnąć po restarcie, więc tam `Enter`
                    // trafia najpierw na „Anuluj”.
                    let buttons = [delete.id, cancel.id];
                    if !ctx.memory(|m| m.focused().is_some_and(|id| buttons.contains(&id))) {
                        if count > BATCH_DELTA_LIMIT {
                            cancel.request_focus();
                        } else {
                            delete.request_focus();
                        }
                    }
                    if delete.clicked() {
                        app.log_view.confirm_bulk_delete = false;
                        app.delete_selected_qso();
                    }
                    if cancel.clicked() {
                        app.log_view.confirm_bulk_delete = false;
                    }
                });
            });
        if !open {
            app.log_view.confirm_bulk_delete = false;
        }
    }
}

/// Opcje `ComboBox`: lista standardowa; gdy bieżąca wartość jest niestandardowa
/// (np. pasmo „5m” lub tryb „JT65”), trafia na początek, aby edycja nie gubiła danych.
#[must_use]
pub fn combo_options(current: &str, standard: &[&str]) -> Vec<String> {
    let mut options: Vec<String> = Vec::with_capacity(standard.len() + 1);
    if !current.trim().is_empty() && !standard.contains(&current) {
        options.push(current.to_string());
    }
    options.extend(standard.iter().map(|s| (*s).to_string()));
    options
}

/// `ComboBox` wyboru wartości tekstowej z listy standardowej (z zachowaniem wartości bieżącej).
fn value_combo(
    ui: &mut egui::Ui,
    id_salt: &str,
    name: &str,
    value: &mut String,
    standard: &[&str],
) {
    let options = combo_options(value, standard);
    a11y::named(
        egui::ComboBox::from_id_salt(id_salt)
            .selected_text(value.as_str())
            .width(70.0)
            .show_ui(ui, |ui| {
                for option in options {
                    ui.selectable_value(value, option.clone(), option);
                }
            })
            .response,
        name,
    );
}

/// Pola ADIF spoza formularza: zmiana wartości i usunięcie.
fn render_extra_fields(ui: &mut egui::Ui, fields: &mut Vec<(String, String)>, lang: Language) {
    let mut removed = None;
    egui::ScrollArea::vertical()
        .id_salt("edit_qso_extra")
        .max_height(120.0)
        .show(ui, |ui| {
            for (index, (name, value)) in fields.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    let label = ui.label(name.as_str());
                    let edit = egui::TextEdit::singleline(value).desired_width(260.0);
                    a11y::labelled(ui.add(edit), &label);
                    let remove = Msg::new(key::QSO_EXTRA_REMOVE).arg("field", name.as_str());
                    if a11y::named_with(ui.small_button("🗑"), || remove.text(lang)).clicked() {
                        removed = Some(index);
                    }
                });
            }
        });
    if let Some(index) = removed {
        fields.remove(index);
    }
}

/// Czy w tej klatce naciśnięto `Enter` w polu tekstowym okna `window`. Wołane przed rysowaniem
/// okna, bo `Enter` zabiera fokus polu.
fn enter_in_window(app: &SpLogApp, ctx: &egui::Context, window: &str) -> bool {
    let window = egui::Id::new(window);
    !app.ptt.gates.ime_composing
        && ctx.input(|i| i.key_pressed(egui::Key::Enter) && i.modifiers.is_none())
        && ctx.text_edit_focused()
        && ctx
            .memory(egui::Memory::focused)
            .and_then(|id| ctx.read_response(id))
            .is_some_and(|field| field.layer_id.id == window)
}

/// Okno dialogowe edycji rekordu QSO
pub fn render_edit_qso_dialog(app: &mut SpLogApp, ctx: &egui::Context) {
    if app.log_view.editing_qso.is_none() {
        return;
    }
    let lang = app.gui.appearance.language;
    let mut is_open = true;
    let mut should_save = false;
    let mut should_cancel = false;
    let mut history = None;
    // `Enter` w polach „Dodaj pole ADIF” dodaje pole, a nie zapisuje całego QSO.
    let adding = crate::gui::programme_fields::is_adding(ctx);
    let entered = enter_in_window(app, ctx, "edit_qso_dialog") && !adding;
    let visible = app.config.entry_fields;
    let view = &app.log_view;
    let note = view
        .editing_base
        .as_ref()
        .zip(view.editing_qso.as_ref())
        .filter(|(before, after)| before.callsign != after.callsign)
        .and_then(|(before, after)| app.recount_note(before, after));

    if let Some(ref mut qso) = app.log_view.editing_qso {
        let texts = app
            .log_view
            .editing_text
            .get_or_insert_with(|| EditingText::of(qso));
        // H-10: stałe ID — tytuł zmienia się z każdym znakiem pola znaku, a ID z tytułu
        // zabierało fokus z pola i resetowało pozycję okna.
        let title = format!("✏ {} - {}", tr(key::QSO_EDIT_TITLE, lang), qso.callsign);
        egui::Window::new(&title)
            .id(egui::Id::new("edit_qso_dialog"))
            .open(&mut is_open)
            .default_size([460.0, 690.0])
            .resizable(true)
            .show(ctx, |ui| {
                let palette = ui.palette();
                crate::gui::text_room::title(ui, &title);
                let fields = egui::ScrollArea::vertical().id_salt("edit_qso_fields");
                let fields = fields.max_height(window_footer::room_on_screen(ui));
                fields.show(ui, |ui| {
                    ui.group(|ui| {
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new(tr(key::QSO_CALLSIGN, lang)).strong());
                            let call = a11y::named(
                                ui.add(
                                    egui::TextEdit::singleline(&mut qso.callsign)
                                        .desired_width(120.0),
                                ),
                                tr(key::QSO_CALLSIGN, lang),
                            );
                            if std::mem::take(&mut texts.focus) {
                                call.request_focus();
                            }
                            ui.label(tr(key::QSO_BAND, lang));
                            value_combo(
                                ui,
                                "edit_qso_band",
                                tr(key::QSO_BAND, lang),
                                &mut qso.band,
                                &STANDARD_BANDS,
                            );
                            ui.label(tr(key::QSO_MODE, lang));
                            value_combo(
                                ui,
                                "edit_qso_mode",
                                tr(key::QSO_MODE, lang),
                                &mut qso.mode,
                                &STANDARD_MODES,
                            );
                        });
                        ui.horizontal(|ui| {
                            ui.label(tr(key::QSO_DATE, lang));
                            a11y::named(
                                ui.add(
                                    egui::TextEdit::singleline(&mut qso.qso_date)
                                        .desired_width(90.0),
                                ),
                                tr(key::QSO_DATE, lang),
                            );
                            ui.label(tr(key::QSO_TIME, lang));
                            a11y::named(
                                ui.add(
                                    egui::TextEdit::singleline(&mut qso.time_on)
                                        .desired_width(70.0),
                                ),
                                tr(key::QSO_TIME, lang),
                            );
                        });
                        ui.horizontal(|ui| {
                            ui.label(tr(key::QSO_RST_SENT, lang));
                            a11y::named(
                                ui.add(
                                    egui::TextEdit::singleline(&mut qso.rst_sent)
                                        .desired_width(60.0),
                                ),
                                tr(key::QSO_RST_SENT, lang),
                            );
                            ui.label(tr(key::QSO_RST_RCVD, lang));
                            a11y::named(
                                ui.add(
                                    egui::TextEdit::singleline(&mut qso.rst_rcvd)
                                        .desired_width(60.0),
                                ),
                                tr(key::QSO_RST_RCVD, lang),
                            );
                        });
                        ui.horizontal(|ui| {
                            for (name, text, width) in [
                                (key::QSO_FREQ, &mut texts.frequency, 90.0),
                                (key::GEO_CQ_ZONE, &mut texts.cq_zone, 40.0),
                            ] {
                                let label = ui.label(tr(name, lang));
                                let field = egui::TextEdit::singleline(text).desired_width(width);
                                a11y::labelled(ui.add(field), &label);
                            }
                        });
                        if let Some(note) = &note {
                            ui.label(note);
                        }
                    });
                    ui.add_space(6.0);
                    ui.group(|ui| {
                        ui.horizontal(|ui| {
                            ui.label(tr(key::QSO_NAME, lang));
                            let mut value = qso.name.clone().unwrap_or_default();
                            if a11y::named(
                                ui.add(egui::TextEdit::singleline(&mut value).desired_width(130.0)),
                                tr(key::QSO_NAME, lang),
                            )
                            .changed()
                            {
                                qso.name = if value.is_empty() { None } else { Some(value) };
                            }
                            ui.label(tr(key::QSO_LOCATOR, lang));
                            let mut value = qso.gridsquare.clone().unwrap_or_default();
                            if a11y::named(
                                ui.add(egui::TextEdit::singleline(&mut value).desired_width(80.0)),
                                tr(key::QSO_LOCATOR, lang),
                            )
                            .changed()
                            {
                                qso.gridsquare = if value.is_empty() {
                                    None
                                } else {
                                    Some(value.to_uppercase())
                                };
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.label(tr(key::QSO_QTH, lang));
                            let mut value = qso.qth.clone().unwrap_or_default();
                            if a11y::named(
                                ui.add(egui::TextEdit::singleline(&mut value).desired_width(140.0)),
                                tr(key::QSO_QTH, lang),
                            )
                            .changed()
                            {
                                qso.qth = if value.is_empty() { None } else { Some(value) };
                            }
                            ui.label("PGA:");
                            let mut value = qso.pga_ref.clone().unwrap_or_default();
                            if a11y::named(
                                ui.add(egui::TextEdit::singleline(&mut value).desired_width(70.0)),
                                "PGA",
                            )
                            .changed()
                            {
                                qso.pga_ref = if value.is_empty() {
                                    None
                                } else {
                                    Some(value.to_uppercase())
                                };
                            }
                        });
                        ui.horizontal(|ui| {
                            let label = ui.label(tr(key::QSO_IOTA, lang));
                            let mut value = qso.iota.clone().unwrap_or_default();
                            let field = egui::TextEdit::singleline(&mut value).desired_width(80.0);
                            if a11y::labelled(ui.add(field), &label).changed() {
                                qso.iota = (!value.is_empty()).then(|| value.to_uppercase());
                            }
                        });
                        crate::gui::reference_fields::render_qso_references(ui, qso, lang);
                        crate::gui::programme_fields::render_qso(ui, qso, &visible, lang);
                        ui.horizontal(|ui| {
                            ui.label(tr(key::QSO_COMMENT, lang));
                            let mut value = qso.comment.clone().unwrap_or_default();
                            if a11y::named(
                                ui.add(
                                    egui::TextEdit::singleline(&mut value)
                                        .desired_width(ui.available_width()),
                                ),
                                tr(key::QSO_COMMENT, lang),
                            )
                            .changed()
                            {
                                qso.comment = if value.is_empty() { None } else { Some(value) };
                            }
                        });
                    });
                    ui.add_space(6.0);
                    ui.group(|ui| {
                        section_header(ui, &palette, tr(key::QSO_QSL_STATUS_HEADING, lang));
                        ui.horizontal(|ui| {
                            ui.label(tr(key::QSO_PAPER_SENT, lang));
                            a11y::named_with(
                                ui.add(
                                    egui::TextEdit::singleline(&mut qso.qsl_sent)
                                        .desired_width(30.0),
                                ),
                                || tr(key::QSO_PAPER_SENT, lang).to_string(),
                            );
                            ui.label(tr(key::QSO_RECEIVED, lang));
                            a11y::named_with(
                                ui.add(
                                    egui::TextEdit::singleline(&mut qso.qsl_rcvd)
                                        .desired_width(30.0),
                                ),
                                || {
                                    format!(
                                        "{} {}",
                                        tr(key::STATS_PAPER_QSL_LABEL, lang),
                                        tr(key::QSO_RECEIVED, lang)
                                    )
                                },
                            );
                        });
                        ui.horizontal(|ui| {
                            ui.label(tr(key::QSO_LOTW_SENT, lang));
                            a11y::named_with(
                                ui.add(
                                    egui::TextEdit::singleline(&mut qso.lotw_qsl_sent)
                                        .desired_width(30.0),
                                ),
                                || tr(key::QSO_LOTW_SENT, lang).to_string(),
                            );
                            ui.label(tr(key::QSO_RECEIVED, lang));
                            a11y::named_with(
                                ui.add(
                                    egui::TextEdit::singleline(&mut qso.lotw_qsl_rcvd)
                                        .desired_width(30.0),
                                ),
                                || format!("LoTW {}", tr(key::QSO_RECEIVED, lang)),
                            );
                        });
                        ui.horizontal(|ui| {
                            ui.label(tr(key::QSO_EQSL_SENT, lang));
                            a11y::named_with(
                                ui.add(
                                    egui::TextEdit::singleline(&mut qso.eqsl_qsl_sent)
                                        .desired_width(30.0),
                                ),
                                || tr(key::QSO_EQSL_SENT, lang).to_string(),
                            );
                            ui.label(tr(key::QSO_RECEIVED, lang));
                            a11y::named_with(
                                ui.add(
                                    egui::TextEdit::singleline(&mut qso.eqsl_qsl_rcvd)
                                        .desired_width(30.0),
                                ),
                                || format!("eQSL {}", tr(key::QSO_RECEIVED, lang)),
                            );
                        });
                    });
                    for line in crate::gui::services_view::service_lines(qso, lang) {
                        ui.label(line);
                    }
                    ui.add_space(6.0);
                    ui.group(|ui| {
                        section_header(ui, &palette, tr(key::QSO_EXTRA_FIELDS, lang));
                        render_extra_fields(ui, &mut qso.extra_fields, lang);
                        crate::gui::programme_fields::render_add_field(ui, qso, texts, lang);
                    });
                });
                window_footer::show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let save_btn =
                            ui.add(primary_button(&palette, tr(key::BTN_SAVE_ITEM, lang)));
                        if save_btn.clicked() {
                            should_save = true;
                        }
                        if ui
                            .add(secondary_button(&palette, tr(key::BTN_CANCEL, lang)))
                            .clicked()
                        {
                            should_cancel = true;
                        }
                        if ui.button(tr(key::HISTORY_ONLY_THIS, lang)).clicked()
                            && let Some(id) = qso.id
                        {
                            history = Some((id, qso.callsign.clone()));
                        }
                    });
                });
            });
    }

    if let Some(qso) = history {
        app.log_view.history.window.open(Some(qso));
    }
    if !is_open || should_cancel {
        app.log_view.close_editor();
    } else if should_save || entered {
        app.save_edited_qso();
    }
}

pub fn render_column_settings(app: &mut SpLogApp, ctx: &egui::Context) {
    let mut is_open = app.gui.windows.show_column_settings;
    if !is_open {
        return;
    }
    let lang = app.gui.appearance.language;

    let mut save = false;
    let mut reset = false;
    let mut save_preset = false;
    let mut load_preset: Option<usize> = None;
    let mut delete_preset: Option<usize> = None;

    egui::Window::new(format!("⚙ {}", tr(key::COLUMNS_TITLE, lang)))
        .open(&mut is_open)
        .collapsible(false)
        .resizable(false)
        .show(ctx, |ui| {
            ui.label(tr(key::COLUMNS_SUBTITLE, lang));
            ui.separator();

            egui::ScrollArea::vertical()
                .max_height(300.0)
                .show(ui, |ui| {
                    let mut move_up = None;
                    let mut move_down = None;

                    for (i, col) in app.config.logbook_columns.iter_mut().enumerate() {
                        let display_lbl = col_display_name(&col.id, &col.label, lang);
                        ui.horizontal(|ui| {
                            if a11y::named_with(ui.button("⬆"), || {
                                format!("{}: {}", tr(key::A11Y_COLUMN_MOVE_UP, lang), display_lbl)
                            })
                            .clicked()
                            {
                                move_up = Some(i);
                            }
                            if a11y::named_with(ui.button("⬇"), || {
                                format!("{}: {}", tr(key::A11Y_COLUMN_MOVE_DOWN, lang), display_lbl)
                            })
                            .clicked()
                            {
                                move_down = Some(i);
                            }
                            ui.checkbox(&mut col.visible, display_lbl);
                        });
                    }

                    if let Some(i) = move_up
                        && i > 0
                    {
                        app.config.logbook_columns.swap(i, i - 1);
                    }
                    if let Some(i) = move_down
                        && i + 1 < app.config.logbook_columns.len()
                    {
                        app.config.logbook_columns.swap(i, i + 1);
                    }
                });

            ui.separator();
            ui.label(egui::RichText::new(tr(key::LOG_COLUMN_PRESETS, lang)).strong());
            ui.horizontal(|ui| {
                a11y::named(
                    ui.text_edit_singleline(&mut app.gui.windows.column_preset_name),
                    tr(key::A11Y_PRESET_NAME, lang),
                );
                if ui.button(tr(key::LOG_SAVE_PRESET_BTN, lang)).clicked() {
                    save_preset = true;
                }
            });
            for (i, preset) in app.config.logbook_column_presets.iter().enumerate() {
                ui.horizontal(|ui| {
                    if a11y::named_with(ui.button("↩"), || {
                        format!("{}: {}", tr(key::LOG_LOAD_PRESET, lang), preset.name)
                    })
                    .on_hover_text(tr(key::LOG_LOAD_PRESET, lang))
                    .clicked()
                    {
                        load_preset = Some(i);
                    }
                    ui.label(&preset.name);
                    if a11y::named_with(ui.small_button("🗑"), || {
                        format!("{}: {}", tr(key::LOG_DELETE_PRESET, lang), preset.name)
                    })
                    .on_hover_text(tr(key::LOG_DELETE_PRESET, lang))
                    .clicked()
                    {
                        delete_preset = Some(i);
                    }
                });
            }

            ui.separator();
            ui.horizontal(|ui| {
                if ui.button(tr(key::BTN_SAVE_ITEM, lang)).clicked() {
                    save = true;
                }
                if ui.button(tr(key::BTN_CLOSE, lang)).clicked() {
                    app.gui.windows.show_column_settings = false;
                }
                if ui.button(tr(key::TOOLBAR_RESTORE_DEFAULTS, lang)).clicked() {
                    reset = true;
                }
            });
        });

    if reset {
        app.config.logbook_columns = crate::core::station::default_logbook_columns();
        app.save_station_config();
    } else if save || !is_open {
        app.gui.windows.show_column_settings = false;
        app.save_station_config();
    }

    if save_preset {
        let name = app.gui.windows.column_preset_name.trim().to_string();
        if !name.is_empty() {
            let preset = crate::core::station::ColumnPreset {
                name: name.clone(),
                columns: app.config.logbook_columns.clone(),
            };
            app.config.logbook_column_presets.retain(|p| p.name != name);
            app.config.logbook_column_presets.push(preset);
            app.gui.windows.column_preset_name.clear();
            app.save_station_config();
        }
    }

    if let Some(i) = load_preset
        && let Some(preset) = app.config.logbook_column_presets.get(i)
    {
        app.config.logbook_columns = preset.columns.clone();
        app.save_station_config();
    }

    if let Some(i) = delete_preset
        && let Some(preset) = app.config.logbook_column_presets.get(i)
    {
        let name = preset.name.clone();
        app.ask_removal(Removal::ColumnPreset(name.clone()), name);
    }
}
