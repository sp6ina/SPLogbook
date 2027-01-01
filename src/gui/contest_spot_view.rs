// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Statusy zawodów na spotach w interfejsie (`v1.6.0` #1, `1C.3`): podpowiedź „dlaczego”, tabela
//! „dostępne teraz” i lista spotów w oknie zawodów.

use crate::cluster::spot_info::SpotMode;
use crate::cluster::telnet::DxSpot;
use crate::core::contest_rules::credit::{MultKey, MultType};
use crate::core::contest_rules::find_rule;
use crate::core::contest_spot::{
    ContestAssessment, ContestNeed, ContestSnapshot, ContestSpot, NotCounted, PossibleMult,
    Uncertainty,
};
use crate::core::database::LogDatabase;
use crate::core::i18n::{Key, Language, Msg, key, tr};
use crate::core::prefix::PrefixInfo;
use crate::gui::a11y;
use crate::gui::app::SpLogApp;
use crate::gui::cluster_panel::SpotCells;
use crate::gui::spot_alert_window::HiddenByLists;
use crate::gui::spot_status::reason_lines;
use crate::gui::state::cluster::{PreviousExchange, ReceivedExchange};
use crate::gui::state::spot_filter::{ContestFilter, SpotFilter};
use crate::gui::state::spot_mark::{SpotMark, SpotRating};
use crate::gui::theme::ThemeExt;
use eframe::egui;
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, sync_channel};

fn mult_type_name(kind: MultType, lang: Language) -> &'static str {
    tr(
        match kind {
            MultType::Country => key::CONTEST_SPOTS_MULT_COUNTRY,
            MultType::Prefix => key::CONTEST_SPOTS_MULT_PREFIX,
            MultType::CqZone => key::CONTEST_SPOTS_MULT_CQ_ZONE,
            MultType::ItuZone => key::CONTEST_SPOTS_MULT_ITU_ZONE,
            MultType::IaruHq => key::CONTEST_SPOTS_MULT_IARU_HQ,
            MultType::UsStateOrProvince => key::CONTEST_SPOTS_MULT_US_STATE,
            MultType::Voivodeship => key::CONTEST_SPOTS_MULT_VOIVODESHIP,
            MultType::Dok => key::CONTEST_SPOTS_MULT_DOK,
            MultType::LicenceYear => key::CONTEST_SPOTS_MULT_LICENCE_YEAR,
            MultType::SpanishProvince => key::CONTEST_SPOTS_MULT_SPANISH_PROVINCE,
            MultType::Canton => key::CONTEST_SPOTS_MULT_CANTON,
            MultType::Oblast => key::CONTEST_SPOTS_MULT_OBLAST,
        },
        lang,
    )
}

/// Np. „kraj Germany” albo „strefa CQ 14”.
fn mult_text(mult: &MultKey, country: Option<&PrefixInfo>, lang: Language) -> String {
    let value = match (mult.kind, mult.value.strip_prefix("WAE:")) {
        (MultType::Country, Some(wae)) => format!("WAE {wae}"),
        (MultType::Country, None) => {
            country.map_or_else(|| mult.value.clone(), |country| country.country.clone())
        }
        _ => mult.value.clone(),
    };
    format!("{} {value}", mult_type_name(mult.kind, lang))
}

fn possible_text(possible: &PossibleMult, lang: Language) -> String {
    let text = match (possible.why, &possible.guess) {
        (Uncertainty::SeveralZones, _) => key::CONTEST_SPOTS_WHY_SEVERAL_ZONES,
        (Uncertainty::UnknownMode, _) => key::CONTEST_SPOTS_WHY_UNKNOWN_MODE,
        (Uncertainty::ExchangeOnly, Some(_)) => key::CONTEST_SPOTS_WHY_ZONE_GUESS,
        (Uncertainty::ExchangeOnly, None) => key::CONTEST_SPOTS_WHY_EXCHANGE_ONLY,
    };
    Msg::new(text)
        .arg("item", mult_type_name(possible.kind, lang))
        .arg("guess", possible.guess.as_deref().unwrap_or_default())
        .arg("missing", possible.missing.join(", "))
        .text(lang)
}

