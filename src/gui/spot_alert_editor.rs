// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Edycja jednej reguły alertu (`v1.6.0` #1, `1D`): warunki i to, co robi alert.

use crate::cluster::aggregator::SpotSource;
use crate::cluster::award_spots::AwardProgram;
use crate::cluster::spot_info::SpotCategory;
use crate::core::contest_spot::ContestNeed;
use crate::core::i18n::{Key, Language, Msg, key, tr};
use crate::core::prefix::PrefixMatcher;
use crate::core::spot_alert::rule::{MAX_NAME_CHARS, MAX_REPEAT_MINUTES, MAX_TEXT_CHARS};
use crate::core::spot_alert::{
    AgCondition, AlertAction, AlertConditions, AlertRule, AlertSound, Condition, Continent,
    LotwCondition,
};
use crate::core::spot_need::SpotNeed;
use crate::gui::a11y;
use crate::gui::state::SpotBadgeKind;
use crate::gui::state::spot_alerts::RuleDrafts;
use crate::gui::state::spot_mark::SpotMark;
use crate::gui::theme::ThemeExt;
use eframe::egui;

const FIELD_WIDTH: f32 = 320.0;

/// Nazwa warunku: ta sama w edytorze, podglądzie i historii.
pub(crate) fn condition_name(condition: Condition, lang: Language) -> &'static str {
    tr(
        match condition {
            Condition::Need => key::ALERTS_COND_NEED,
            Condition::Contest => key::ALERTS_COND_CONTEST,
            Condition::Calls => key::ALERTS_COND_CALLS,
            Condition::ExcludedCalls => key::ALERTS_COND_EXCLUDED,
            Condition::Bands => key::ALERTS_COND_BANDS,
            Condition::Modes => key::ALERTS_COND_MODES,
            Condition::Countries => key::ALERTS_COND_COUNTRIES,
            Condition::Continents => key::ALERTS_COND_CONTINENTS,
            Condition::Sources => key::ALERTS_COND_SOURCES,
            Condition::HumansOnly => key::ALERTS_COND_HUMANS,
            Condition::MinReports => key::ALERTS_COND_REPORTS,
            Condition::SpotterContinents => key::ALERTS_COND_SPOTTER_CONTINENTS,
            Condition::SkimmerDistance => key::ALERTS_COND_SKIMMER_KM,
            Condition::Comment => key::ALERTS_COND_COMMENT,
            Condition::Awards => key::ALERTS_COND_AWARDS,
            Condition::Lotw => key::ALERTS_COND_LOTW,
            Condition::EqslAg => key::ALERTS_COND_AG,
            Condition::OwnCall => key::ALERTS_COND_OWN_CALL,
            Condition::CallsMe => key::ALERTS_COND_CALLS_ME,
        },
        lang,
    )
}

fn sound_name(sound: Option<AlertSound>, lang: Language) -> &'static str {
    tr(
        match sound {
            None => key::ALERTS_SOUND_NONE,
            Some(AlertSound::TwoTones) => key::ALERTS_SOUND_TWO_TONES,
            Some(AlertSound::ThreeTones) => key::ALERTS_SOUND_THREE_TONES,
            Some(AlertSound::Rising) => key::ALERTS_SOUND_RISING,
            Some(AlertSound::Low) => key::ALERTS_SOUND_LOW,
            Some(AlertSound::Short) => key::ALERTS_SOUND_SHORT,
        },
        lang,
    )
}

fn hint(ui: &mut egui::Ui, text: Key, lang: Language) {
    let muted = ui.palette().text_muted;
    ui.label(egui::RichText::new(tr(text, lang)).small().color(muted));
}

/// Przełącznik każdej opcji zbioru. Nazwa dla czytnika ekranu zawiera nazwę warunku.
fn options<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    condition: Condition,
    chosen: &mut Vec<T>,
    all: impl IntoIterator<Item = (T, String)>,
    lang: Language,
) {
    let title = condition_name(condition, lang);
    ui.label(title);
    ui.horizontal_wrapped(|ui| {
        for (option, name) in all {
            let mut on = chosen.contains(&option);
            let response = ui.checkbox(&mut on, &name);
            if response.changed() {
                chosen.retain(|other| *other != option);
                if on {
                    chosen.push(option);
                }
            }
            a11y::named_with(response, || format!("{title}: {name}"));
        }
    });
}

/// Lista wpisana po przecinku, spacji albo średniku.
pub(crate) fn parse_list(text: &str) -> Vec<String> {
    let mut list: Vec<String> = Vec::new();
    for item in text.split(|c: char| c == ',' || c == ';' || c.is_whitespace()) {
        let item = item.to_uppercase();
        if !item.is_empty() && !list.contains(&item) {
            list.push(item);
        }
    }
    list
}

