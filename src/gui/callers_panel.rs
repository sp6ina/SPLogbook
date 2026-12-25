// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Widok „Stacje” okna WSJT-X (`v1.6.0` #4, `4A`): jeden wiersz na stację, filtry, wybór kolumn i
//! ukrywanie stacji.

use crate::core::geo::distance_text;
use crate::core::i18n::{Key, Language, Msg, key, tr};
use crate::core::lotw_users::LotwUser;
use crate::core::spot_alert::Continent;
use crate::digital::callers::{Direction, Doing};
use crate::digital::callers_view::{CallerColumn, CallerSettings, HiddenBy};
use crate::gui::a11y;
use crate::gui::app::SpLogApp;
use crate::gui::cluster_panel::SpotCells;
use crate::gui::contest_spot_view::status_lines;
use crate::gui::solar_panel::age_text;
use crate::gui::state::callers::{CallerRow, CallersState, Place};
use crate::gui::state::spot_mark::SpotMark;
use crate::gui::theme::ThemeExt;
use eframe::egui;

/// Strzałki z wbudowanych czcionek: wcześniej na liście albo sortowanie rosnąco.
pub(crate) const EARLIER: &str = "⏶";
/// Później na liście albo sortowanie malejąco.
pub(crate) const LATER: &str = "⏷";

/// Zaczyna nowy wiersz zawijanego paska, gdy lista wyboru z podpisem nie mieści się w bieżącym:
/// `ComboBox` sam się nie zawija i wychodzi poza okno.
pub(crate) fn fit_choice(ui: &mut egui::Ui, label: &str, selected: &str) {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let width = |text: &str| {
        let (text, font) = (text.to_string(), font.clone());
        ui.fonts_mut(|fonts| fonts.layout_no_wrap(text, font, egui::Color32::PLACEHOLDER))
            .size()
            .x
    };
    let spacing = ui.spacing();
    let text = if label.is_empty() {
        0.0
    } else {
        width(label) + spacing.item_spacing.x
    };
    let icon = spacing.icon_spacing + spacing.icon_width + 2.0 * spacing.button_padding.x;
    let needed = text + (width(selected) + icon).max(spacing.combo_width);
    if ui.available_size_before_wrap().x < needed {
        ui.end_row();
    }
}

/// Komórki wiersza: przyciski i kolumny.
const CELLS: usize = CallerColumn::ALL.len() + 1;
const ACTIONS: usize = CallerColumn::ALL.len();
const EQSL_AG: &str = "eQSL AG";

/// Co operator wybrał w wierszu.
enum Action {
    /// Numer wiersza ([`CallerRow::number`]).
    Reply(u64),
    /// Znak, pasmo i emisja stacji do kolejki.
    Enqueue(String, String, String),
    HideForHour(String),
    HideForToday(String),
    Hide(String),
}

fn column_name(column: CallerColumn, lang: Language) -> &'static str {
    let name = match column {
        CallerColumn::Call => key::WSPR_COL_CALLSIGN,
        CallerColumn::Doing => key::CALLERS_COL_DOING,
        CallerColumn::Need => key::CALLERS_COL_NEED,
        CallerColumn::Why => key::CALLERS_COL_WHY,
        CallerColumn::Country => key::GEO_COUNTRY,
        CallerColumn::Grid => key::WSPR_COL_LOCATOR,
        CallerColumn::Distance => key::WSPR_COL_DISTANCE,
        CallerColumn::Azimuth => key::WSPR_COL_AZIMUTH,
        CallerColumn::Snr => return "SNR",
        CallerColumn::BestSnr => key::CALLERS_COL_BEST_SNR,
        CallerColumn::Df => return "DF",
        CallerColumn::Lotw => return "LoTW",
        CallerColumn::EqslAg => return EQSL_AG,
        CallerColumn::Contest => key::CALLERS_COL_CONTEST,
        CallerColumn::HearsMe => key::CALLERS_COL_HEARS_ME,
        CallerColumn::Band => key::QSO_BAND,
        CallerColumn::Program => key::CALLERS_COL_PROGRAM,
        CallerColumn::Since => key::CALLERS_COL_SINCE,
        CallerColumn::Age => key::HEARING_AGE,
    };
    tr(name, lang)
}