/// Uzasadnienie statusu zawodów, bez samego statusu.
fn why_lines(
    assessment: &ContestAssessment,
    country: Option<&PrefixInfo>,
    lang: Language,
) -> Vec<String> {
    let mut lines = Vec::new();
    if !assessment.new_mults.is_empty() {
        let items = assessment.new_mults.iter();
        let items: Vec<String> = items.map(|mult| mult_text(mult, country, lang)).collect();
        lines.push(
            Msg::new(key::CONTEST_SPOTS_WHY_NEW)
                .arg("items", items.join(", "))
                .text(lang),
        );
    }
    let possible = assessment.possible.iter();
    lines.extend(possible.map(|possible| possible_text(possible, lang)));
    let reason: Option<Key> = match (assessment.need, assessment.not_counted) {
        (_, Some(NotCounted::Band)) => Some(key::CONTEST_SPOTS_WHY_BAND),
        (_, Some(NotCounted::Mode)) => Some(key::CONTEST_SPOTS_WHY_MODE),
        (_, Some(NotCounted::Station)) => Some(key::CONTEST_SPOTS_WHY_STATION),
        (ContestNeed::Dupe, None) => Some(key::CONTEST_SPOTS_WHY_DUPE),
        (ContestNeed::NewQso, None) if assessment.rules_known => {
            Some(key::CONTEST_SPOTS_WHY_NO_NEW_MULT)
        }
        _ => None,
    };
    lines.extend(reason.map(|reason| tr(reason, lang).to_string()));
    if !assessment.rules_known {
        lines.push(tr(key::CONTEST_SPOTS_WHY_DUPES_ONLY, lang).to_string());
    }
    lines
}

/// Podpowiedź spotu: w zawodach status zawodów z uzasadnieniem i status do dyplomów, poza nimi
/// „dlaczego potrzebna”. Składana tylko przy najechaniu.
pub(crate) fn status_lines(app: &SpLogApp, spot: &DxSpot, rating: SpotRating) -> Vec<String> {
    let mut lines = need_lines(app, spot, rating);
    lines.extend(app.reference_lines(spot));
    lines.extend(app.lotw_line(&spot.dx_call));
    lines.extend(app.ag_line(&spot.dx_call));
    lines
}

fn need_lines(app: &SpLogApp, spot: &DxSpot, rating: SpotRating) -> Vec<String> {
    let lang = app.gui.appearance.language;
    let mut awards = reason_lines(app, spot, rating.assessment);
    let Some(snapshot) = app.contest_spots() else {
        if app.shows_contest_statuses() {
            awards.insert(0, tr(key::CONTEST_SPOTS_LOADING, lang).to_string());
        }
        return awards;
    };
    let country = app.services.prefix_matcher.lookup(&spot.dx_call);
    let mode = app.spot_mode(spot);
    let mode = mode.as_ref().map(SpotMode::log_mode);
    let assessment = assess_contest(snapshot, &spot.dx_call, &spot.band, mode, country.as_ref());
    let need = assessment.need;
    let mut lines = vec![SpotMark::Contest { need, atno: false }.label(lang)];
    lines.extend(why_lines(&assessment, country.as_ref(), lang));
    if !assessment.possible.is_empty()
        && let Some(previous) = app.previous_exchange(&spot.dx_call)
    {
        lines.push(
            Msg::new(key::CONTEST_SPOTS_WHY_PREVIOUS)
                .arg("exchange", previous.exchange)
                .arg("date", previous.date)
                .text(lang),
        );
    }
    if let Some(first) = awards.first_mut() {
        *first = Msg::new(key::CONTEST_SPOTS_WHY_AWARDS)
            .arg("status", first.as_str())
            .text(lang);
    }
    lines.extend(awards);
    lines
}

