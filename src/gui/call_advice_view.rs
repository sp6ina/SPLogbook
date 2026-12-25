// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! „Gdzie teraz zawołać?”: lista w oknie asystenta. Nic się nie stroi ani nie obraca, dopóki
//! operator nie kliknie. Lista nie zmienia kolejności, gdy wskazuje ją mysz albo klawiatura.

use crate::core::call_advice::{
    Facts, HeardHere, HeardThere, MAX_SPOT_MINUTES, Need, Part, Reason, Twilight,
};
use crate::core::geo::distance_text;
use crate::core::i18n::{Key, Language, Msg, key, tr};
use crate::core::station::CallAdviceSettings;
use crate::gui::a11y;
use crate::gui::app::SpLogApp;
use crate::gui::operator_assistant::band_status_label;
use crate::gui::qso_entry::STANDARD_BANDS;
use crate::gui::solar_panel::age_text;
use crate::gui::spot_status::class_name;
use crate::gui::state::SpotBadgeKind;
use crate::gui::state::call_advice::Advice;
use crate::gui::theme::ThemeExt;
use eframe::egui;

/// Co operator kliknął.
enum Action {
    Select(String),
    Go(Box<crate::cluster::telnet::DxSpot>),
    Turn(f64),
    Hide(String),
    Show(String),
}

/// To, co jest wspólne dla wszystkich pozycji listy.
struct Shown<'a> {
    lang: Language,
    unit: &'a str,
    now: i64,
}

pub(crate) fn render(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let lang = app.gui.appearance.language;
    let palette = ui.palette();
    ui.label(egui::RichText::new(tr(key::ADVICE_TITLE, lang)).strong());

    let focused = ui.memory(egui::Memory::focused);
    let state = &mut app.cluster.advice;
    let pointed = (state.area).is_some_and(|area| ui.rect_contains_pointer(area));
    state.held = pointed || focused.is_some_and(|id| state.widgets.contains(&id));
    let root = egui::ViewportId::ROOT;
    state.shown = Some(ui.ctx().cumulative_frame_nr_for(root));
    let wait = app.refresh_call_advice();
    let step = crate::gui::app::app_needed::call_advice::ADVICE_STEP;
    ui.ctx().request_repaint_after(wait.unwrap_or(step));

    let mut action = None;
    let mut widgets = Vec::new();
    let list = std::mem::take(&mut app.cluster.advice.list);
    let unit = app.config.distance_unit.clone();
    let shown = Shown {
        lang,
        unit: &unit,
        now: app.feeds.clock.now().unix,
    };
    let drawn = ui.scope(|ui| {
        for (index, advice) in list.iter().enumerate() {
            ui.push_id(&advice.spot.dx_call, |ui| {
                let clicked = render_row(app, ui, index + 1, advice, &shown, &mut widgets);
                action = action.take().or(clicked);
            });
        }
    });
    let across = ui.max_rect().x_range();
    let area = egui::Rect::from_x_y_ranges(across, drawn.response.rect.y_range());
    let state = &mut app.cluster.advice;
    state.area = (!list.is_empty()).then_some(area);
    (state.list, state.widgets) = (list, widgets);

    if let Some(empty) = state.empty.filter(|_| state.list.is_empty()) {
        ui.colored_label(palette.text_muted, tr(empty, lang));
    }
    // Miejsce na zdanie jest zawsze, żeby lista pod wskaźnikiem nie drgnęła.
    let waiting = if state.waiting {
        tr(key::ADVICE_WAITING, lang)
    } else {
        ""
    };
    ui.label(egui::RichText::new(waiting).small().color(palette.warning));
    render_hidden(app, ui);
    render_settings(app, ui);
    if let Some(action) = action {
        perform(app, action);
    }
}

fn perform(app: &mut SpLogApp, action: Action) {
    match action {
        Action::Select(call) => {
            let selected = &mut app.cluster.advice.selected;
            *selected = (selected.as_deref() != Some(&call)).then_some(call);
        }
        Action::Go(spot) => {
            app.cluster.advice.selected = Some(spot.dx_call.clone());
            app.tune_to_cluster_spot(&spot);
        }
        #[allow(clippy::cast_possible_truncation)]
        Action::Turn(bearing) => app.rotate_antenna_to(bearing as f32),
        Action::Hide(call) => app.hide_advice(&call),
        Action::Show(call) => {
            app.cluster.advice.hidden.remove(&call);
        }
    }
}