/// Pole z listą znaków. `draft` trzyma tekst w trakcie pisania, a lista reguły ma pierwszeństwo,
/// gdy zmieni się poza polem (inna reguła).
fn call_list(
    ui: &mut egui::Ui,
    condition: Condition,
    draft: &mut String,
    list: &mut Vec<String>,
    lang: Language,
) {
    if parse_list(draft) != *list {
        *draft = list.join(", ");
    }
    let label = ui.label(condition_name(condition, lang));
    let edit = egui::TextEdit::singleline(draft)
        .id_salt(("alert_calls", condition as u8))
        .hint_text(crate::core::i18n::example("3Y0J, VP8*, */P", lang))
        .desired_width(FIELD_WIDTH);
    if a11y::labelled(ui.add(edit), &label).changed() {
        *list = parse_list(draft);
    }
}

/// Pole z liczbą, które można wyłączyć.
fn optional_number(
    ui: &mut egui::Ui,
    condition: Condition,
    value: &mut Option<u32>,
    default: u32,
    range: std::ops::RangeInclusive<u32>,
    lang: Language,
) {
    ui.horizontal(|ui| {
        let name = condition_name(condition, lang);
        let mut on = value.is_some();
        if ui.checkbox(&mut on, name).changed() {
            *value = on.then_some(default);
        }
        if let Some(number) = value {
            a11y::named(ui.add(egui::DragValue::new(number).range(range)), name);
        }
    });
}

fn countries(
    ui: &mut egui::Ui,
    draft: &mut String,
    chosen: &mut Vec<u32>,
    prefixes: &PrefixMatcher,
    lang: Language,
) {
    let palette = ui.palette();
    let label = ui.label(condition_name(Condition::Countries, lang));
    ui.horizontal_wrapped(|ui| {
        let name = |dxcc: u32| {
            prefixes
                .country_name(dxcc)
                .unwrap_or_else(|| format!("DXCC {dxcc}"))
        };
        let mut removed = None;
        for dxcc in chosen.iter().copied() {
            let name = name(dxcc);
            let remove = ui.button(format!("{name} ✕"));
            let remove = a11y::named_with(remove, || {
                Msg::new(key::ALERTS_COUNTRY_REMOVE)
                    .arg("name", &name)
                    .text(lang)
            });
            if remove.clicked() {
                removed = Some(dxcc);
            }
        }
        chosen.retain(|dxcc| Some(*dxcc) != removed);
    });
    ui.horizontal(|ui| {
        let edit = egui::TextEdit::singleline(draft)
            .id_salt("alert_country")
            .char_limit(MAX_TEXT_CHARS)
            .hint_text(crate::core::i18n::example("JA, VP8", lang))
            .desired_width(120.0);
        let edit = a11y::labelled(ui.add(edit), &label);
        let entered = edit.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
        let found = prefixes.lookup(draft.trim()).filter(|info| info.dxcc > 0);
        let add = tr(key::ALERTS_COUNTRY_ADD, lang);
        let button = ui.add_enabled(found.is_some(), egui::Button::new(add));
        match found {
            Some(info) if button.clicked() || entered => {
                if !chosen.contains(&info.dxcc) {
                    chosen.push(info.dxcc);
                }
                draft.clear();
            }
            Some(info) => {
                ui.colored_label(palette.text_muted, info.country);
            }
            None if !draft.trim().is_empty() => {
                ui.colored_label(palette.warning, tr(key::CLUSTER_WHY_NO_COUNTRY, lang));
            }
            None => {}
        }
    });
}

fn continent_options() -> impl Iterator<Item = (Continent, String)> {
    let all = Continent::ALL.into_iter();
    all.map(|continent| (continent, continent.code().to_string()))
}

/// Sekcja, otwarta na początku, gdy reguła ma w niej jakiś warunek.
fn section(
    ui: &mut egui::Ui,
    rule: &mut AlertRule,
    (title, conditions): (Key, &[Condition]),
    lang: Language,
    body: impl FnOnce(&mut egui::Ui, &mut AlertConditions),
) {
    let mut set = conditions
        .iter()
        .filter(|condition| condition.is_set(&rule.when));
    let open = set.next().is_some();
    egui::CollapsingHeader::new(tr(title, lang))
        .id_salt((rule.id, title.as_str()))
        .default_open(open)
        .show(ui, |ui| body(ui, &mut rule.when));
}