fn filter_name(by: HiddenBy, lang: Language) -> &'static str {
    let name = match by {
        HiddenBy::Operator => key::CALLERS_HIDDEN_BY_YOU,
        HiddenBy::Square => key::MAP_SQUARES,
        HiddenBy::Program => key::CALLERS_COL_PROGRAM,
        HiddenBy::Band => key::QSO_BAND,
        HiddenBy::Continent => key::GEO_CONTINENT,
        HiddenBy::OnlyCq => key::WSJTX_ONLY_CQ,
        HiddenBy::CallsMe => key::CALLERS_CALLS_ME,
        HiddenBy::MinSnr => key::CALLERS_MIN_SNR,
        HiddenBy::Lotw => key::ALERTS_LOTW_FILTER,
        HiddenBy::EqslAg => key::ALERTS_AG_FILTER,
        HiddenBy::Needed => key::CLUSTER_FILTER_STATUS_NEEDED,
    };
    tr(name, lang)
}

/// Co stacja robi, słownie.
pub(crate) fn doing_text(row: &CallerRow, lang: Language) -> String {
    match &row.doing {
        Doing::Cq { to } => {
            let cq = to
                .as_ref()
                .map_or_else(|| "CQ".to_string(), |to| format!("CQ {to}"));
            if row.info.direction == Direction::NotForMe {
                format!("{cq} ⚠ {}", tr(key::CALLERS_NOT_FOR_ME, lang))
            } else {
                cq
            }
        }
        Doing::CallsMe => format!("★ {}", tr(key::CALLERS_CALLS_ME, lang)),
        Doing::InQso { with } => Msg::new(key::CALLERS_IN_QSO).arg("call", with).text(lang),
        Doing::Finishing { with } => Msg::new(key::CALLERS_FINISHING)
            .arg("call", with)
            .text(lang),
    }
}

/// Odległość i azymut; przybliżone, gdy stacja nie podała lokatora.
pub(crate) fn place_text(app: &SpLogApp, place: Place, lang: Language) -> String {
    let distance = distance_text(place.km, &app.config.distance_unit);
    about(
        &format!("{distance}, {:.0}°", place.azimuth),
        place.exact,
        lang,
    )
}

/// Wiek z sekundami, bo okres FT8 to ćwierć minuty.
pub(crate) fn short_age(secs: i64) -> String {
    match secs.max(0) {
        secs @ 0..60 => format!("{secs} s"),
        secs => format!("{}:{:02}", secs / 60, secs % 60),
    }
}

/// Wybór jednej wartości albo „wszystkie”.
fn choice<T: Clone + PartialEq>(
    ui: &mut egui::Ui,
    label: &str,
    chosen: &mut Option<T>,
    options: impl IntoIterator<Item = (T, String)>,
    lang: Language,
) {
    let all = tr(key::HEARING_ALL, lang);
    let options: Vec<(T, String)> = options.into_iter().collect();
    let selected = options
        .iter()
        .find(|(value, _)| Some(value) == chosen.as_ref())
        .map_or(all, |(_, name)| name.as_str());
    fit_choice(ui, label, selected);
    ui.label(label);
    let combo = egui::ComboBox::from_id_salt(label)
        .selected_text(selected)
        .show_ui(ui, |ui| {
            ui.selectable_value(chosen, None, all);
            for (value, name) in &options {
                ui.selectable_value(chosen, Some(value.clone()), name);
            }
        });
    a11y::named(combo.response, label);
}