pub(crate) fn assess_contest(
    snapshot: &ContestSnapshot,
    call: &str,
    band: &str,
    mode: Option<&str>,
    country: Option<&PrefixInfo>,
) -> ContestAssessment {
    snapshot.assess(&ContestSpot {
        call,
        band,
        mode,
        country,
    })
}

/// Ile ostatnich wymian pamiętać naraz.
const MAX_KNOWN_EXCHANGES: usize = 1_000;

/// Stacje pasma dostępne teraz według spotów.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AvailableOnBand {
    pub band: String,
    /// Wszystkie stacje do zrobienia, także mnożniki.
    pub new_qsos: usize,
    pub mults: usize,
    pub possible: usize,
}

impl SpLogApp {
    /// Czy trwa sesja zawodów, a spoty mają pokazywać status zawodów.
    pub(crate) fn shows_contest_statuses(&self) -> bool {
        self.config.cluster_spots.contest_status && self.active_contest_session().is_some()
    }

    /// QSO trwającej sesji zawodów; `None` bez sesji i dopóki nie są wczytane.
    pub(crate) fn contest_session_qsos(&self) -> Option<&Arc<ContestSnapshot>> {
        let session = self.active_contest_session()?;
        let snapshot = self.cluster.contest.session.current()?;
        snapshot.scope().is_of(session).then_some(snapshot)
    }

    /// QSO sesji do statusów spotów; `None` także wtedy, gdy operator wyłączył te statusy.
    pub(crate) fn contest_spots(&self) -> Option<&Arc<ContestSnapshot>> {
        self.contest_session_qsos()
            .filter(|_| self.config.cluster_spots.contest_status)
    }

    /// Czy znak z formularza jest duplikatem w trwających zawodach; `None` — nie ma sesji.
    /// Dopóki QSO sesji nie są wczytane, ostrzeżenia nie ma.
    pub(crate) fn contest_entry_dupe(&self) -> Option<bool> {
        self.active_contest_session()?;
        let entry = &self.entry;
        // Zaległe QSO należy do sesji tylko wtedy, gdy operator to zaznaczył.
        if entry.manual.as_ref().is_some_and(|m| !m.to_contest) {
            return None;
        }
        let dupe = |qsos: &Arc<ContestSnapshot>| {
            qsos.is_dupe(&entry.callsign, &entry.band, Some(&entry.mode))
        };
        Some(self.contest_session_qsos().is_some_and(dupe))
    }

    /// Pasma zawodów trwającej sesji; puste — zawody nie mają listy pasm.
    pub(crate) fn contest_bands(&self) -> Vec<String> {
        let Some(session) = self.active_contest_session() else {
            return Vec::new();
        };
        let name = &session.contest_name;
        let mut custom = self.config.custom_contests.iter();
        if let Some(contest) = custom.find(|contest| contest.name == *name) {
            return contest.bands.clone();
        }
        let bands = find_rule(name).map(|rule| rule.bands).unwrap_or_default();
        bands.iter().map(ToString::to_string).collect()
    }

