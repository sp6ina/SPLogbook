// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Zakładka PSK Reporter: zgoda na zgłaszanie własnych QSO, podgląd i kolejka.

use crate::cloud::psk_reporter::{
    NotReported, PSK_TEST, Report, SOFTWARE, SendStatus, TEST_RESULT_URL,
};
use crate::core::i18n::{Language, Msg, key, tr};
use crate::gui::app::SpLogApp;
use crate::gui::solar_panel::age_text;
use crate::gui::theme::ThemeExt;
use eframe::egui;

/// Tyle zgłoszeń z kolejki widać; reszta to liczba.
const SHOWN_REPORTS: usize = 10;

fn reason(why: NotReported, lang: Language) -> &'static str {
    match why {
        NotReported::Station => tr(key::PSK_SEND_NO_STATION, lang),
        NotReported::Callsign => tr(key::PSK_SEND_NOT_CALLSIGN, lang),
        NotReported::Mode => tr(key::PSK_SEND_NOT_MODE, lang),
        NotReported::Relayed => tr(key::PSK_SEND_NOT_RELAYED, lang),
        NotReported::RelayFrequency => tr(key::PSK_SEND_NOT_RELAY_FREQUENCY, lang),
        NotReported::Time => tr(key::PSK_SEND_NOT_TIME, lang),
        NotReported::Frequency => tr(key::PSK_SEND_NOT_FREQUENCY, lang),
    }
}

/// Dokładnie te dane QSO, które są w pakiecie.
fn report_text(report: &Report) -> String {
    let record = &report.record;
    let time = jiff::Timestamp::from_second(i64::from(record.at))
        .map(|at| at.strftime("%Y-%m-%d %H:%M UTC").to_string())
        .unwrap_or_default();
    let locator = record.locator.as_deref().unwrap_or("—");
    format!(
        "{}  {} Hz  {}  {time}  {locator}",
        record.callsign, record.frequency_hz, record.mode
    )
}

/// Zwraca `true`, gdy operator zmienił ustawienie.
pub(crate) fn render(app: &mut SpLogApp, ui: &mut egui::Ui) -> bool {
    let lang = app.gui.appearance.language;
    let palette = ui.palette();
    let small = |text: String| egui::RichText::new(text).small();
    ui.label(egui::RichText::new(tr(key::PSK_SEND_HEADING, lang)).strong());
    let station = app.psk_station();
    // Podgląd jest nad przełącznikiem: operator widzi, co wyjdzie, zanim wyrazi zgodę.
    if let Some(station) = &station {
        let what = Msg::new(key::PSK_SEND_WHAT)
            .arg("call", &station.callsign)
            .arg("grid", &station.locator)
            .arg("program", SOFTWARE);
        ui.colored_label(palette.text_muted, small(what.text(lang)));
    } else {
        ui.colored_label(palette.warning, tr(key::PSK_SEND_NO_STATION, lang));
    }
    if let Some((call, last)) = &app.hearing.sending.last {
        let line = match last {
            Ok(report) => Msg::new(key::PSK_SEND_PREVIEW).arg("qso", report_text(report)),
            Err(why) => Msg::new(key::PSK_SEND_NOT_REPORTED)
                .arg("call", call)
                .arg("reason", reason(*why, lang)),
        };
        ui.label(line.text(lang));
    }

    let settings = &mut app.config.data_sources.psk_send;
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        ui.label(tr(key::PSK_SEND_LOCATOR, lang));
        for (fine, text) in [
            (false, key::PSK_SEND_LOCATOR_4),
            (true, key::PSK_SEND_LOCATOR_6),
        ] {
            let choice = ui.radio_value(&mut settings.fine_locator, fine, tr(text, lang));
            changed |= choice.changed();
        }
    });
    let allowed = station.is_some() || settings.enabled;
    let consent = egui::Checkbox::new(&mut settings.enabled, tr(key::PSK_SEND_SWITCH, lang));
    changed |= ui.add_enabled(allowed, consent).changed();
    ui.horizontal_wrapped(|ui| {
        ui.label(tr(key::PSK_SEND_ALSO, lang));
        changed |= ui.checkbox(&mut settings.fm, "FM").changed();
        changed |= ui.checkbox(&mut settings.rtty, "RTTY").changed();
        changed |= ui.checkbox(&mut settings.psk, "PSK").changed();
    });
    // Widoczne także przed włączeniem: od tego zależy, czy FM w ogóle włączać.
    ui.colored_label(palette.warning, tr(key::PSK_SEND_FM_HINT, lang));
    let limits = small(tr(key::PSK_SEND_RELAY_HINT, lang).to_string());
    ui.colored_label(palette.text_muted, limits);
    if settings.rtty || settings.psk {
        ui.colored_label(palette.warning, tr(key::PSK_SEND_DECODER_HINT, lang));
    }
    let status = (app.hearing.sending.sender.as_ref())
        .map(|sender| sender.status().clone())
        .unwrap_or_default();
    if app.config.data_sources.psk_send.enabled {
        render_queue(app, ui, &status);
    }
    render_test(app, ui, &status);
    changed
}