fn render_filters(
    ui: &mut egui::Ui,
    settings: &mut CallerSettings,
    state: &CallersState,
    lists: [&str; 2],
    lang: Language,
) {
    let filter = &mut settings.filter;
    ui.horizontal_wrapped(|ui| {
        for (on, by, hint) in [
            (&mut filter.only_cq, HiddenBy::OnlyCq, ""),
            (&mut filter.needed, HiddenBy::Needed, ""),
            (&mut filter.calls_me, HiddenBy::CallsMe, ""),
            (&mut filter.lotw, HiddenBy::Lotw, lists[0]),
            (&mut filter.eqsl_ag, HiddenBy::EqslAg, lists[1]),
        ] {
            let response = ui.checkbox(on, filter_name(by, lang));
            if !hint.is_empty() {
                response.on_hover_text(hint);
            }
        }
    });
    // Wybrana wartość zostaje na liście, choć żadna stacja jej teraz nie ma.
    let with = |known: &[String], chosen: &Option<String>| -> Vec<(String, String)> {
        let missing = chosen.iter().filter(|chosen| !known.contains(chosen));
        let all = known.iter().chain(missing);
        all.map(|name| (name.clone(), name.clone())).collect()
    };
    ui.horizontal_wrapped(|ui| {
        let options = with(&state.bands, &filter.band);
        choice(ui, tr(key::QSO_BAND, lang), &mut filter.band, options, lang);
        let options = with(&state.programs, &filter.program);
        let label = tr(key::CALLERS_COL_PROGRAM, lang);
        choice(ui, label, &mut filter.program, options, lang);
        let options = Continent::ALL.map(|continent| (continent, continent.code().to_string()));
        let label = tr(key::GEO_CONTINENT, lang);
        choice(ui, label, &mut filter.continent, options, lang);
        let name = tr(key::CALLERS_MIN_SNR, lang);
        let mut on = filter.min_snr.is_some();
        if ui.checkbox(&mut on, name).changed() {
            filter.min_snr = on.then_some(-15);
        }
        if let Some(least) = &mut filter.min_snr {
            let value = egui::DragValue::new(least).range(-30..=30).suffix(" dB");
            a11y::named(ui.add(value), name);
        }
    });
}

fn render_settings(ui: &mut egui::Ui, settings: &mut CallerSettings, now: i64, lang: Language) {
    let palette = ui.palette();
    ui.horizontal(|ui| {
        let name = tr(key::CALLERS_MAX_AGE, lang);
        ui.label(name);
        let value = egui::DragValue::new(&mut settings.max_age_minutes);
        a11y::named(ui.add(value.range(CallerSettings::AGE_RANGE)), name);
    });
    ui.checkbox(&mut settings.alerts, tr(key::CALLERS_ALERTS, lang));
    let hint = egui::RichText::new(tr(key::CALLERS_ALERTS_HINT, lang)).small();
    ui.colored_label(palette.text_muted, hint);

    ui.strong(tr(key::CALLERS_COLUMNS, lang));
    let all = settings.all_columns();
    for (index, choice) in all.iter().enumerate() {
        let column = choice.column;
        let name = column_name(column, lang);
        ui.horizontal(|ui| {
            for (later, sign, label, enabled) in [
                (false, EARLIER, key::CALLERS_COLUMN_EARLIER, index > 0),
                (
                    true,
                    LATER,
                    key::CALLERS_COLUMN_LATER,
                    index + 1 < all.len(),
                ),
            ] {
                let button = ui.add_enabled(enabled, egui::Button::new(sign).small());
                let label = tr(label, lang);
                let button = button.on_hover_text(label);
                if a11y::named_with(button, || format!("{label}: {name}")).clicked() {
                    settings.move_column(column, later);
                }
            }
            let mut visible = choice.visible || column == CallerColumn::Call;
            let shown = egui::Checkbox::new(&mut visible, name);
            if ui
                .add_enabled(column != CallerColumn::Call, shown)
                .changed()
            {
                settings.show_column(column, visible);
            }
        });
    }

    let hidden: Vec<_> = (settings.hidden.iter())
        .filter(|station| station.until.is_none_or(|until| now < until))
        .cloned()
        .collect();
    if hidden.is_empty() {
        return;
    }
    let title = Msg::new(key::ADVICE_HIDDEN).arg("n", hidden.len());
    ui.strong(title.text(lang));
    for station in hidden {
        ui.horizontal(|ui| {
            let until = match station.until {
                Some(until) => local_time(until),
                None => tr(key::CALLERS_HIDDEN_FOREVER, lang).to_string(),
            };
            ui.label(format!("{} · {until}", station.call));
            let show = tr(key::ADVICE_SHOW, lang);
            let button = a11y::named_with(ui.small_button(show), || {
                format!("{show}, {}", station.call)
            });
            if button.clicked() {
                settings.show(&station.call);
            }
        });
    }
    if ui.button(tr(key::ADVICE_SHOW_ALL, lang)).clicked() {
        settings.hidden.clear();
    }
}