    /// Liczby do tabeli „dostępne teraz” z ostatniego `refresh_spot_statuses`.
    pub(crate) fn available_in_contest(&self) -> Vec<AvailableOnBand> {
        let mut bands: Vec<AvailableOnBand> = self
            .contest_bands()
            .into_iter()
            .map(|band| AvailableOnBand {
                band,
                new_qsos: 0,
                mults: 0,
                possible: 0,
            })
            .collect();
        if self.contest_spots().is_none() {
            return bands;
        }
        let mut counted = HashSet::new();
        let mut mults = HashSet::new();
        for (spot, rating) in self.cluster.spots.iter().zip(&self.cluster.statuses.list) {
            let Some(need) = rating.contest.filter(|need| need.is_workable()) else {
                continue;
            };
            // Ta sama stacja bywa zgłoszona na kilku częstotliwościach.
            if rating
                .contact
                .is_some_and(|contact| !counted.insert(contact))
            {
                continue;
            }
            let same_band = |row: &&mut AvailableOnBand| row.band.eq_ignore_ascii_case(&spot.band);
            if let Some(row) = bands.iter_mut().find(same_band) {
                row.new_qsos += 1;
                // Ten sam nowy mnożnik daje kilka stacji, a na paśmie zdobyć go można raz.
                let new = rating.mults.into_iter().flatten();
                row.mults += new
                    .filter(|mult| mults.insert((row.band.clone(), *mult)))
                    .count();
                row.possible += usize::from(need == ContestNeed::PossibleMult);
            }
        }
        bands
    }

    /// Pokazuje na listach spotów pasmo `band` i statusy `filter`. Nie stroi radia.
    pub(crate) fn show_contest_spots(&mut self, band: &str, filter: ContestFilter) {
        self.cluster.filter_contest = filter.id().to_string();
        self.cluster.filter_band_selection = band.to_string();
        // Drugi filtr pasma ukryłby wybrane pasmo.
        self.config.cluster_filter_current_band = false;
        self.save_station_config();
    }

    /// Ostatnia wymiana odebrana od stacji `call`, także poza bieżącymi zawodami. Pierwsze
    /// wywołanie zleca odczyt w tle, najwyżej jeden naraz i dla wszystkich czekających znaków;
    /// wynik jest w jednej z następnych klatek.
    pub(super) fn previous_exchange(&self, call: &str) -> Option<ReceivedExchange> {
        let mut state = self.cluster.contest.previous_exchange.borrow_mut();
        let log = (self.active_journal.id.clone(), self.log_view.log_revision);
        if state.log.as_ref() != Some(&log) || state.found.len() > MAX_KNOWN_EXCHANGES {
            *state = PreviousExchange {
                log: Some(log),
                reads: state.reads,
                ..PreviousExchange::default()
            };
        }
        match state.pending.as_ref().map(Receiver::try_recv) {
            Some(Ok(found)) => {
                state.found.extend(found);
                state.pending = None;
            }
            Some(Err(TryRecvError::Disconnected)) => state.pending = None,
            Some(Err(TryRecvError::Empty)) | None => {}
        }
        let call = call.trim().to_ascii_uppercase();
        if let Some(found) = state.found.get(&call) {
            return found.clone();
        }
        state.wanted.insert(call);
        if state.pending.is_none() {
            let (sender, receiver) = sync_channel(1);
            let calls = std::mem::take(&mut state.wanted);
            let journal = self.active_journal.id.clone();
            let (db, wake) = (self.services.db.clone(), self.repaint_waker());
            let worker = std::thread::Builder::new().name("previous-exchange".to_string());
            let spawned = worker.spawn(move || {
                let found = db.read_blocking(move |db| {
                    let read = |db: &LogDatabase, call: &str| {
                        let found = db.last_exchange_from(&journal, call).ok().flatten()?;
                        let (exchange, date) = found;
                        Some(ReceivedExchange { exchange, date })
                    };
                    let found = calls.into_iter().map(|call| (read(db, &call), call));
                    Ok(found.map(|(found, call)| (call, found)).collect())
                });
                if sender.send(found.unwrap_or_default()).is_ok() {
                    wake();
                }
            });
            state.reads += 1;
            state.pending = spawned.is_ok().then_some(receiver);
        }
        None
    }
}

