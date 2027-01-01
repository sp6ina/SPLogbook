// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! „Na żywo” i „Czas ręczny” formularza QSO (`v1.6.0` `2C`). W trybie ręcznym data, czas
//! i częstotliwość pochodzą tylko z pól, radio nie zmienia wpisu, a czynności na żywo najpierw
//! pytają o powrót. Skutki zapisu wyznacza [`QsoOrigin::PaperLog`], nie to okno.
//!
//! [`QsoOrigin::PaperLog`]: crate::core::ingest::QsoOrigin::PaperLog

use crate::core::bandplan::get_band_by_freq;
use crate::core::i18n::{Key, Language, Msg, key, tr};
use crate::core::log_cells;
use crate::core::manual_time::QsoMoment;
use crate::core::qso::QsoRecord;
use crate::gui::a11y;
use crate::gui::app::SpLogApp;
use crate::gui::log_grid::select_all;
use crate::gui::state::ToastSeverity;
use crate::gui::state::manual_time::{
    IDLE_SECS, LiveAction, LiveContext, ManualEntry, TwinKey, twin_of,
};
use crate::gui::theme::{SPACE_SM, ThemeExt};
use eframe::egui;

/// Stały region `live` ze stanem trybu.
pub(crate) const STATUS_ID: &str = "qso_entry_manual_time_status";
pub(crate) const DATE_ID: &str = "qso_entry_date";
pub(crate) const TIME_ID: &str = "qso_entry_time";
pub(crate) const END_ID: &str = "qso_entry_time_off";
pub(crate) const FREQ_ID: &str = "qso_entry_freq";
const LOCATOR_ID: &str = "qso_entry_my_locator";
const ANTENNA_ID: &str = "qso_entry_my_antenna";
/// Pola trybu czasu ręcznego, w których działają skróty formularza.
pub(crate) const FIELD_IDS: [&str; 6] = [DATE_ID, TIME_ID, END_ID, FREQ_ID, LOCATOR_ID, ANTENNA_ID];
const QUESTION_ID: &str = "manual_time_question";

/// Dane zaległego QSO gotowe do zapisu.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ManualStamp {
    pub start: QsoMoment,
    pub end: Option<QsoMoment>,
}

/// Powód odmowy zapisu zaległego QSO; `part` nazywa pole, gdy powód sam go nie wskazuje.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ManualIssue {
    part: Option<Key>,
    reason: Key,
}

impl ManualIssue {
    const fn new(reason: Key) -> Self {
        Self { part: None, reason }
    }

    pub(crate) fn text(self, lang: Language) -> String {
        let reason = tr(self.reason, lang);
        self.part.map_or_else(
            || reason.to_string(),
            |part| format!("{}: {reason}", tr(part, lang)),
        )
    }
}

fn when(moment: QsoMoment) -> String {
    format!("{} {}", moment.date_text(), moment.time_text())
}

/// Częstotliwość w MHz bez zbędnych zer.
fn mhz_text(hz: u64) -> String {
    let text = format!("{:.6}", hz as f64 / 1_000_000.0);
    let text = text.trim_end_matches('0');
    text.trim_end_matches('.').to_string()
}

fn hz_of(mhz: f64) -> u64 {
    (mhz * 1_000_000.0).round() as u64
}

impl SpLogApp {
    pub(crate) fn toggle_manual_time(&mut self) {
        if self.entry.manual.is_some() {
            self.leave_manual_time();
        } else {
            self.enter_manual_time();
        }
    }

    /// Włącza wpisywanie zaległych QSO od chwili ostatniego takiego QSO tej sesji programu.
    pub(crate) fn enter_manual_time(&mut self) {
        if self.entry.manual.is_some() {
            return;
        }
        let now = self.feeds.clock.now().unix;
        let entry = &mut self.entry;
        let last = entry.lookup.last_manual.or(entry.lookup.last_typed);
        let Some(start) = last.or_else(|| QsoMoment::from_unix(now)) else {
            return;
        };
        let live = LiveContext {
            band: entry.band.clone(),
            mode: entry.mode.clone(),
            my_refs: entry.my_refs.clone(),
        };
        let locator = &self.config.station.gridsquare;
        let mut manual = ManualEntry::new(start, locator, live, now);
        manual.previous = entry.lookup.last_manual;
        entry.manual = Some(Box::new(manual));
        self.views.panel_qso.visible = true;
        // Pytania FLDigi dotyczą bieżącej łączności.
        self.digital.fldigi.fetch = None;
        let text = tr(key::MANUAL_TIME_HINT, self.lang());
        self.gui.chrome.status_message = Some(text.to_string());
    }

