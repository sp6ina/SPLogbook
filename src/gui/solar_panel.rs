// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use crate::core::i18n::{Language, Msg, key, tr};
use crate::core::space_weather::{
    BandCondition, FLUX_VALID_SECS, KP_VALID_SECS, KpKind, KpPeriod, Reading, Source, SpaceWeather,
    WWV_VALID_SECS, XRAY_VALID_SECS, day_is_recent, storm_level,
};
use crate::gui::app::SpLogApp;
use crate::gui::theme::ThemeExt;
use eframe::egui;

pub fn render_solar_window(app: &mut SpLogApp, ctx: &egui::Context) {
    if !app.views.panel_solar.visible {
        return;
    }

    let lang = app.gui.appearance.language;

    if app.views.panel_solar.floating {
        let mut still_open = true;
        let mut dock_back = false;
        let ((), captured_geo) = app.show_floating_viewport(
            ctx,
            egui::ViewportId::from_hash_of("solar_viewport"),
            format!("☀ {} - SPLogbook", tr(key::SOLAR_TITLE, lang)),
            [380.0, 260.0],
            [280.0, 180.0],
            app.views.panel_solar.saved_pos,
            app.views.panel_solar.saved_size,
            |app, ui| {
                egui::Panel::top("solar_vp_bar").show(ui, |ui| {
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
                    });
                });
                egui::CentralPanel::default().show(ui, |ui| {
                    render_solar_body(app, ui);
                });
                if ui.ctx().input(|i| i.viewport().close_requested()) {
                    still_open = false;
                }
            },
        );

        if let Some((pos, size)) = captured_geo
            && (app.views.panel_solar.saved_pos != Some(pos)
                || app.views.panel_solar.saved_size != Some(size))
        {
            app.views.panel_solar.saved_pos = Some(pos);
            app.views.panel_solar.saved_size = Some(size);
            app.save_station_config();
        }
        if dock_back {
            app.dock_tile("solar");
            app.save_station_config();
        }
        if !still_open {
            app.views.panel_solar.visible = false;
            app.views.panel_solar.floating = false;
            app.save_station_config();
        }
        return;
    }

    let mut open = app.views.panel_solar.visible;
    let screen = ctx.content_rect();
    let right_w = 360.0_f32.min((screen.width() - 500.0).max(200.0));
    let mid_w = (screen.width() - 488.0 - right_w - 20.0).max(380.0);
    let right_x = screen.min.x + 488.0 + mid_w + 10.0;

    let default_pos = [right_x, screen.min.y + 338.0];
    let default_size = [right_w.max(340.0), 240.0];

    let mut win = egui::Window::new(
        egui::RichText::new(format!("   ☀ {}", tr(key::SOLAR_TITLE, lang)))
            .size(12.0)
            .strong(),
    )
    .open(&mut open)
    .min_size([280.0, 180.0])
    .resizable(true)
    .collapsible(true)
    .constrain_to(screen);

    if app.gui.workspace.reset_layout_requested {
        win = win.current_pos(default_pos).default_size(default_size);
    } else if let Some(pos) = app.views.panel_solar.saved_pos {
        let sz = app.views.panel_solar.saved_size.unwrap_or(default_size);
        win = win.current_pos(pos).default_size(sz);
    } else {
        win = win.default_pos(default_pos).default_size(default_size);
    }

    let win_res = win.show(ctx, |ui| {
        render_solar_body(app, ui);
    });

    if let Some(ref res) = win_res {
        crate::gui::render_titlebar_popout_button_if(
            ctx,
            "solar_popout_btn",
            res.response.layer_id,
            res.response.rect,
            &mut app.views.panel_solar.floating,
            true,
            app.gui.appearance.language,
        );
        if app.views.panel_solar.floating {
            app.save_station_config();
        }
        if res.response.dragged() || res.response.drag_stopped() {
            let rect = res.response.rect;
            let new_pos = [rect.min.x, rect.min.y];
            let new_size = [rect.width(), rect.height()];
            if app.views.panel_solar.saved_pos != Some(new_pos)
                || app.views.panel_solar.saved_size != Some(new_size)
            {
                app.views.panel_solar.saved_pos = Some(new_pos);
                app.views.panel_solar.saved_size = Some(new_size);
            }
            if res.response.drag_stopped() {
                app.save_station_config();
            }
        }
    }

    if !open {
        app.views.panel_solar.visible = false;
        app.save_station_config();
    }
}