fn render_conditions(
    ui: &mut egui::Ui,
    rule: &mut AlertRule,
    drafts: &mut RuleDrafts,
    prefixes: &PrefixMatcher,
    lang: Language,
) {
    hint(ui, key::ALERTS_CONDITIONS_HINT, lang);
    let status = (
        key::ALERTS_SECTION_STATUS,
        &[Condition::Need, Condition::Contest][..],
    );
    section(ui, rule, status, lang, |ui, when| {
        let needs = SpotNeed::ALL.map(|need| (need, SpotBadgeKind::from(need).label(lang)));
        options(ui, Condition::Need, &mut when.needs, needs, lang);
        let contest = ContestNeed::ALL.map(|need| {
            let mark = SpotMark::Contest { need, atno: false };
            (need, mark.label(lang))
        });
        options(ui, Condition::Contest, &mut when.contest, contest, lang);
        hint(ui, key::ALERTS_CONTEST_HINT, lang);
    });
    let station = (
        key::ALERTS_SECTION_STATION,
        &[
            Condition::Calls,
            Condition::ExcludedCalls,
            Condition::Countries,
            Condition::Continents,
            Condition::Lotw,
            Condition::EqslAg,
            Condition::OwnCall,
            Condition::CallsMe,
        ][..],
    );
    section(ui, rule, station, lang, |ui, when| {
        let drafted = &mut drafts.calls;
        call_list(ui, Condition::Calls, drafted, &mut when.calls, lang);
        let drafted = &mut drafts.excluded;
        let excluded = &mut when.excluded_calls;
        call_list(ui, Condition::ExcludedCalls, drafted, excluded, lang);
        hint(ui, key::ALERTS_CALLS_HINT, lang);
        let chosen = &mut when.countries;
        countries(ui, &mut drafts.country, chosen, prefixes, lang);
        let chosen = &mut when.continents;
        options(ui, Condition::Continents, chosen, continent_options(), lang);
        ui.horizontal(|ui| {
            let name = condition_name(Condition::Lotw, lang);
            let mut on = when.lotw.is_some();
            if ui.checkbox(&mut on, name).changed() {
                when.lotw = on.then_some(LotwCondition {
                    max_days: 365,
                    base_call: false,
                });
            }
            if let Some(lotw) = &mut when.lotw {
                let days = egui::DragValue::new(&mut lotw.max_days).range(1..=36_500);
                a11y::named(ui.add(days), name);
            }
        });
        if let Some(lotw) = &mut when.lotw {
            ui.checkbox(&mut lotw.base_call, tr(key::ALERTS_LOTW_BASE_CALL, lang));
        }
        let mut on = when.eqsl_ag.is_some();
        let name = condition_name(Condition::EqslAg, lang);
        if ui.checkbox(&mut on, name).changed() {
            when.eqsl_ag = on.then(AgCondition::default);
        }
        if let Some(ag) = &mut when.eqsl_ag {
            ui.checkbox(&mut ag.base_call, tr(key::ALERTS_AG_BASE_CALL, lang));
        }
        ui.checkbox(&mut when.own_call, condition_name(Condition::OwnCall, lang));
        ui.checkbox(&mut when.calls_me, condition_name(Condition::CallsMe, lang));
        if when.calls_me {
            hint(ui, key::ALERTS_CALLS_ME_HINT, lang);
        }
    });
    let band = (
        key::ALERTS_SECTION_BAND,
        &[Condition::Bands, Condition::Modes][..],
    );
    section(ui, rule, band, lang, |ui, when| {
        let title = condition_name(Condition::Bands, lang);
        ui.label(title);
        ui.horizontal_wrapped(|ui| {
            for band in crate::core::bandplan::AMATEUR_BANDS {
                let is_band = |other: &String| other.eq_ignore_ascii_case(band.name);
                let mut on = when.bands.iter().any(is_band);
                let response = ui.checkbox(&mut on, band.name);
                if response.changed() {
                    when.bands.retain(|other| !is_band(other));
                    if on {
                        when.bands.push(band.name.to_string());
                    }
                }
                a11y::named_with(response, || format!("{title}: {}", band.name));
            }
        });
        let modes = [
            (SpotCategory::Cw, "CW"),
            (SpotCategory::Phone, tr(key::CLUSTER_WHY_PHONE, lang)),
            (SpotCategory::Digital, tr(key::CLUSTER_WHY_DIGITAL, lang)),
        ]
        .map(|(mode, name)| (mode, name.to_string()));
        options(ui, Condition::Modes, &mut when.modes, modes, lang);
    });
    let source = (
        key::ALERTS_SECTION_SOURCE,
        &[
            Condition::Sources,
            Condition::HumansOnly,
            Condition::MinReports,
            Condition::SpotterContinents,
            Condition::SkimmerDistance,
            Condition::Comment,
            Condition::Awards,
        ][..],
    );
    section(ui, rule, source, lang, |ui, when| {
        let sources = [
            (SpotSource::Telnet, key::ALERTS_SOURCE_CLUSTER),
            (SpotSource::Rbn, key::ALERTS_SOURCE_RBN),
            (SpotSource::Pota, key::ALERTS_SOURCE_POTA),
            (SpotSource::Sota, key::ALERTS_SOURCE_SOTA),
            (SpotSource::Wwff, key::ALERTS_SOURCE_WWFF),
            (SpotSource::Wsjtx, key::ALERTS_SOURCE_WSJTX),
            (SpotSource::Js8Call, key::ALERTS_SOURCE_JS8CALL),
        ]
        .map(|(source, name)| (source, tr(name, lang).to_string()));
        options(ui, Condition::Sources, &mut when.sources, sources, lang);
        hint(ui, key::ALERTS_SOURCES_HINT, lang);
        ui.checkbox(
            &mut when.humans_only,
            condition_name(Condition::HumansOnly, lang),
        );
        let reports = &mut when.min_reports;
        optional_number(ui, Condition::MinReports, reports, 2, 2..=50, lang);
        let chosen = &mut when.spotter_continents;
        let spotter = Condition::SpotterContinents;
        options(ui, spotter, chosen, continent_options(), lang);
        let km = &mut when.max_skimmer_km;
        optional_number(ui, Condition::SkimmerDistance, km, 1500, 50..=20_000, lang);
        let label = ui.label(condition_name(Condition::Comment, lang));
        let comment = egui::TextEdit::singleline(&mut when.comment)
            .id_salt("alert_comment")
            .char_limit(MAX_TEXT_CHARS)
            .desired_width(FIELD_WIDTH);
        a11y::labelled(ui.add(comment), &label);
        let programs = AwardProgram::ALL.map(|program| (program, program.label().to_string()));
        options(ui, Condition::Awards, &mut when.awards, programs, lang);
    });
}