    /// Wraca na żywo: pasmo, emisja i własne referencje są takie, jakie mają być teraz.
    pub(crate) fn leave_manual_time(&mut self) {
        let Some(manual) = self.entry.manual.take() else {
            return;
        };
        self.entry.band = manual.live.band;
        self.entry.mode = manual.live.mode;
        self.entry.my_refs = manual.live.my_refs;
        self.entry.focus_callsign_requested = true;
        let text = tr(key::MANUAL_TIME_LIVE_AGAIN, self.lang());
        self.gui.chrome.status_message = Some(text.to_string());
    }

    /// `true`: trwa tryb ręczny, więc czynność na żywo czeka na odpowiedź operatora.
    pub(crate) fn asks_to_go_live(&mut self, action: LiveAction) -> bool {
        if self.entry.manual.is_none() {
            return false;
        }
        self.gui.dialogs.live_question = Some(action);
        true
    }

    /// Zgoda na powrót: zaległy wpis znika z formularza, potem czynność rusza od nowa.
    pub(crate) fn go_live_and_continue(&mut self) {
        let Some(action) = self.gui.dialogs.live_question.take() else {
            return;
        };
        self.clear_qso_form();
        self.leave_manual_time();
        match action {
            LiveAction::Spot(spot) => self.tune_to_cluster_spot(&spot),
            LiveAction::Fldigi => self.fetch_from_fldigi(),
            LiveAction::Again => {}
        }
    }

    /// Okno spotu ze znakiem z formularza. Zaległego QSO nie wolno ogłosić jako bieżącego, więc
    /// w trybie ręcznym znak jest pusty.
    pub(crate) fn open_send_spot(&mut self) {
        let khz = self.cat.rig_state.frequency_hz as f64 / 1000.0;
        let call = if self.entry.manual.is_some() {
            ""
        } else {
            self.entry.callsign.as_str()
        };
        self.gui.dialogs.send_spot_dialog.open_with(call, khz);
    }

    /// Odmowa zapisu zaległego QSO; wpis zostaje w formularzu.
    pub(crate) fn refuse_manual_qso(&mut self, issue: ManualIssue) {
        let text = Msg::new(key::MSG_QSO_NOT_SAVED)
            .arg("reason", issue.text(self.lang()))
            .text(self.lang());
        self.gui
            .chrome
            .push_status_toast(ToastSeverity::Error, text);
    }

    /// Zapamiętuje chwilę zapisanego QSO: od niej zaczyna się następny zaległy wpis.
    pub(crate) fn remember_saved_moment(&mut self, stamp: Option<ManualStamp>, qso: &QsoRecord) {
        let now = self.feeds.clock.now().unix;
        let entry = &mut self.entry;
        if let (Some(stamp), Some(manual)) = (stamp, &mut entry.manual) {
            entry.lookup.last_manual = Some(stamp.start);
            manual.saved(stamp.start, now);
        } else {
            entry.lookup.last_typed = QsoMoment::from_adif(&qso.qso_date, &qso.time_on);
        }
    }

    /// Chwila i koniec zaległego QSO; `None` na żywo.
    pub(crate) fn manual_stamp(&self) -> Option<Result<ManualStamp, ManualIssue>> {
        let manual = self.entry.manual.as_ref()?;
        let now = self.feeds.clock.now().unix;
        let stamp = || {
            let start = manual
                .moment(now)
                .map_err(|issue| ManualIssue::new(issue.text()))?;
            let end = manual.end_moment(start, now).map_err(|issue| ManualIssue {
                part: Some(key::MANUAL_TIME_END),
                reason: issue.text(),
            })?;
            if log_cells::frequency(&manual.freq).is_err() {
                return Err(ManualIssue::new(key::MANUAL_TIME_BAD_FREQUENCY));
            }
            Ok(ManualStamp { start, end })
        };
        Some(stamp())
    }

    /// Pola zaległego QSO, które na żywo wypełnia radio i konfiguracja stacji.
    pub(crate) fn fill_manual_station(manual: &ManualEntry, qso: &mut QsoRecord) {
        let text = |value: &str| (!value.trim().is_empty()).then(|| value.trim().to_string());
        qso.freq = log_cells::frequency(&manual.freq).ok().flatten();
        qso.my_antenna = text(&manual.antenna);
        qso.my_gridsquare = text(&manual.locator);
    }