fn render_row(
    app: &SpLogApp,
    ui: &mut egui::Ui,
    number: usize,
    advice: &Advice,
    shown: &Shown,
    widgets: &mut Vec<egui::Id>,
) -> Option<Action> {
    let lang = shown.lang;
    let spot = &advice.spot;
    let call = spot.dx_call.as_str();
    let state = &app.cluster.advice;
    let mut action = None;

    let mode = app.spot_mode(spot);
    let mode = mode.as_ref().map_or("?", |mode| mode.log_mode());
    let khz = spot.frequency_khz;
    let title = format!(
        "{number}. {call} · {} · {khz:.1} kHz · {mode}",
        advice.country
    );
    let selected = state.selected.as_deref() == Some(call);
    let heading = ui.selectable_label(selected, egui::RichText::new(title).strong());
    if heading.clicked() {
        action = Some(Action::Select(call.to_string()));
    }
    widgets.push(heading.id);
    ui.label(sentence(advice, shown));

    // Ukryta stacja zostaje na miejscu, dopóki operator wskazuje listę.
    let hidden = state.hidden.contains_key(call);
    ui.horizontal_wrapped(|ui| {
        let mut button = |ui: &mut egui::Ui, enabled: bool, text: &str| {
            let button = ui.add_enabled(enabled, egui::Button::new(text));
            let button = a11y::named_with(button, || format!("{text}: {call}"));
            widgets.push(button.id);
            button.clicked()
        };
        if button(ui, !hidden, tr(key::ADVICE_GO, lang)) {
            action = Some(Action::Go(Box::new(spot.clone())));
        }
        for (text, bearing) in (advice.route.iter()).flat_map(|route| {
            [
                (key::MAP_TURN_SHORT, route.short_deg),
                (key::MAP_TURN_LONG, route.long_deg),
            ]
        }) {
            // Miejsce stacji ze spotu to środek jej kraju.
            let about = Msg::new(key::HEARING_ABOUT).arg("value", format!("{bearing:.0}"));
            let text = Msg::new(text).arg("bearing", about.text(lang));
            if button(ui, !hidden, &text.text(lang)) {
                action = Some(Action::Turn(bearing));
            }
        }
        let (text, clicked) = if hidden {
            (key::ADVICE_SHOW, Action::Show(call.to_string()))
        } else {
            (key::ADVICE_HIDE, Action::Hide(call.to_string()))
        };
        if button(ui, true, tr(text, lang)) {
            action = Some(clicked);
        }
    });
    let total = Msg::new(key::ADVICE_POINTS).arg("points", advice.score.total());
    let points = egui::CollapsingHeader::new(total.text(lang)).id_salt("points");
    let points = points.show(ui, |ui| {
        for line in point_lines(advice, shown) {
            ui.label(line);
        }
    });
    widgets.push(points.header_response.id);
    ui.add_space(4.0);
    action
}

/// Uzasadnienie w jednej linii.
fn sentence(advice: &Advice, shown: &Shown) -> String {
    let parts = [Part::Need, Part::HeardHere, Part::HeardThere, Part::Model];
    parts.map(|part| part_text(part, advice, shown)).join(" · ")
}

/// Punkty każdego składnika z wyjaśnieniem, także tych, które nic nie dały.
fn point_lines(advice: &Advice, shown: &Shown) -> Vec<String> {
    let line = |(part, points): (Part, u16)| {
        Msg::new(key::ADVICE_PART)
            .arg("name", tr(part_name(part), shown.lang))
            .arg("points", points)
            .arg("max", part.max())
            .arg("why", part_text(part, advice, shown))
            .text(shown.lang)
    };
    advice.score.parts().map(line).collect()
}

const fn part_name(part: Part) -> Key {
    match part {
        Part::Need => key::ADVICE_PART_NEED,
        Part::HeardHere => key::ADVICE_PART_HEARD_HERE,
        Part::HeardThere => key::ADVICE_PART_HEARD_THERE,
        Part::Model => key::ADVICE_PART_MODEL,
        Part::Twilight => key::ADVICE_PART_TWILIGHT,
        Part::Freshness => key::ADVICE_PART_FRESHNESS,
    }
}