fn local_time(at: i64) -> String {
    jiff::Timestamp::from_second(at).map_or_else(
        |_| String::new(),
        |at| {
            let local = at.to_zoned_datetime(jiff::tz::TimeZone::system());
            local.strftime("%Y-%m-%d %H:%M").to_string()
        },
    )
}

/// Koniec dzisiejszego dnia u operatora.
fn end_of_today(now: i64) -> i64 {
    let end = jiff::Timestamp::from_second(now).ok().and_then(|now| {
        let local = now.to_zoned_datetime(jiff::tz::TimeZone::system());
        local.tomorrow().ok()?.start_of_day().ok()
    });
    end.map_or(now + 24 * 3600, |end| end.timestamp().as_second())
}

/// Dlaczego stacji nie widać: ile ukrył który filtr.
pub(crate) fn hidden_lines(state: &CallersState, lang: Language) -> Vec<String> {
    let hidden = state.hidden.iter();
    hidden
        .map(|(by, count)| format!("{}: {count}", filter_name(*by, lang)))
        .collect()
}

pub(crate) fn render(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let lang = app.lang();
    let palette = ui.palette();
    let now = app.feeds.clock.now().unix;
    let before = app.config.callers.clone();

    let (lotw, _) = app.lotw_list_text();
    let (ag, _) = app.ag_list_text();
    let mut settings = std::mem::take(&mut app.config.callers);
    render_filters(
        ui,
        &mut settings,
        &app.digital.wsjtx.callers,
        [&lotw, &ag],
        lang,
    );
    for (on, missing, text) in [
        (
            settings.filter.lotw,
            app.cluster.alerts.lotw.users().is_none(),
            &lotw,
        ),
        (
            settings.filter.eqsl_ag,
            app.cluster.alerts.eqsl_ag.users().is_none(),
            &ag,
        ),
    ] {
        // Bez listy filtr niczego nie ukrywa, więc mówi dlaczego.
        if on && missing {
            ui.colored_label(palette.warning, text);
        }
    }
    if let Some((square, band)) = app.digital.wsjtx.callers.square.clone() {
        ui.horizontal(|ui| {
            let text = Msg::new(key::CALLERS_ONLY_SQUARE).arg("square", square);
            let text = text.arg("band", band).text(lang);
            ui.colored_label(palette.warning, text);
            if ui
                .small_button(tr(key::CALLERS_ALL_SQUARES, lang))
                .clicked()
            {
                app.digital.wsjtx.callers.square = None;
            }
        });
    }
    egui::CollapsingHeader::new(tr(key::CALLERS_SETTINGS, lang))
        .id_salt("callers_settings")
        .show(ui, |ui| render_settings(ui, &mut settings, now, lang));
    app.config.callers = settings;

    // Lista stoi, gdy operator ją wskazuje, trzyma przycisk albo ma otwarte menu wiersza.
    let state = &app.digital.wsjtx.callers;
    let pointed = state
        .area
        .is_some_and(|area| ui.rect_contains_pointer(area));
    let busy = ui.input(|input| input.pointer.any_down()) || egui::Popup::is_any_open(ui.ctx());
    let held = pointed || (busy && state.held);
    app.refresh_caller_view(now, held);
    render_list(app, ui, now);

    if app.config.callers != before {
        app.digital.wsjtx.callers.unsaved = true;
    }
    // Zapis po puszczeniu przycisku: przeciąganie liczby nie zapisuje pliku w każdej klatce.
    if app.digital.wsjtx.callers.unsaved && !ui.input(|input| input.pointer.any_down()) {
        app.digital.wsjtx.callers.unsaved = false;
        app.save_station_config();
    }
    // Wiek ma się zmieniać także bez nowych pakietów.
    if !app.digital.wsjtx.callers.shown.is_empty() {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs(1));
    }
}