fn render_queue(app: &SpLogApp, ui: &mut egui::Ui, status: &SendStatus) {
    let lang = app.gui.appearance.language;
    let now = app.feeds.clock.now();
    if let Some(next) = status.next_at {
        let wait = next.saturating_sub(now.mono);
        let line = Msg::new(key::PSK_SEND_QUEUE)
            .arg("n", status.queue.len())
            .arg("min", wait.as_secs().div_ceil(60));
        ui.label(line.text(lang));
        for report in status.queue.iter().take(SHOWN_REPORTS) {
            ui.label(egui::RichText::new(report_text(report)).small());
        }
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs(30));
    } else {
        ui.label(tr(key::PSK_SEND_QUEUE_EMPTY, lang));
    }
    if let Some((at, reports)) = status.last_sent {
        let line = Msg::new(key::PSK_SEND_SENT)
            .arg("n", reports)
            .arg("age", age_text(now.unix - at, lang));
        ui.label(line.text(lang));
    }
    if let Some(error) = &status.error {
        let line = Msg::new(key::PSK_SEND_FAILED).arg("error", error.msg().text(lang));
        ui.colored_label(ui.palette().danger, line.text(lang));
    }
}

/// Pakiet próbny tylko po kliknięciu i miejsce, w którym serwis pokazuje jego analizę.
fn render_test(app: &mut SpLogApp, ui: &mut egui::Ui, status: &SendStatus) {
    let lang = app.gui.appearance.language;
    let palette = ui.palette();
    let now = app.feeds.clock.now();
    let wait = app.feeds.gate.status(&PSK_TEST, 0, now).wait_secs;
    let ready = wait == 0 && app.psk_station().is_some();
    ui.horizontal_wrapped(|ui| {
        let button = egui::Button::new(tr(key::PSK_SEND_TEST, lang));
        if ui.add_enabled(ready, button).clicked() {
            app.send_psk_test();
        }
        if ui.button(tr(key::PSK_SEND_TEST_RESULT, lang)).clicked() {
            let _ = open::that(TEST_RESULT_URL);
        }
    });
    let hint = egui::RichText::new(tr(key::PSK_SEND_TEST_HINT, lang)).small();
    ui.colored_label(palette.text_muted, hint);
    match &status.test {
        Some(Ok(at)) => {
            let age = age_text(now.unix - at, lang);
            ui.label(Msg::new(key::PSK_SEND_TEST_SENT).arg("age", age).text(lang));
        }
        Some(Err(error)) => {
            let line = Msg::new(key::PSK_SEND_FAILED).arg("error", error.msg().text(lang));
            ui.colored_label(palette.danger, line.text(lang));
        }
        None => {}
    }
}