    /// Czy zaległe QSO należy do trwającej sesji zawodów. `Err`: operator tego chce, ale czas
    /// jest poza sesją.
    pub(crate) fn manual_contest(&self, qso: &QsoRecord) -> Result<bool, ManualIssue> {
        let wanted = self.entry.manual.as_ref().is_some_and(|m| m.to_contest);
        let Some(session) = self.active_contest_session().filter(|_| wanted) else {
            return Ok(false);
        };
        let mut tagged = qso.clone();
        session.tag(&mut tagged, self.next_serial(&qso.band));
        if session.contains(&tagged) {
            Ok(true)
        } else {
            Err(ManualIssue::new(key::MANUAL_TIME_CONTEST_OUTSIDE))
        }
    }

    /// Częstotliwość, która nie leży w wybranym paśmie, należała do poprzedniego wpisu.
    pub(crate) fn drop_frequency_of_other_band(&mut self) {
        let entry = &mut self.entry;
        let Some(manual) = &mut entry.manual else {
            return;
        };
        let mhz = log_cells::frequency(&manual.freq).ok().flatten();
        let band = mhz.and_then(|mhz| get_band_by_freq(hz_of(mhz)));
        if band.is_some_and(|band| band.name != entry.band) {
            manual.freq.clear();
        }
    }

    /// Pasmo i częstotliwość z polecenia w polu znaku; radio zostaje, jakie było.
    pub(crate) fn set_manual_tuning(&mut self, band: &str, hz: Option<u64>) {
        self.entry.band = band.to_string();
        if let (Some(manual), Some(hz)) = (&mut self.entry.manual, hz) {
            manual.freq = mhz_text(hz);
        }
        self.drop_frequency_of_other_band();
    }

    /// Szuka w dzienniku tego samego QSO; liczy tylko po zmianie wpisu.
    fn refresh_twin(&mut self, moment: Option<QsoMoment>) {
        let entry = &self.entry;
        let Some(manual) = &entry.manual else {
            return;
        };
        let key = moment.map(|moment| TwinKey {
            call: entry.callsign.clone(),
            band: entry.band.clone(),
            mode: entry.mode.clone(),
            unix: moment.unix(),
            qsos: entry.past_qsos_for_active_call.len(),
            qsos_version: self.log.entry_version,
        });
        if manual.twin_key == key {
            return;
        }
        let past = entry.past_qsos_for_active_call.iter();
        let twin =
            moment.and_then(|moment| twin_of(past.filter(|qso| entry.is_same_slot(qso)), moment));
        if let Some(manual) = &mut self.entry.manual {
            manual.twin_key = key;
            manual.twin = twin;
        }
    }

    /// Jedno przypomnienie po 15 minutach bez wpisu. Zwraca sekundy do następnej kontroli.
    pub(crate) fn remind_about_manual_time(&mut self, now: i64) -> Option<u64> {
        let lang = self.lang();
        let manual = self.entry.manual.as_mut()?;
        if manual.reminded {
            return None;
        }
        let left = manual.active_at + IDLE_SECS - now;
        if left > 0 {
            return Some(left.unsigned_abs());
        }
        manual.reminded = true;
        let text = Msg::new(key::MANUAL_TIME_REMINDER)
            .arg("when", when(manual.base))
            .text(lang);
        self.gui
            .chrome
            .push_status_toast(ToastSeverity::Warning, text);
        None
    }

    /// Treść paska: chwila następnego QSO albo prośba o poprawkę.
    fn manual_bar_text(&self) -> Option<String> {
        let manual = self.entry.manual.as_ref()?;
        let lang = self.lang();
        Some(match manual.moment(self.feeds.clock.now().unix) {
            Ok(moment) => Msg::new(key::MANUAL_TIME_BAR)
                .arg("when", when(moment))
                .text(lang),
            Err(_) => tr(key::MANUAL_TIME_BAR_BAD, lang).to_string(),
        })
    }
}