/// Tabela „dostępne teraz”: pasma × (nowe QSO, mnożniki, możliwe mnożniki). Kliknięta liczba
/// ustawia filtr i pasmo list spotów.
pub(crate) fn render_available(app: &mut SpLogApp, ui: &mut egui::Ui) {
    if !app.shows_contest_statuses() {
        return;
    }
    let lang = app.gui.appearance.language;
    let palette = ui.palette();
    ui.label(
        egui::RichText::new(tr(key::CONTEST_SPOTS_AVAILABLE, lang))
            .strong()
            .color(palette.warning),
    )
    .on_hover_text(tr(key::CONTEST_SPOTS_AVAILABLE_HINT, lang));
    if app.contest_spots().is_none() {
        ui.label(tr(key::CONTEST_SPOTS_LOADING, lang));
        return;
    }
    app.refresh_spot_statuses();
    let mut chosen = None;
    egui::Grid::new("contest_available_grid")
        .striped(true)
        .num_columns(4)
        .spacing([12.0, 2.0])
        .show(ui, |ui| {
            let heading = |ui: &mut egui::Ui, title: Key| {
                ui.label(egui::RichText::new(tr(title, lang)).strong())
            };
            heading(ui, key::QSO_BAND);
            heading(ui, key::CONTEST_SPOTS_COL_NEW)
                .on_hover_text(tr(key::CONTEST_SPOTS_COL_NEW_HINT, lang));
            heading(ui, key::CONTEST_SPOTS_COL_MULTS);
            heading(ui, key::CONTEST_SPOTS_COL_POSSIBLE);
            ui.end_row();
            for row in app.available_in_contest() {
                ui.label(egui::RichText::new(&row.band).color(palette.warning));
                for (title, count, filter) in [
                    (
                        key::CONTEST_SPOTS_COL_NEW,
                        row.new_qsos,
                        ContestFilter::HideDone,
                    ),
                    (
                        key::CONTEST_SPOTS_COL_MULTS,
                        row.mults,
                        ContestFilter::Mults,
                    ),
                    (
                        key::CONTEST_SPOTS_COL_POSSIBLE,
                        row.possible,
                        ContestFilter::Mults,
                    ),
                ] {
                    let button = ui.add_enabled(
                        count > 0,
                        egui::Button::new(count.to_string()).small().frame(false),
                    );
                    let button = a11y::named_with(button, || {
                        format!("{}, {}: {count}", row.band, tr(title, lang))
                    });
                    let button = button.on_hover_text(tr(key::CONTEST_SPOTS_AVAILABLE_HINT, lang));
                    if button.clicked() {
                        chosen = Some((row.band.clone(), filter));
                    }
                }
                ui.end_row();
            }
        });
    if let Some((band, filter)) = chosen {
        app.show_contest_spots(&band, filter);
    }
}