fn render_list(app: &mut SpLogApp, ui: &mut egui::Ui, now: i64) {
    let lang = app.lang();
    let palette = ui.palette();
    let state = &app.digital.wsjtx.callers;
    // Miejsce na zdanie jest zawsze, żeby lista pod wskaźnikiem nie drgnęła.
    let waiting = if state.waiting {
        tr(key::WSJTX_LIST_HELD, lang)
    } else {
        ""
    };
    ui.label(egui::RichText::new(waiting).small().color(palette.warning));
    let hidden = hidden_lines(state, lang);
    if !hidden.is_empty() {
        let text = Msg::new(key::CALLERS_HIDDEN).arg("filters", hidden.join(", "));
        ui.label(
            egui::RichText::new(text.text(lang))
                .small()
                .color(palette.warning),
        );
    }
    if state.shown.is_empty() {
        let text = if hidden.is_empty() {
            key::CALLERS_EMPTY
        } else {
            key::CALLERS_ALL_HIDDEN
        };
        ui.colored_label(palette.text_muted, tr(text, lang));
        app.digital.wsjtx.callers.area = None;
        return;
    }

    let shown = std::mem::take(&mut app.digital.wsjtx.callers.shown);
    let columns = app.config.callers.shown_columns();
    let mut action = None;
    let mut sort = None;
    ui.spacing_mut().item_spacing.y = 4.0;
    let row_height = ui.spacing().interact_size.y;
    let drawn = egui::ScrollArea::both()
        .id_salt("callers_list")
        .auto_shrink([false, false])
        .show_rows(ui, row_height, shown.len() + 1, |ui, rows| {
            let mut cells = SpotCells::<CELLS>::load(ui, egui::Id::new("callers_widths"));
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                egui::Grid::new("callers_grid")
                    .striped(true)
                    .start_row(rows.start)
                    .spacing([8.0, 4.0])
                    .min_row_height(row_height)
                    .show(ui, |ui| {
                        if rows.start == 0 {
                            cells.show(ui, ACTIONS, |ui| ui.label(""));
                            for column in &columns {
                                let clicked = cells.show(ui, *column as usize, |ui| {
                                    header(ui, *column, &app.config.callers, lang)
                                });
                                if clicked.clicked() {
                                    sort = Some(*column);
                                }
                            }
                            cells.end_row(ui);
                        }
                        for index in rows.start.max(1)..rows.end {
                            let Some(row) = shown.get(index - 1) else {
                                continue;
                            };
                            // Identyfikator ze stacji: wciśnięcie na jednym wierszu i puszczenie
                            // na innym nie jest kliknięciem.
                            cells.show(ui, ACTIONS, |ui| {
                                let buttons = ui.push_id(row.number, |ui| buttons(ui, row, lang));
                                action = action.take().or(buttons.inner);
                                buttons.response
                            });
                            for column in &columns {
                                cells.show(ui, *column as usize, |ui| {
                                    cell(app, ui, *column, row, now)
                                });
                            }
                            cells.end_row(ui);
                        }
                    });
            });
            cells.store(ui);
        });
    let state = &mut app.digital.wsjtx.callers;
    state.shown = shown;
    state.area = Some(rows_area(&drawn));
    if let Some(column) = sort {
        app.config.callers.sort_by(column);
    }
    match action {
        Some(Action::Reply(number)) => app.reply_to_caller(number),
        Some(Action::Enqueue(call, band, mode)) => {
            app.enqueue_call(&call, &band, &mode);
        }
        Some(Action::HideForHour(call)) => app.hide_caller(&call, Some(now + 3600)),
        Some(Action::HideForToday(call)) => app.hide_caller(&call, Some(end_of_today(now))),
        Some(Action::Hide(call)) => app.hide_caller(&call, None),
        None => {}
    }
}

/// Miejsce wierszy listy: pusta przestrzeń obok nich nie zatrzymuje listy.
pub(crate) fn rows_area<R>(drawn: &egui::scroll_area::ScrollAreaOutput<R>) -> egui::Rect {
    let area = drawn.inner_rect;
    egui::Rect::from_min_size(area.min, area.size().min(drawn.content_size))
}