/// Treść panelu: wartości z czasem i źródłem, skale NOAA, wykresy i prognoza pasm.
pub fn render_solar_body(app: &mut SpLogApp, ui: &mut egui::Ui) {
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| solar_content(app, ui));
}

fn solar_content(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let lang = app.gui.appearance.language;
    let now = jiff::Timestamp::now().as_second();
    fetch_row(app, ui, now, lang);
    let weather = std::sync::Arc::clone(&app.solar.weather);
    if weather.is_empty() {
        ui.label(
            egui::RichText::new(tr(key::SOLAR_NO_DATA, lang))
                .italics()
                .color(ui.palette().text_muted),
        );
    } else {
        value_table(ui, &weather, now, lang);
        scale_lines(ui, &weather, now, lang);
        kp_chart(ui, &weather.kp_periods, now, lang);
        daily_charts(ui, &weather, lang);
        conditions_row(ui, &weather, now, lang);
    }
    band_forecast(app, ui, lang);
}

/// Przełącznik źródła, „Odśwież” i stan pobierania.
fn fetch_row(app: &mut SpLogApp, ui: &mut egui::Ui, now: i64, lang: Language) {
    let palette = ui.palette();
    ui.horizontal_wrapped(|ui| {
        let switch = ui
            .checkbox(
                &mut app.config.data_sources.noaa,
                tr(key::SOLAR_NOAA_SWITCH, lang),
            )
            .on_hover_text(tr(key::SOLAR_NOAA_SWITCH_HINT, lang));
        if switch.changed() {
            app.save_station_config();
        }
        let Some(feed) = &app.solar.feed else {
            return;
        };
        if app.solar.fetch.loading {
            ui.spinner();
            ui.label(tr(key::SOLAR_FETCHING, lang));
            return;
        }
        let next = app.solar.fetch.next_query.unwrap_or(now);
        let button = egui::Button::new(tr(key::SOLAR_BTN_REFRESH, lang));
        if ui.add_enabled(next <= now, button).clicked() {
            feed.check_now();
        }
        if next > now {
            // Zaokrąglone w górę: „za 0 min” przy nieaktywnym przycisku myliłoby.
            let minutes = (next - now + 59) / 60;
            let text = Msg::new(key::FEED_NEXT_QUERY).arg("min", minutes);
            ui.label(
                egui::RichText::new(text.text(lang))
                    .small()
                    .color(palette.text_muted),
            );
        }
    });
    if let Some(error) = &app.solar.fetch.error {
        ui.colored_label(
            palette.warning,
            Msg::new(key::SOLAR_FETCH_ERROR)
                .arg("err", error.msg().text(lang))
                .text(lang),
        );
    }
}

/// Jedna wartość na ekranie: liczba, czas pomiaru, źródło i czy jest aktualna.
struct ValueRow {
    name: String,
    value: String,
    time: String,
    source: &'static str,
    /// Wiek wartości, która straciła ważność.
    outdated: Option<i64>,
}

fn source_name(source: Source, lang: Language) -> &'static str {
    match source {
        Source::Noaa => "NOAA SWPC",
        Source::ClusterWwv => tr(key::SOLAR_SOURCE_WWV, lang),
    }
}

/// Czas UTC pomiaru: `2026-12-24 20:00`.
fn time_text(at: i64) -> String {
    jiff::Timestamp::from_second(at).map_or_else(
        |_| String::new(),
        |at| {
            jiff::tz::TimeZone::UTC
                .to_datetime(at)
                .strftime("%Y-%m-%d %H:%M")
                .to_string()
        },
    )
}

/// Wiek danych: minuty, godziny albo dni temu.
pub(crate) fn age_text(secs: i64, lang: Language) -> String {
    let (key, count) = match secs.max(0) {
        s if s < 2 * 3600 => (key::FEED_AGE_MINUTES, s / 60),
        s if s < 2 * 86_400 => (key::FEED_AGE_HOURS, s / 3600),
        s => (key::FEED_AGE_DAYS, s / 86_400),
    };
    Msg::new(key).arg("n", count).text(lang)
}