/// Dymek, dźwięk i powtórki. Zwraca dźwięk do odsłuchania.
fn render_action(
    ui: &mut egui::Ui,
    action: &mut AlertAction,
    transmitting: bool,
    lang: Language,
) -> Option<AlertSound> {
    ui.strong(tr(key::ALERTS_SECTION_ACTION, lang));
    ui.checkbox(&mut action.toast, tr(key::ALERTS_ACTION_TOAST, lang));
    let mut play = false;
    ui.horizontal(|ui| {
        let label = ui.label(tr(key::ALERTS_ACTION_SOUND, lang));
        let combo = egui::ComboBox::from_id_salt("alert_sound")
            .selected_text(sound_name(action.sound, lang))
            .width(180.0)
            .show_ui(ui, |ui| {
                let sounds = AlertSound::ALL.into_iter().map(Some);
                for sound in std::iter::once(None).chain(sounds) {
                    let name = sound_name(sound, lang);
                    ui.selectable_value(&mut action.sound, sound, name);
                }
            });
        a11y::link_label(&combo.response, &label);
        // Podczas nadawania dźwięk mógłby trafić w eter.
        let ready = action.sound.is_some() && !transmitting;
        let listen = egui::Button::new(format!("▶ {}", tr(key::ALERTS_SOUND_PLAY, lang)));
        play = ui.add_enabled(ready, listen).clicked();
    });
    ui.horizontal(|ui| {
        let label = ui.label(tr(key::ALERTS_ACTION_REPEAT, lang));
        let minutes =
            egui::DragValue::new(&mut action.repeat_minutes).range(0..=MAX_REPEAT_MINUTES);
        a11y::labelled(ui.add(minutes), &label);
    });
    hint(ui, key::ALERTS_ACTION_HINT, lang);
    action.sound.filter(|_| play)
}

/// Pola reguły. Zwraca dźwięk do odsłuchania; zapis reguły należy do okna.
pub(crate) fn render(
    ui: &mut egui::Ui,
    rule: &mut AlertRule,
    drafts: &mut RuleDrafts,
    prefixes: &PrefixMatcher,
    transmitting: bool,
    lang: Language,
) -> Option<AlertSound> {
    ui.horizontal(|ui| {
        let label = ui.label(tr(key::ALERTS_RULE_NAME, lang));
        let default = rule.starter.map_or("", |starter| starter.name(lang));
        let name = egui::TextEdit::singleline(&mut rule.name)
            .id_salt("alert_rule_name")
            .char_limit(MAX_NAME_CHARS)
            .hint_text(default)
            .desired_width(FIELD_WIDTH);
        a11y::labelled(ui.add(name), &label);
    });
    render_conditions(ui, rule, drafts, prefixes, lang);
    ui.add_space(4.0);
    render_action(ui, &mut rule.action, transmitting, lang)
}