/// Nagłówek kolumny: kliknięcie sortuje. Kierunek pokazuje strzałka i mówi czytnik ekranu.
fn header(
    ui: &mut egui::Ui,
    column: CallerColumn,
    settings: &CallerSettings,
    lang: Language,
) -> egui::Response {
    let name = column_name(column, lang);
    let sorted = (settings.sort == column).then_some(settings.descending);
    let arrow = match sorted {
        Some(false) => EARLIER,
        Some(true) => LATER,
        None => "",
    };
    let text = egui::RichText::new(format!("{name} {arrow}").trim_end()).strong();
    let button = ui
        .add(egui::Button::new(text).frame(false))
        .on_hover_text(tr(key::CALLERS_SORT_HINT, lang));
    a11y::named_with(button, || {
        let order = match sorted {
            Some(false) => tr(key::CALLERS_SORTED_UP, lang),
            Some(true) => tr(key::CALLERS_SORTED_DOWN, lang),
            None => return name.to_string(),
        };
        format!("{name}, {order}")
    })
}

fn buttons(ui: &mut egui::Ui, row: &CallerRow, lang: Language) -> Option<Action> {
    let mut action = None;
    ui.horizontal(|ui| {
        if matches!(row.doing, Doing::Cq { .. }) && row.last_cq.is_some() {
            let name = tr(key::WSJTX_REPLY, lang);
            // CQ do kogoś innego: przycisk zostaje, ale mówi o tym wprost.
            let other = match &row.doing {
                Doing::Cq { to: Some(to) } if row.info.direction == Direction::NotForMe => {
                    let text = Msg::new(key::CALLERS_REPLY_NOT_FOR_ME).arg("to", to);
                    Some(text.text(lang))
                }
                _ => None,
            };
            let text = if other.is_some() {
                format!("⚠ {name}")
            } else {
                name.to_string()
            };
            let hint = tr(key::WSJTX_REPLY_HINT, lang);
            let hint = other
                .as_ref()
                .map_or_else(|| hint.to_string(), |other| format!("{other}\n{hint}"));
            let button = ui.small_button(text).on_hover_text(hint);
            let button = a11y::named_with(button, || match &other {
                Some(other) => format!("{name}, {}. {other}", row.call),
                None => format!("{name}, {}", row.call),
            });
            if a11y::clicked_once(&button) {
                action = Some(Action::Reply(row.number));
            }
        }
        let name = tr(key::QUEUE_ADD, lang);
        let button = ui.small_button("➕").on_hover_text(name);
        if a11y::named_with(button, || format!("{name}, {}", row.call)).clicked() {
            let (call, band, mode) = (row.call.clone(), row.band.clone(), row.mode.clone());
            action = Some(Action::Enqueue(call, band, mode));
        }
        let name = tr(key::CALLERS_HIDE, lang);
        let menu = ui.menu_button(egui::RichText::new(name).small(), |ui| {
            for (text, chosen) in [
                (key::ADVICE_HIDE, Action::HideForHour(row.call.clone())),
                (
                    key::CALLERS_HIDE_TODAY,
                    Action::HideForToday(row.call.clone()),
                ),
                (key::CALLERS_HIDE_FOREVER, Action::Hide(row.call.clone())),
            ] {
                if ui.button(tr(text, lang)).clicked() {
                    action = Some(chosen);
                    ui.close();
                }
            }
        });
        a11y::named_with(menu.response, || format!("{name}, {}", row.call));
    });
    action
}