fn value_rows(weather: &SpaceWeather, now: i64, lang: Language) -> Vec<ValueRow> {
    fn row<T>(
        name: impl Into<String>,
        reading: Option<Reading<T>>,
        valid_secs: i64,
        value: impl FnOnce(T) -> String,
        (now, lang): (i64, Language),
    ) -> Option<ValueRow> {
        let reading = reading?;
        let fresh = reading.is_fresh(valid_secs, now);
        let age = reading.age_secs(now);
        Some(ValueRow {
            name: name.into(),
            time: time_text(reading.at),
            source: source_name(reading.source, lang),
            outdated: (!fresh).then_some(age),
            value: value(reading.value),
        })
    }
    let daily = |name: String, day: Option<(jiff::civil::Date, u16)>| {
        let (date, value) = day?;
        let end = date.tomorrow().ok()?.at(0, 0, 0, 0);
        let end = jiff::tz::TimeZone::UTC.to_timestamp(end).ok()?;
        let age = now - end.as_second();
        Some(ValueRow {
            name,
            value: value.to_string(),
            time: date.to_string(),
            source: source_name(Source::Noaa, lang),
            outdated: (!day_is_recent(date, now)).then_some(age),
        })
    };
    let at = (now, lang);
    let wwv = weather.wwv;
    let flux = weather.flux_now(now).or(weather.flux);
    let flux = flux.or_else(|| wwv.map(|w| w.flux_reading()));
    let flux_valid = valid_for(flux.map(|r| r.source), FLUX_VALID_SECS);
    let kp = weather.kp_now(now).or(weather.kp);
    let kp = kp.or_else(|| wwv.map(|w| w.kp_reading()));
    let kp_valid = valid_for(kp.map(|r| r.source), KP_VALID_SECS);
    let rows = [
        row("SFI", flux, flux_valid, |v| format!("{v:.0}"), at),
        row("Kp", kp, kp_valid, |kp| format!("{:.2}", kp.estimated), at),
        daily("A".to_string(), weather.a_index()),
        daily(
            tr(key::SOLAR_SUNSPOTS, lang).to_string(),
            weather.sunspots(),
        ),
        row(
            tr(key::SOLAR_XRAY, lang),
            weather.xray.clone(),
            XRAY_VALID_SECS,
            |class| class.0,
            at,
        ),
        // Rozbłysk to zdarzenie z przeszłości, więc nie traci ważności.
        row(
            tr(key::SOLAR_LAST_FLARE, lang),
            weather.flare.clone(),
            i64::MAX,
            |class| class.0,
            at,
        ),
    ];
    rows.into_iter().flatten().collect()
}

fn valid_for(source: Option<Source>, noaa_secs: i64) -> i64 {
    match source {
        Some(Source::ClusterWwv) => WWV_VALID_SECS,
        _ => noaa_secs,
    }
}

fn value_table(ui: &mut egui::Ui, weather: &SpaceWeather, now: i64, lang: Language) {
    let palette = ui.palette();
    egui::Grid::new("solar_values")
        .num_columns(4)
        .spacing([12.0, 2.0])
        .show(ui, |ui| {
            for row in value_rows(weather, now, lang) {
                let value = egui::RichText::new(row.value).strong();
                let muted =
                    |text: String| egui::RichText::new(text).small().color(palette.text_muted);
                ui.label(row.name);
                match row.outdated {
                    None => {
                        ui.label(value.size(15.0));
                        ui.label(muted(format!("{} UTC", row.time)));
                    }
                    Some(age) => {
                        ui.label(value.color(palette.text_muted));
                        let text = Msg::new(key::SOLAR_OUTDATED)
                            .arg("time", row.time)
                            .arg("age", age_text(age, lang));
                        ui.label(
                            egui::RichText::new(text.text(lang))
                                .small()
                                .color(palette.warning),
                        );
                    }
                }
                ui.label(muted(row.source.to_string()));
                ui.end_row();
            }
        });
}

/// Skutek stopnia skali NOAA dla łączności, zwykłym językiem.
pub(crate) fn scale_text(scale: char, level: u8, lang: Language) -> &'static str {
    let key = match (scale, level) {
        ('G', 0) => key::SCALE_G0,
        ('G', 1) => key::SCALE_G1,
        ('G', 2) => key::SCALE_G2,
        ('G', 3) => key::SCALE_G3,
        ('G', 4) => key::SCALE_G4,
        ('G', _) => key::SCALE_G5,
        ('R', 0) => key::SCALE_R0,
        ('R', 1) => key::SCALE_R1,
        ('R', 2) => key::SCALE_R2,
        ('R', 3) => key::SCALE_R3,
        ('R', 4) => key::SCALE_R4,
        ('R', _) => key::SCALE_R5,
        (_, 0) => key::SCALE_S0,
        (_, 1) => key::SCALE_S1,
        (_, 2) => key::SCALE_S2,
        (_, 3) => key::SCALE_S3,
        (_, 4) => key::SCALE_S4,
        (_, _) => key::SCALE_S5,
    };
    tr(key, lang)
}