/// Lista spotów w oknie zawodów; zwraca spot wybrany do wpisu. W trwającej sesji tylko pasma
/// zawodów, ze statusem zawodów, z filtrem statusu i pasmem jak na liście klastra. Rysowane są
/// tylko widoczne wiersze.
pub(crate) fn render_spot_list(app: &mut SpLogApp, ui: &mut egui::Ui) -> Option<DxSpot> {
    let lang = app.gui.appearance.language;
    let palette = ui.palette();
    let in_contest = app.contest_spots().is_some();
    let bands = app.contest_bands();
    let chosen_band = match app.cluster.filter_band_selection.as_str() {
        "ALL" => None,
        "VFO" => Some(app.entry.live_band().to_string()),
        band => Some(band.to_string()),
    }
    .filter(|_| app.shows_contest_statuses());
    if in_contest {
        app.refresh_spot_statuses();
    }
    let filter = app.active_status_filter();
    let filter = Some(filter).filter(|filter| matches!(filter, SpotFilter::Contest(_)));
    let mut hidden = 0usize;
    let mut hidden_by_lists = HiddenByLists::default();
    let mut rows = Vec::new();
    for (index, spot) in app.cluster.spots.iter().enumerate() {
        if !bands.is_empty() && !bands.iter().any(|b| b.eq_ignore_ascii_case(&spot.band))
            || chosen_band.as_ref().is_some_and(|band| *band != spot.band)
        {
            continue;
        }
        if filter.is_some_and(|filter| !filter.shows(app.listed_rating(index).mark())) {
            hidden += 1;
            continue;
        }
        if hidden_by_lists.hides(app, &spot.dx_call) {
            continue;
        }
        rows.push(index);
    }
    hidden_by_lists.label(ui, lang);
    if hidden > 0 {
        ui.label(
            egui::RichText::new(
                Msg::new(key::CLUSTER_FILTER_STATUS_HIDDEN)
                    .arg("count", hidden)
                    .text(lang),
            )
            .size(11.0)
            .color(palette.warning),
        );
    }
    let mut tune = None;
    ui.spacing_mut().item_spacing.y = 3.0;
    let row_height = ui.spacing().interact_size.y;
    let widths_id = ui.id().with("contest_spots_widths");
    egui::ScrollArea::vertical().max_height(180.0).show_rows(
        ui,
        row_height,
        rows.len() + 1,
        |ui, visible| {
            let mut cells = SpotCells::<5>::load(ui, widths_id);
            egui::Grid::new("contest_spot_grid")
                .striped(true)
                .num_columns(5)
                .start_row(visible.start)
                .spacing([10.0, 3.0])
                .min_row_height(row_height)
                .show(ui, |ui| {
                    if visible.start == 0 {
                        for (column, title) in [
                            key::CLUSTER_DX,
                            key::CLUSTER_FREQ,
                            key::QSO_BAND,
                            key::CLUSTER_COMMENT,
                        ]
                        .into_iter()
                        .enumerate()
                        {
                            cells.show(ui, column, |ui| {
                                ui.label(egui::RichText::new(tr(title, lang)).strong())
                            });
                        }
                        cells.show(ui, 4, |ui| ui.label(""));
                        cells.end_row(ui);
                    }
                    for row in visible.start.max(1)..visible.end {
                        let Some(&index) = rows.get(row - 1) else {
                            continue;
                        };
                        let spot = &app.cluster.spots[index];
                        let rating = app.listed_rating(index);
                        let worked = || app.is_worked_call(&spot.dx_call.to_ascii_uppercase());
                        let (suffix, color, status) = if in_contest {
                            let mark = rating.mark();
                            (mark.suffix(), mark.color(&palette), mark.name(lang))
                        } else if worked() {
                            (" ✔".to_string(), palette.qsl_rcvd, String::new())
                        } else {
                            (String::new(), palette.accent, String::new())
                        };
                        let call = cells.show(ui, 0, |ui| {
                            ui.label(
                                egui::RichText::new(format!("{}{suffix}", spot.dx_call))
                                    .strong()
                                    .color(color),
                            )
                        });
                        if in_contest {
                            a11y::named_with(call, || format!("{}, {status}", spot.dx_call))
                                .on_hover_ui(|ui| {
                                    for line in status_lines(app, spot, rating) {
                                        ui.label(line);
                                    }
                                });
                        }
                        cells.show(ui, 1, |ui| {
                            let frequency = format!("{:.1} kHz", spot.frequency_khz);
                            ui.label(egui::RichText::new(frequency).monospace())
                        });
                        cells.show(ui, 2, |ui| {
                            ui.label(egui::RichText::new(&spot.band).color(palette.warning))
                        });
                        cells.show(ui, 3, |ui| {
                            ui.label(egui::RichText::new(&spot.comment).size(11.0).weak())
                        });
                        let fill = cells.show(ui, 4, |ui| {
                            let text = tr(key::CONTEST_SPOT_FILL_ENTRY, lang);
                            ui.button(egui::RichText::new(text).color(palette.success))
                        });
                        if fill.clicked() {
                            tune = Some(spot.clone());
                        }
                        cells.end_row(ui);
                    }
                });
            cells.store(ui);
        },
    );
    tune
}