/// Przełącznik trybu, a na żywo także bieżący czas.
pub(crate) fn render_switch(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let lang = app.lang();
    let manual = app.entry.manual.is_some();
    let mut toggle = false;
    ui.horizontal(|ui| {
        for (name, icon, chosen) in [
            (key::MANUAL_TIME_LIVE, "⏺", !manual),
            (key::MANUAL_TIME_MANUAL, "🕒", manual),
        ] {
            let text = format!("{icon} {}", tr(name, lang));
            // Poza ścieżką `Tab`: klawisz jest w rejestrze skrótów, a polecenie w palecie.
            let button = egui::Button::selectable(chosen, text).sense(egui::Sense::CLICK);
            let response = a11y::named(ui.add(button), tr(name, lang));
            if response
                .on_hover_text(tr(key::MANUAL_TIME_HINT, lang))
                .clicked()
                && !chosen
            {
                toggle = true;
            }
        }
        let now = app.feeds.clock.now().unix;
        if !manual && let Some(moment) = QsoMoment::from_unix(now) {
            let muted = ui.palette().text_muted;
            ui.label(egui::RichText::new(format!("{} UTC", moment.time_text())).color(muted));
            let left = (60 - now.rem_euclid(60)).unsigned_abs();
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs(left));
        }
    });
    if toggle {
        app.toggle_manual_time();
    }
}

/// Minuty przesunięcia ze strzałek góra i dół w polu z fokusem.
fn arrow_minutes(ui: &egui::Ui) -> i64 {
    ui.input_mut(|input| {
        let mut minutes = 0;
        input.events.retain(|event| {
            let egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } = event
            else {
                return true;
            };
            let sign = match key {
                egui::Key::ArrowUp => 1,
                egui::Key::ArrowDown => -1,
                _ => return true,
            };
            minutes += sign
                * if modifiers.alt {
                    24 * 60
                } else if modifiers.command || modifiers.ctrl {
                    60
                } else if modifiers.shift {
                    10
                } else {
                    1
                };
            false
        });
        minutes
    })
}

/// Pole z etykietą nad nim, jak w reszcie formularza.
fn field(
    ui: &mut egui::Ui,
    id: &str,
    (name, hint): (Key, Key),
    value: &mut String,
    lang: Language,
) -> egui::Response {
    let label = ui.label(tr(name, lang));
    let length = value.chars().count();
    let edit = egui::TextEdit::singleline(value)
        .id(egui::Id::new(id))
        .desired_width(f32::INFINITY);
    let response = a11y::labelled(ui.add(edit), &label);
    // Jak w komórce dziennika: wpisanie nowej wartości zastępuje starą. `gained_focus` nie widzi
    // fokusu nadanego przez program, więc wejście do pola jest pamiętane osobno.
    let entered = response.id.with("entered");
    let focused = response.has_focus();
    let was_focused = ui.data(|d| d.get_temp(entered)).unwrap_or(false);
    if focused != was_focused {
        ui.data_mut(|d| d.insert_temp(entered, focused));
        if focused {
            select_all(ui.ctx(), response.id, length);
        }
    }
    response.on_hover_text(tr(hint, lang))
}