fn scale_lines(ui: &mut egui::Ui, weather: &SpaceWeather, now: i64, lang: Language) {
    let palette = ui.palette();
    if let Some(scales) = weather.scales_now(now) {
        let levels = [
            ('G', scales.value.g),
            ('R', scales.value.r),
            ('S', scales.value.s),
        ];
        for (scale, level) in levels {
            let Some(level) = level else { continue };
            let color = match level {
                0 => palette.text_muted,
                1 | 2 => palette.warning,
                _ => palette.danger,
            };
            let text = format!("{scale}{level}: {}", scale_text(scale, level, lang));
            ui.label(egui::RichText::new(text).color(color));
        }
    }
    let today = jiff::Timestamp::from_second(now).unwrap_or_default();
    let today = jiff::tz::TimeZone::UTC.to_datetime(today).date();
    let days: Vec<String> = weather
        .scales_forecast
        .iter()
        .filter(|day| day.date >= today)
        .map(|day| {
            let mut parts = vec![day.date.strftime("%m-%d").to_string()];
            parts.extend(day.g.map(|g| format!("G{g}")));
            parts.extend(day.r_minor_pct.map(|p| format!("R1–R2 {p}%")));
            parts.extend(day.r_major_pct.map(|p| format!("R3+ {p}%")));
            parts.join(" ")
        })
        .collect();
    if !days.is_empty() {
        let text = Msg::new(key::SOLAR_SCALES_FORECAST).arg("days", days.join(" · "));
        ui.label(
            egui::RichText::new(text.text(lang))
                .small()
                .color(palette.text_muted),
        );
    }
}

fn kp_kind_name(kind: KpKind, lang: Language) -> &'static str {
    match kind {
        KpKind::Observed => tr(key::SOLAR_KP_OBSERVED, lang),
        KpKind::Estimated => tr(key::SOLAR_KP_ESTIMATED, lang),
        KpKind::Predicted => tr(key::SOLAR_KP_PREDICTED, lang),
    }
}

/// Najwyższe zmierzone i najwyższe zapowiedziane Kp — to samo, co widać na wykresie.
fn kp_summary(periods: &[KpPeriod], lang: Language) -> String {
    let highest = |predicted: bool| {
        let group = periods
            .iter()
            .filter(|p| (p.kind == KpKind::Predicted) == predicted);
        group.max_by(|a, b| a.kp.total_cmp(&b.kp)).map_or_else(
            || "—".to_string(),
            |p| format!("{:.2} ({} UTC)", p.kp, time_text(p.start)),
        )
    };
    Msg::new(key::SOLAR_KP_SUMMARY)
        .arg("measured", highest(false))
        .arg("predicted", highest(true))
        .text(lang)
}