fn part_text(part: Part, advice: &Advice, shown: &Shown) -> String {
    let (lang, facts): (_, &Facts) = (shown.lang, &advice.facts);
    let age = |at: i64| age_text(shown.now - at, lang);
    match part {
        Part::Need => need_text(&facts.need, lang),
        Part::HeardHere => match &facts.heard_here {
            None => tr(key::ADVICE_HEARD_HERE_NONE, lang).to_string(),
            Some(HeardHere { km: None, at, .. }) => Msg::new(key::ADVICE_HEARD_OWN)
                .arg("age", age(*at))
                .text(lang),
            Some(HeardHere {
                by,
                km: Some(km),
                at,
            }) => Msg::new(key::ADVICE_HEARD_HERE)
                .arg("call", by)
                .arg("distance", distance_text(f64::from(*km), shown.unit))
                .arg("age", age(*at))
                .text(lang),
        },
        Part::HeardThere => {
            let band = advice.spot.band.as_str();
            let (text, count) = match facts.heard_there {
                None => (key::ADVICE_HEARD_THERE_NO_DATA, 0),
                Some(HeardThere { near: 0, all }) => (key::ADVICE_HEARD_THERE_NONE, all),
                Some(HeardThere { near, .. }) => (key::ADVICE_HEARD_THERE, near),
            };
            Msg::new(text)
                .arg("band", band)
                .arg("country", &advice.country)
                .arg("n", count)
                .text(lang)
        }
        Part::Model => match advice.model.zip(facts.model_pct) {
            None => tr(key::ADVICE_MODEL_NO_DATA, lang).to_string(),
            Some((status, percent)) => Msg::new(key::ADVICE_MODEL)
                .arg("status", band_status_label(status, lang).to_lowercase())
                .arg("pct", percent)
                .text(lang),
        },
        Part::Twilight => {
            let text = match facts.twilight {
                None => key::ADVICE_TWILIGHT_NO_DATA,
                Some(Twilight::HighBand) => key::ADVICE_TWILIGHT_HIGH_BAND,
                Some(Twilight::None) => key::ADVICE_TWILIGHT_NONE,
                Some(Twilight::Here) => key::ADVICE_TWILIGHT_HERE,
                Some(Twilight::There) => key::ADVICE_TWILIGHT_THERE,
                Some(Twilight::Both) => key::ADVICE_TWILIGHT_BOTH,
            };
            tr(text, lang).to_string()
        }
        Part::Freshness => age(facts.at),
    }
}

/// Wszystkie powody, od najważniejszego: ten daje punkty.
fn need_text(need: &Need, lang: Language) -> String {
    let name = |(reason, _): &(Reason, u16)| match reason {
        Reason::Award(need) => SpotBadgeKind::from(*need).label(lang),
        Reason::Contest(need) => format!("{} {}", need.symbol(), need.name(lang)),
        Reason::Reference(reference) => Msg::new(key::ADVICE_REFERENCE)
            .arg("reference", reference)
            .text(lang),
    };
    let names: Vec<String> = need.reasons().iter().map(name).collect();
    names.join(", ")
}

fn render_hidden(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let lang = app.gui.appearance.language;
    let hidden = &mut app.cluster.advice.hidden;
    if hidden.is_empty() {
        return;
    }
    ui.horizontal_wrapped(|ui| {
        let count = Msg::new(key::ADVICE_HIDDEN).arg("n", hidden.len());
        ui.label(count.text(lang));
        if ui.button(tr(key::ADVICE_SHOW_ALL, lang)).clicked() {
            hidden.clear();
        }
    });
}

fn render_settings(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let lang = app.gui.appearance.language;
    let settings = &mut app.config.call_advice;
    let mut saved = false;
    let header = egui::CollapsingHeader::new(tr(key::ADVICE_SETTINGS, lang));
    header.id_salt("advice_settings").show(ui, |ui| {
        ui.horizontal(|ui| {
            let label = ui.label(tr(key::ADVICE_MAX_AGE, lang));
            let minutes = egui::DragValue::new(&mut settings.spot_minutes);
            let edit = a11y::labelled(ui.add(minutes.range(1..=MAX_SPOT_MINUTES)), &label);
            saved |= edit.drag_stopped() || edit.lost_focus();
        });
        ui.label(tr(key::ADVICE_CAN_TRANSMIT, lang));
        let bands = STANDARD_BANDS.map(|band| (band, band));
        let modes = [0, 1, 2].map(|class| {
            let id = CallAdviceSettings::MODE_IDS[class];
            (id, class_name(class, lang))
        });
        for (excluded, names) in [
            (&mut settings.excluded_bands, bands.as_slice()),
            (&mut settings.excluded_modes, modes.as_slice()),
        ] {
            ui.horizontal_wrapped(|ui| {
                for (id, name) in names {
                    let mut allowed = !excluded.iter().any(|excluded| excluded == id);
                    if ui.checkbox(&mut allowed, *name).changed() {
                        excluded.retain(|excluded| excluded != id);
                        if !allowed {
                            excluded.push((*id).to_string());
                        }
                        saved = true;
                    }
                }
            });
        }
    });
    if saved {
        app.save_station_config();
    }
}

/// Stacja z listy na mapie: numer, miejsce i to, czy jest zaznaczona.
pub(crate) type AdviceMark = (usize, [f64; 2], bool);

/// Stacje z listy, gdy jest teraz widoczna.
pub(crate) fn marks(app: &SpLogApp, ctx: &egui::Context) -> Vec<AdviceMark> {
    let state = &app.cluster.advice;
    let frame = ctx.cumulative_frame_nr_for(egui::ViewportId::ROOT);
    if (state.shown).is_none_or(|shown| frame.saturating_sub(shown) > 1) {
        return Vec::new();
    }
    let mark = |(index, advice): (usize, &Advice)| {
        let selected = state.selected.as_ref() == Some(&advice.spot.dx_call);
        Some((index + 1, advice.spot.coords?, selected))
    };
    state.list.iter().enumerate().filter_map(mark).collect()
}