/// Data, czas i koniec zaległego QSO z podglądem wyniku. Odpowiedzi pól trafiają do `fields`.
pub(crate) fn render_moment(
    app: &mut SpLogApp,
    ui: &mut egui::Ui,
    fields: &mut Vec<egui::Response>,
) {
    let lang = app.lang();
    let now = app.feeds.clock.now().unix;
    let no_call = app.entry.callsign.trim().is_empty();
    let Some(manual) = &mut app.entry.manual else {
        return;
    };
    let focus_date = std::mem::take(&mut manual.focus_date);
    let ids = [DATE_ID, TIME_ID].map(egui::Id::new);
    let focused = |ui: &egui::Ui, id: egui::Id| ui.memory(|m| m.has_focus(id));
    if focused(ui, ids[0]) || focused(ui, ids[1]) {
        let minutes = arrow_minutes(ui);
        if minutes != 0 {
            manual.step(minutes);
            manual.touch(now);
        }
    }
    let mut to_callsign = false;
    ui.columns(2, |cols| {
        let names = [
            (DATE_ID, key::MANUAL_TIME_DATE, key::MANUAL_TIME_DATE_HINT),
            (TIME_ID, key::MANUAL_TIME_TIME, key::MANUAL_TIME_TIME_HINT),
        ];
        for (col, (id, name, hint)) in cols.iter_mut().zip(names) {
            let value = if id == DATE_ID {
                &mut manual.date
            } else {
                &mut manual.time
            };
            let response = field(col, id, (name, hint), value, lang);
            // `+` działa od razu: jeden klawisz na pytanie o następny dzień.
            let plus = response.changed() && value.ends_with('+');
            if response.changed() {
                manual.touch(now);
            }
            if plus || response.lost_focus() {
                manual.commit();
            }
            if focus_date && id == DATE_ID {
                response.request_focus();
            }
            // `Enter` w czasie bez znaku przechodzi do znaku, a ze znakiem zapisuje QSO.
            let enter = col.input(|i| i.key_pressed(egui::Key::Enter));
            if no_call && enter && response.lost_focus() {
                to_callsign = true;
            } else {
                fields.push(response);
            }
        }
    });
    let read = manual.moment(now);
    let question = read
        .ok()
        .and_then(|moment| manual.asks_next_day(moment))
        .map(|previous| {
            Msg::new(key::MANUAL_TIME_NEXT_DAY_HINT)
                .arg("time", previous.time_text())
                .text(lang)
        });
    if to_callsign {
        app.entry.focus_callsign_requested = true;
        ui.ctx().request_repaint();
    }
    app.refresh_twin(read.ok());
    render_notes(app, ui, question.as_deref());

    let typing = ids.iter().any(|id| focused(ui, *id));
    let mut spoken: Vec<String> = question.into_iter().collect();
    if !typing {
        let twin = app.entry.manual.as_ref().and_then(|m| m.twin.as_ref());
        let twin = twin.map(|when| Msg::new(key::MANUAL_TIME_TWIN).arg("when", when).text(lang));
        spoken.extend(app.manual_bar_text());
        spoken.extend(twin);
    }
    a11y::status_region(
        ui.ctx(),
        egui::Id::new(STATUS_ID),
        egui::accesskit::Live::Polite,
        &spoken.join(". "),
    );
}

/// Dwie linie zajęte zawsze, więc uwaga nie przesuwa pól: wynik zapisu z pytaniem o następny
/// dzień i QSO, które już jest w dzienniku.
fn render_notes(app: &mut SpLogApp, ui: &mut egui::Ui, question: Option<&str>) {
    let lang = app.lang();
    let palette = ui.palette();
    let stamp = app.manual_stamp();
    let mut next_day = false;
    let height = ui.spacing().interact_size.y;
    ui.horizontal(|ui| {
        ui.set_min_height(height);
        match &stamp {
            Some(Ok(stamp)) => {
                let end = stamp.end.map_or(String::new(), |end| {
                    let same_day = end.at.date() == stamp.start.at.date();
                    let end = if same_day { end.time_text() } else { when(end) };
                    format!(" – {end}")
                });
                let text = format!("= {}{end}", when(stamp.start));
                ui.label(egui::RichText::new(format!("{text} UTC")).small());
            }
            Some(Err(reason)) => {
                let text = egui::RichText::new(format!("⚠ {}", reason.text(lang))).small();
                ui.label(text.color(palette.danger));
            }
            None => {}
        }
        if let Some(question) = question {
            let text = egui::RichText::new(tr(key::MANUAL_TIME_NEXT_DAY, lang)).small();
            let button = egui::Button::new(text).sense(egui::Sense::CLICK);
            let response = a11y::named(ui.add(button), question);
            next_day = response.on_hover_text(question).clicked();
        }
    });
    let twin = app.entry.manual.as_ref().and_then(|m| m.twin.as_ref());
    let twin = twin.map_or(String::new(), |when| {
        let text = Msg::new(key::MANUAL_TIME_TWIN).arg("when", when).text(lang);
        format!("⚠ {text}")
    });
    ui.label(egui::RichText::new(twin).small().color(palette.warning));
    if next_day && let Some(manual) = &mut app.entry.manual {
        manual.step(24 * 60);
    }
}

/// Częstotliwość zaległego QSO; pasmo idzie za nią.
pub(crate) fn render_frequency(app: &mut SpLogApp, ui: &mut egui::Ui) -> Option<egui::Response> {
    let lang = app.lang();
    let entry = &mut app.entry;
    let manual = entry.manual.as_mut()?;
    let names = (key::MANUAL_TIME_FREQUENCY, key::MANUAL_TIME_FREQUENCY_HINT);
    let response = field(ui, FREQ_ID, names, &mut manual.freq, lang);
    if response.changed()
        && let Ok(Some(mhz)) = log_cells::frequency(&manual.freq)
        && let Some(band) = get_band_by_freq(hz_of(mhz))
    {
        entry.band = band.name.to_string();
    }
    Some(response)
}