/// Słupki Kp: zmierzone pełne, wstępne w połowie wypełnione, zapowiedziane puste w środku.
fn kp_chart(ui: &mut egui::Ui, periods: &[KpPeriod], now: i64, lang: Language) {
    const HEIGHT: f32 = 56.0;
    const PERIOD_SECS: i64 = 3 * 3600;
    if periods.is_empty() {
        return;
    }
    let palette = ui.palette();
    ui.add_space(4.0);
    ui.label(egui::RichText::new(tr(key::SOLAR_KP_CHART, lang)).small());
    let size = egui::vec2(ui.available_width().max(120.0), HEIGHT);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::hover());
    let painter = ui.painter_at(rect);
    let step = rect.width() / periods.len() as f32;
    let height = |kp: f64| (kp / 9.0) as f32 * rect.height();
    // Od tej kreski w górę jest burza (G1).
    let storm = rect.bottom() - height(4.5);
    painter.hline(rect.x_range(), storm, (1.0, palette.text_muted));
    for (index, period) in periods.iter().enumerate() {
        let left = rect.left() + index as f32 * step;
        let bar = egui::Rect::from_min_max(
            egui::pos2(left + 0.5, rect.bottom() - height(period.kp).max(1.0)),
            egui::pos2(left + (step - 1.0).max(1.5), rect.bottom()),
        );
        let color = match storm_level(period.kp) {
            0 if period.kp < 4.0 => palette.success,
            0 => palette.warning,
            _ => palette.danger,
        };
        match period.kind {
            KpKind::Observed => {
                painter.rect_filled(bar, 0.0, color);
            }
            KpKind::Estimated => {
                let half = bar.with_max_x(bar.center().x);
                painter.rect_filled(half, 0.0, color);
                painter.rect_stroke(bar, 0.0, (1.0, color), egui::StrokeKind::Inside);
            }
            KpKind::Predicted => {
                painter.rect_stroke(bar, 0.0, (1.0, color), egui::StrokeKind::Inside);
            }
        }
        if (period.start..period.start + PERIOD_SECS).contains(&now) {
            painter.vline(left, rect.y_range(), (1.0, palette.accent));
        }
    }
    crate::gui::a11y::canvas_summary(&response, || kp_summary(periods, lang));
    let pointed = response.hover_pos().and_then(|pos| {
        let index = ((pos.x - rect.left()) / step).max(0.0) as usize;
        periods.get(index)
    });
    if let Some(period) = pointed {
        response.on_hover_text(format!(
            "{} UTC · Kp {:.2} · {}",
            time_text(period.start),
            period.kp,
            kp_kind_name(period.kind, lang)
        ));
    }
    let legend = format!(
        "■ {} · ◧ {} · □ {} · ─ G1",
        kp_kind_name(KpKind::Observed, lang),
        kp_kind_name(KpKind::Estimated, lang),
        kp_kind_name(KpKind::Predicted, lang)
    );
    ui.label(
        egui::RichText::new(legend)
            .small()
            .color(palette.text_muted),
    );
}

/// Wartość z jednego dnia; brak zostaje przerwą na wykresie.
type DayValue = (jiff::civil::Date, Option<u16>);

fn daily_charts(ui: &mut egui::Ui, weather: &SpaceWeather, lang: Language) {
    let solar = &weather.daily_solar;
    let flux: Vec<DayValue> = solar.iter().map(|d| (d.date, d.flux)).collect();
    let spots: Vec<DayValue> = solar.iter().map(|d| (d.date, d.sunspots)).collect();
    let a: Vec<DayValue> = weather
        .daily_geomagnetic
        .iter()
        .map(|d| (d.date, d.a))
        .collect();
    if flux.is_empty() && a.is_empty() {
        return;
    }
    ui.add_space(4.0);
    ui.label(egui::RichText::new(tr(key::SOLAR_LAST_30_DAYS, lang)).small());
    daily_chart(ui, "SFI", &flux, lang);
    daily_chart(ui, tr(key::SOLAR_SUNSPOTS, lang), &spots, lang);
    daily_chart(ui, "A", &a, lang);
}

fn daily_summary(name: &str, days: &[DayValue], lang: Language) -> Option<String> {
    let known = || {
        days.iter()
            .filter_map(|(date, value)| Some((date, (*value)?)))
    };
    let (min, max) = (known().map(|d| d.1).min()?, known().map(|d| d.1).max()?);
    let (date, last) = known().next_back()?;
    let text = Msg::new(key::SOLAR_DAILY_SUMMARY)
        .arg("name", name)
        .arg("min", min)
        .arg("max", max)
        .arg("last", last)
        .arg("date", date);
    Some(text.text(lang))
}

fn daily_chart(ui: &mut egui::Ui, name: &str, days: &[DayValue], lang: Language) {
    const HEIGHT: f32 = 26.0;
    let Some(summary) = daily_summary(name, days, lang) else {
        return;
    };
    let palette = ui.palette();
    let top = days.iter().filter_map(|d| d.1).max().unwrap_or(1).max(1);
    let size = egui::vec2(ui.available_width().max(120.0), HEIGHT);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::hover());
    let painter = ui.painter_at(rect);
    let step = rect.width() / days.len() as f32;
    for (index, (_, value)) in days.iter().enumerate() {
        let left = rect.left() + index as f32 * step;
        let Some(value) = value else { continue };
        let height = f32::from(*value) / f32::from(top) * (rect.height() - 1.0);
        let bar = egui::Rect::from_min_max(
            egui::pos2(left + 1.0, rect.bottom() - height.max(1.0)),
            egui::pos2(left + (step - 1.0).max(2.0), rect.bottom()),
        );
        painter.rect_filled(bar, 0.0, palette.accent);
    }
    crate::gui::a11y::canvas_summary(&response, || summary.clone());
    let pointed = response.hover_pos().and_then(|pos| {
        let index = ((pos.x - rect.left()) / step).max(0.0) as usize;
        days.get(index)
    });
    if let Some((date, value)) = pointed {
        let value = value.map_or_else(|| "—".to_string(), |v| v.to_string());
        response.on_hover_text(format!("{date} · {name} {value}"));
    }
    ui.label(
        egui::RichText::new(summary)
            .small()
            .color(palette.text_muted),
    );
}