fn cell(
    app: &SpLogApp,
    ui: &mut egui::Ui,
    column: CallerColumn,
    row: &CallerRow,
    now: i64,
) -> egui::Response {
    let lang = app.lang();
    let palette = ui.palette();
    let info = &row.info;
    let mark = info.rating.mark();
    let reasons = |app: &SpLogApp| {
        app.decode_spot(&row.last, &row.call, now)
            .map(|spot| status_lines(app, &spot, info.rating))
            .unwrap_or_default()
    };
    let unknown = |ui: &mut egui::Ui, why: String| {
        let label = ui.colored_label(palette.text_muted, "?");
        a11y::named_with(label, || why.clone()).on_hover_text(why)
    };
    match column {
        CallerColumn::Call => {
            let call = format!("{}{}", row.call, mark.suffix());
            let text = egui::RichText::new(call).strong();
            let label = ui.label(text.color(mark.color(&palette)));
            label.on_hover_text(&row.last.message)
        }
        CallerColumn::Doing => {
            let label = ui.label(doing_text(row, lang));
            label.on_hover_text(&row.last.message)
        }
        CallerColumn::Need => ui
            .colored_label(mark.color(&palette), mark.label(lang))
            .on_hover_ui(|ui| {
                for line in reasons(app) {
                    ui.label(line);
                }
            }),
        CallerColumn::Why => {
            let lines = reasons(app);
            ui.label(lines.get(1..).unwrap_or_default().join(" · "))
        }
        CallerColumn::Country => ui.label(info.country.as_deref().unwrap_or_default()),
        CallerColumn::Grid => grid_cell(app, ui, row),
        CallerColumn::Distance => ui.label(info.place.map_or_else(String::new, |place| {
            about(
                &distance_text(place.km, &app.config.distance_unit),
                place.exact,
                lang,
            )
        })),
        CallerColumn::Azimuth => ui.label(info.place.map_or_else(String::new, |place| {
            about(&format!("{:.0}°", place.azimuth), place.exact, lang)
        })),
        CallerColumn::Snr => ui.monospace(format!("{:+}", row.last.snr)),
        CallerColumn::BestSnr => ui.monospace(format!("{:+}", row.best_snr)),
        CallerColumn::Df => ui.monospace(row.last.delta_freq.to_string()),
        CallerColumn::Lotw => {
            if app.cluster.alerts.lotw.users().is_none() {
                return unknown(ui, app.lotw_list_text().0);
            }
            let label = ui.label(match info.lotw {
                Some(user @ LotwUser::Exact(_)) => user.last_upload().to_string(),
                _ => "—".to_string(),
            });
            match app.lotw_line(&row.call) {
                Some(line) => label.on_hover_text(line),
                None => label,
            }
        }
        CallerColumn::EqslAg => {
            if app.cluster.alerts.eqsl_ag.users().is_none() {
                return unknown(ui, app.ag_list_text().0);
            }
            let label = ui.label(app.ag_text(&row.call));
            match app.ag_line(&row.call) {
                Some(line) => label.on_hover_text(line),
                None => label,
            }
        }
        CallerColumn::Contest => match mark {
            SpotMark::Contest { need, .. } => {
                let text = format!("{} {}", need.symbol(), need.name(lang));
                ui.colored_label(mark.color(&palette), text)
            }
            SpotMark::Award(_) => ui.label(""),
        },
        CallerColumn::HearsMe => match info.hears_me {
            Some(heard) => {
                let snr = heard.snr_db.map(|snr| format!("{snr:+} dB, "));
                let age = age_text(now - heard.at, lang);
                ui.label(format!("✔ {}{age}", snr.unwrap_or_default()))
                    .on_hover_text(heard.source.label())
            }
            None => ui.label(""),
        },
        CallerColumn::Band => ui.label(&row.band),
        CallerColumn::Program => ui.label(&row.client),
        CallerColumn::Since => ui.label(short_age(now - row.first_at)),
        CallerColumn::Age => ui.label(short_age(now - row.last_at)),
    }
}

fn about(value: &str, exact: bool, lang: Language) -> String {
    if exact {
        value.to_string()
    } else {
        Msg::new(key::HEARING_ABOUT).arg("value", value).text(lang)
    }
}

/// Lokator, a przy nim, czy kwadrat jest nowy na tym paśmie.
fn grid_cell(app: &SpLogApp, ui: &mut egui::Ui, row: &CallerRow) -> egui::Response {
    let lang = app.lang();
    let palette = ui.palette();
    let Some(grid) = &row.grid else {
        return ui.label("");
    };
    let hint = |text: Key| Msg::new(text).arg("band", &row.band).text(lang);
    if row.info.new_square().is_some() {
        let text = format!("✚ {grid}");
        let hint = hint(key::CALLERS_NEW_SQUARE);
        let label = ui.colored_label(palette.accent, egui::RichText::new(text).strong());
        a11y::named_with(label, || format!("{grid}, {hint}")).on_hover_text(hint)
    } else if matches!(row.info.square, Some((_, None))) {
        let label = ui.label(format!("{grid} ?"));
        label.on_hover_text(hint(key::CALLERS_SQUARE_UNKNOWN))
    } else {
        ui.label(grid)
    }
}