/// Koniec QSO, własny lokator i antena tej serii oraz zgoda na dopisanie do zawodów.
pub(crate) fn render_station(
    app: &mut SpLogApp,
    ui: &mut egui::Ui,
    fields: &mut Vec<egui::Response>,
) {
    let lang = app.lang();
    let now = app.feeds.clock.now().unix;
    let in_session = app.active_contest_session().is_some();
    let Some(manual) = &mut app.entry.manual else {
        return;
    };
    ui.columns(3, |cols| {
        let end = (key::MANUAL_TIME_END, key::MANUAL_TIME_END_HINT);
        let response = field(&mut cols[0], END_ID, end, &mut manual.end, lang);
        if response.changed() {
            manual.touch(now);
        }
        if response.lost_focus() {
            manual.commit();
        }
        fields.push(response);
        let locator = (key::MANUAL_TIME_LOCATOR, key::MANUAL_TIME_SERIES_HINT);
        let id = LOCATOR_ID;
        let response = field(&mut cols[1], id, locator, &mut manual.locator, lang);
        if response.changed() {
            manual.locator = manual.locator.to_uppercase();
        }
        fields.push(response);
        let antenna = (key::MANUAL_TIME_ANTENNA, key::MANUAL_TIME_ANTENNA_HINT);
        let id = ANTENNA_ID;
        fields.push(field(&mut cols[2], id, antenna, &mut manual.antenna, lang));
    });
    if in_session {
        ui.checkbox(&mut manual.to_contest, tr(key::MANUAL_TIME_CONTEST, lang));
    }
}

/// Pola zaległego QSO i pasek w obu odmianach Mini HUD.
pub(crate) fn render_hud(app: &mut SpLogApp, ui: &mut egui::Ui, fields: &mut Vec<egui::Response>) {
    if app.entry.manual.is_none() {
        return;
    }
    render_moment(app, ui, fields);
    fields.extend(render_frequency(app, ui));
    render_bar(app, ui);
}

/// Stały pasek przy zapisie: czego dotyczy następne QSO i powrót na żywo.
pub(crate) fn render_bar(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let Some(text) = app.manual_bar_text() else {
        return;
    };
    let lang = app.lang();
    let palette = ui.palette();
    let mut back = false;
    egui::Frame::new()
        .stroke(egui::Stroke::new(1.0, palette.warning))
        .corner_radius(4.0)
        .inner_margin(4.0)
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                let text = egui::RichText::new(format!("🕒 {text}")).strong();
                ui.label(text.color(palette.warning));
                let name = tr(key::MANUAL_TIME_BACK, lang);
                back = ui.button(format!("⏺ {name}")).clicked();
            });
        });
    ui.add_space(SPACE_SM);
    if back {
        app.leave_manual_time();
    }
}

/// Pytanie o powrót na żywo przed spotem, odpowiedzią w WSJT-X albo pobraniem z FLDigi.
pub(crate) fn render_live_question(app: &mut SpLogApp, ctx: &egui::Context) {
    let Some(action) = &app.gui.dialogs.live_question else {
        return;
    };
    let again = matches!(action, LiveAction::Again);
    let lang = app.lang();
    let title = tr(key::MANUAL_TIME_QUESTION_TITLE, lang);
    let mut open = true;
    let mut answer = None;
    egui::Window::new(title)
        .id(egui::Id::new(QUESTION_ID))
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .order(egui::Order::Foreground)
        .default_width(420.0)
        .show(ctx, |ui| {
            ui.label(tr(key::MANUAL_TIME_QUESTION, lang));
            if again {
                ui.label(tr(key::MANUAL_TIME_QUESTION_AGAIN, lang));
            }
            ui.add_space(SPACE_SM);
            ui.horizontal_wrapped(|ui| {
                if ui.button(tr(key::MANUAL_TIME_BACK, lang)).clicked() {
                    answer = Some(true);
                }
                if ui.button(tr(key::MANUAL_TIME_STAY, lang)).clicked() {
                    answer = Some(false);
                }
            });
        });
    a11y::name_window_title_bar(ctx, egui::Id::new(QUESTION_ID), title);
    match answer {
        Some(true) => app.go_live_and_continue(),
        Some(false) => app.gui.dialogs.live_question = None,
        None if !open => app.gui.dialogs.live_question = None,
        None => {}
    }
}