fn conditions_row(ui: &mut egui::Ui, weather: &SpaceWeather, now: i64, lang: Language) {
    let palette = ui.palette();
    let rated = [
        (key::SOLAR_HF_DAY, weather.hf_day_condition(now)),
        (key::SOLAR_LF_NIGHT, weather.lf_night_condition(now)),
    ];
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        for (name, condition) in rated {
            let (text, color) = match condition {
                Some(BandCondition::Good) => (key::SOLAR_CONDITION_GOOD, palette.success),
                Some(BandCondition::Fair) => (key::SOLAR_CONDITION_FAIR, palette.warning),
                Some(BandCondition::Poor) => (key::SOLAR_CONDITION_POOR, palette.danger),
                None => (key::ASSISTANT_NO_DATA, palette.text_muted),
            };
            ui.label(format!("{}:", tr(name, lang)));
            ui.label(egui::RichText::new(tr(text, lang)).color(color).strong());
        }
    });
}

/// Przewidywane otwarcia pasm i sprawdzona trafność prognozy.
fn band_forecast(app: &mut SpLogApp, ui: &mut egui::Ui, lang: Language) {
    let palette = ui.palette();
    ui.add_space(6.0);
    ui.separator();
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(tr(key::SOLAR_PREDICTED_OPENINGS, lang))
                .small()
                .color(palette.text_muted),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            crate::gui::user_manual::help_button(app, ui, "propagation");
        });
    });
    let outlooks = app.solar_band_outlooks();
    if let Some(gap) = app.forecast_gap() {
        ui.label(
            egui::RichText::new(tr(gap, lang))
                .small()
                .italics()
                .color(palette.text_muted),
        );
    }
    ui.horizontal_wrapped(|ui| {
        for outlook in &outlooks {
            let (b_name, forecast) = (outlook.band, &outlook.forecast);
            let reach = if outlook.open_to.is_empty() {
                String::new()
            } else {
                format!(
                    "\n{}: {}",
                    tr(key::SOLAR_OPEN_TO, lang),
                    outlook.open_to.join(", ")
                )
            };
            let (st_color, sym) = match forecast.status {
                crate::core::propagation::BandOpeningStatus::Open => (palette.success, "●"),
                crate::core::propagation::BandOpeningStatus::Marginal => (palette.warning, "◐"),
                crate::core::propagation::BandOpeningStatus::Closed => (palette.text_muted, "○"),
            };
            ui.label(
                egui::RichText::new(format!("{sym} {b_name}"))
                    .color(st_color)
                    .small(),
            )
            .on_hover_text(format!(
                "{}: {}% REL, {}\nMUF: {:.1} MHz{reach}",
                b_name,
                forecast.reliability_pct,
                crate::gui::operator_assistant::band_status_label(forecast.status, lang),
                forecast.muf_mhz
            ));
        }
    });

    ui.add_space(4.0);
    ui.horizontal(|ui| {
        let (acc_label, acc_color) = match app.solar.propagation_history.accuracy_pct() {
            Some(acc) => {
                let count = app.solar.propagation_history.verified_count();
                (
                    format!("{acc:.1}% ({count})"),
                    if acc >= 70.0 {
                        palette.success
                    } else {
                        palette.warning
                    },
                )
            }
            None => ("N/A".to_string(), palette.text_muted),
        };

        let acc_text = format!("{}: {acc_label}", tr(key::SOLAR_PREDICTED_OPENINGS, lang));
        ui.label(egui::RichText::new(&acc_text).small().color(acc_color))
            .on_hover_text(acc_text);
    });
}
