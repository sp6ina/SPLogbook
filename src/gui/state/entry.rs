// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use crate::cluster::award_spots::AwardProgram;
use crate::cluster::spot_awards::{SpotAward, SpotRefs};
use crate::core::awards::{PolishDistrictInfo, QsoAwardStatus};
use crate::core::call_suggestions::Suggestion;
use crate::core::callbook::CallbookData;
use crate::core::clubs::ClubAffiliation;
use crate::core::manual_time::QsoMoment;
use crate::core::prefix::PrefixInfo;
use crate::core::propagation::PropagationForecast;
use crate::core::qso::{QsoRecord, station_mode};
use crate::core::reference::tables::QslManagerRecord;
use crate::core::spot_need::SpotConfirmation;
use crate::core::station::AppConfig;
use crate::core::worked_grid::WorkedGrid;
use crate::gui::state::manual_time::ManualEntry;
use std::time::Instant;

/// Własne referencje stacji logującej — kontekst aktywacji (F-19).
///
/// Osobny typ, a nie dwa luźne pola, aby strony QSO były jawne także w stanie
/// formularza: `MyAwardRefs` opisuje **wyłącznie** stację SPLogbook i nigdy nie
/// jest kopiowany do pól korespondenta.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MyAwardRefs {
    /// Własna referencja SOTA (ADIF `MY_SOTA_REF`).
    pub sota: String,
    /// Własna referencja POTA (ADIF `MY_SIG_INFO`).
    pub pota: String,
    /// Własny obszar WWFF (ADIF `MY_WWFF_REF`).
    pub wwff: String,
}

/// Wartości pól korespondenta wpisane przez program (dziennik, callbook, QRZ/HamQTH)
/// wraz ze znakiem, którego dotyczą.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AutofilledFields {
    callsign: String,
    values: CorrespondentFields,
}

/// Od tego, poza znakiem, pasmem i emisją, zależy status dyplomów.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AssessedAwards {
    pub state: String,
    pub iota: String,
    pub pga: String,
    /// Stan indeksu dziennika: zapis QSO i zmiana dziennika zmieniają to, co jest nowe.
    pub index_stamp: u64,
    pub loaded: bool,
}

/// Stan wyszukiwania danych korespondenta.
#[derive(Debug, Clone, Default)]
pub struct EntryLookupState {
    /// Moment uruchomienia opóźnionego zapytania online.
    pub debounce_until: Option<Instant>,
    /// Pola uzupełnione automatycznie; przy zmianie znaku są czyszczone.
    pub autofilled: AutofilledFields,
    /// Pasmo i emisja, dla których policzono status dyplomów i propagację.
    pub assessed_slot: (String, String),
    /// Pozostałe dane, dla których policzono status dyplomów.
    pub assessed_awards: AssessedAwards,
    /// Ostatnie QSO zapisane w formularzu albo oknie zawodów: znak i częstotliwość (Hz).
    pub last_saved: Option<(String, Option<u64>)>,
    /// Skutek ostatniego polecenia z pola znaku, dla czytnika ekranu.
    pub command_done: String,
    /// Lokator wpisany z klawiatury; lokator z callbooka, spotu ani wtyczki tu nie trafia.
    pub typed_locator: String,
    /// Kod gminy wpisany przez program z nazwy QTH; dalsze pisanie QTH go zmienia albo usuwa.
    pub pga_suggested: String,
    pub polish_district: Option<PolishDistrictInfo>,
    /// Referencje korespondenta z formularza, których nie ma jeszcze w dzienniku.
    pub new_references: Vec<SpotAward>,
    pub clubs: Vec<ClubAffiliation>,
    pub qsl_manager_record: Option<QslManagerRecord>,
    /// Chwila ostatniego QSO zapisanego z czasem ręcznym w tym uruchomieniu programu.
    pub last_manual: Option<QsoMoment>,
    /// Chwila ostatniego QSO zapisanego w formularzu na żywo.
    pub last_typed: Option<QsoMoment>,
    /// Nagranie zapisane przy próbie, którą odrzucono (`F-LOW-13`): dostaje je następna udana.
    pub unsaved_audio: Option<std::path::PathBuf>,
}

/// Pola programów, które mają sens dla części stacji.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProgrammeFields {
    pub rda: String,
    pub dok: String,
    /// Nazwa innego programu (`SIG`).
    pub sig: String,
    /// Numer w tym programie (`SIG_INFO`).
    pub sig_info: String,
}

/// Pola, które program uzupełnia danymi korespondenta.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CorrespondentFields {
    name: String,
    qth: String,
    grid: String,
    pga: String,
    state: String,
    qsl_manager: String,
    /// Referencje ze spotu.
    sota: String,
    pota: String,
    wwff: String,
}

impl CorrespondentFields {
    /// Dane z ostatniej łączności z tą stacją.
    pub fn from_qso(qso: &QsoRecord) -> Self {
        Self {
            name: qso.name.clone().unwrap_or_default(),
            qth: qso.qth.clone().unwrap_or_default(),
            grid: qso.gridsquare.clone().unwrap_or_default(),
            pga: qso.pga_ref.clone().unwrap_or_default(),
            ..Self::default()
        }
    }

    /// Bez pól, których nie ma w Mini HUD: wartość z poprzedniego QSO trafiłaby do nowego, choć
    /// operator nie ma gdzie jej poprawić.
    #[must_use]
    pub fn for_mini_hud(self, operating_bar: bool) -> Self {
        let whole = Self {
            pga: String::new(),
            ..self
        };
        if !operating_bar {
            return whole;
        }
        Self {
            name: String::new(),
            qth: String::new(),
            grid: String::new(),
            ..whole
        }
    }

    /// Sam manager QSL (tabela użytkownika).
    pub fn from_manager(manager: &str) -> Self {
        Self {
            qsl_manager: manager.to_string(),
            ..Self::default()
        }
    }
}

impl From<CallbookData> for CorrespondentFields {
    fn from(data: CallbookData) -> Self {
        Self {
            name: data.name.unwrap_or_default(),
            qth: data.qth.unwrap_or_default(),
            grid: data.gridsquare.unwrap_or_default(),
            pga: String::new(),
            state: data.state.unwrap_or_default(),
            qsl_manager: data.qsl_manager.unwrap_or_default(),
            ..Self::default()
        }
    }
}

/// Jak [`QsoEntryState::autofill`] traktuje pole, które program już wypełnił dla tego znaku.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Autofill {
    /// Uzupełnia tylko puste pola (dziennik ma pierwszeństwo przed callbookiem).
    OnlyEmpty,
    /// Zastępuje też własną, wcześniejszą wartość programu (nowsze dane z serwisu).
    Refresh,
}

/// Podpowiedzi stacji do wpisu w polu znaku.
#[derive(Debug, Clone, Default)]
pub struct CallSuggestions {
    pub list: Vec<Suggestion>,
    /// Pasmo, na którym szukano spotów.
    pub band: String,
}

impl std::ops::Deref for CallSuggestions {
    type Target = [Suggestion];

    fn deref(&self) -> &[Suggestion] {
        &self.list
    }
}

/// Wszystko, od czego zależy siatka „zrobione”.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkedGridKey {
    pub call: String,
    pub band: String,
    pub mode: String,
    pub journal: String,
    pub confirmation: SpotConfirmation,
    pub journal_version: u64,
    /// `None` poza zawodami.
    pub contest_version: Option<u64>,
    pub qsos: usize,
    /// Rośnie także po zmianie samego potwierdzenia.
    pub qsos_version: u64,
}

/// Siatka „zrobione” dla znaku w polu, liczona tylko po zmianie klucza.
#[derive(Debug, Clone, Default)]
pub struct WorkedPanel {
    pub key: Option<WorkedGridKey>,
    pub grid: WorkedGrid,
    /// Komórka (wiersz, kolumna), do której prowadzi `Tab`.
    pub focused: (usize, usize),
    /// Strzałka przeniosła fokus do `focused`.
    pub focus_moved: bool,
}

#[derive(Debug, Clone)]
pub struct QsoEntryState {
    pub callsign: String,
    pub suggestions: CallSuggestions,
    pub band: String,
    pub mode: String,
    pub rst_sent: String,
    pub rst_rcvd: String,
    pub exchange: String,
    pub name: String,
    pub qth: String,
    pub grid: String,
    pub pga: String,
    pub comment: String,
    pub iota: String,
    pub state: String,
    /// Referencja SOTA **korespondenta** (ADIF `SOTA_REF`).
    pub sota: String,
    /// Referencja POTA **korespondenta** (ADIF `SIG_INFO` w kontrakcie POTA).
    pub pota: String,
    /// Obszar WWFF **korespondenta** (ADIF `WWFF_REF`).
    pub wwff: String,
    /// Własne referencje stacji logującej — kontekst bieżącej aktywacji (F-19).
    pub my_refs: MyAwardRefs,
    pub qsl_manager: String,
    /// Rejon RDA, DOK i inny program korespondenta.
    pub programmes: ProgrammeFields,
    pub worked: WorkedPanel,
    pub active_prefix_info: Option<PrefixInfo>,
    pub active_award_status: Option<QsoAwardStatus>,
    pub active_distance_km: f64,
    pub active_bearing_deg: f64,
    pub active_propagation: Option<PropagationForecast>,
    pub past_qsos_for_active_call: Vec<QsoRecord>,
    pub focus_callsign_requested: bool,
    /// Czas ręczny (`2C`); `None`: formularz działa na żywo.
    pub manual: Option<Box<ManualEntry>>,
    /// Wyszukiwanie danych korespondenta dla bieżącego znaku.
    pub lookup: EntryLookupState,
}

impl Default for QsoEntryState {
    fn default() -> Self {
        Self {
            callsign: String::new(),
            suggestions: CallSuggestions::default(),
            band: "20m".to_string(),
            mode: "CW".to_string(),
            rst_sent: "599".to_string(),
            rst_rcvd: "599".to_string(),
            exchange: String::new(),
            name: String::new(),
            qth: String::new(),
            grid: String::new(),
            pga: String::new(),
            comment: String::new(),
            iota: String::new(),
            state: String::new(),
            sota: String::new(),
            pota: String::new(),
            wwff: String::new(),
            my_refs: MyAwardRefs::default(),
            qsl_manager: String::new(),
            programmes: ProgrammeFields::default(),
            worked: WorkedPanel::default(),
            active_prefix_info: None,
            active_award_status: None,
            active_distance_km: 0.0,
            active_bearing_deg: 0.0,
            active_propagation: None,
            past_qsos_for_active_call: Vec::new(),
            focus_callsign_requested: false,
            manual: None,
            lookup: EntryLookupState::default(),
        }
    }
}

impl QsoEntryState {
    /// Czy zapisane QSO ma pasmo i emisję z formularza. Emisje porównuje [`station_mode`], bo
    /// radio, formularz i import nazywają je różnie.
    #[must_use]
    pub fn is_same_slot(&self, q: &QsoRecord) -> bool {
        q.band.eq_ignore_ascii_case(&self.band)
            && station_mode(&q.mode, q.submode.as_deref()) == station_mode(&self.mode, None)
    }

    /// Pasmo pracy na żywo. W trybie ręcznym pasmo formularza należy do zaległego QSO.
    #[must_use]
    pub fn live_band(&self) -> &str {
        self.manual.as_ref().map_or(&self.band, |m| &m.live.band)
    }

    #[must_use]
    pub fn live_mode(&self) -> &str {
        self.manual.as_ref().map_or(&self.mode, |m| &m.live.mode)
    }

    /// Pasmo z radia. W trybie ręcznym czeka na powrót na żywo, a wpis zostaje bez zmian.
    pub fn follow_band(&mut self, band: &str) {
        let live = match &mut self.manual {
            Some(manual) => &mut manual.live.band,
            None => &mut self.band,
        };
        *live = band.to_string();
    }

    /// Emisja z radia; zasada jak w [`Self::follow_band`]. Do formularza trafia emisja z ADIF.
    /// Gdy radio podało samo „dane”, zostaje emisja cyfrowa operatora albo pole jest puste:
    /// program jej nie zgaduje.
    pub fn follow_mode(&mut self, mode: &str) {
        let live = match &mut self.manual {
            Some(manual) => &mut manual.live.mode,
            None => &mut self.mode,
        };
        match crate::core::qso::log_mode_of_radio(mode) {
            Some(log_mode) => *live = log_mode.to_string(),
            None if crate::core::entry_command::is_digital_mode(mode) => *live = mode.to_string(),
            None if crate::core::entry_command::is_digital_mode(live) => {}
            None => live.clear(),
        }
    }

    /// Tworzy stan formularza z kontekstem stacji (F-19).
    ///
    /// Referencja własnej stacji (profil stacji) trafia wyłącznie do pól
    /// **lokalnych** (`my_sota`, `my_pota`), które opisują stronę SPLogbook.
    /// Pola korespondenta (`sota`, `pota`) pozostają puste — wypełnia je spot
    /// cudzego aktywatora albo ręczne wpisanie. Wcześniej referencja własna była
    /// wpisywana do pola korespondenta i eksportowana jako `SOTA_REF`/`POTA_REF`.
    pub fn new(config: &AppConfig) -> Self {
        Self {
            my_refs: MyAwardRefs {
                sota: config.station.sota_ref.clone().unwrap_or_default(),
                pota: config.station.pota_ref.clone().unwrap_or_default(),
                wwff: config.station.wwff_ref.clone().unwrap_or_default(),
            },
            ..Default::default()
        }
    }

    /// Operator zmienił pole lokatora.
    pub fn note_typed_locator(&mut self) {
        self.lookup.typed_locator.clone_from(&self.grid);
    }

    /// Lokator korespondenta, jeżeli w polu jest to, co wpisał operator.
    #[must_use]
    pub fn typed_locator(&self) -> Option<&str> {
        let typed = self.lookup.typed_locator.as_str();
        (!typed.is_empty() && typed == self.grid).then_some(typed)
    }

    /// Po zmianie znaku usuwa dane poprzedniej stacji wpisane przez program.
    /// Pole zmienione przez operatora zostaje.
    pub fn forget_autofill_of_other_call(&mut self, callsign: &str) {
        if self.lookup.autofilled.callsign == callsign {
            return;
        }
        self.lookup.typed_locator.clear();
        let old = std::mem::take(&mut self.lookup.autofilled).values;
        for (field, filled) in [
            (&mut self.name, old.name),
            (&mut self.qth, old.qth),
            (&mut self.grid, old.grid),
            (&mut self.pga, old.pga),
            (&mut self.state, old.state),
            (&mut self.qsl_manager, old.qsl_manager),
            (&mut self.sota, old.sota),
            (&mut self.pota, old.pota),
            (&mut self.wwff, old.wwff),
        ] {
            if !filled.is_empty() && *field == filled {
                field.clear();
            }
        }
        self.lookup.autofilled.callsign = callsign.to_string();
        let mut new = std::mem::take(&mut self.lookup.new_references);
        let left = self.references();
        new.retain(|a| left.contains(&(a.program, a.reference.as_str())));
        self.lookup.new_references = new;
    }

    /// Referencje stacji ze spotu. Znikają po zmianie znaku na inny, a wpisane ręcznie
    /// zostają, jak przy [`Self::autofill`].
    pub fn set_spot_refs(&mut self, callsign: &str, refs: &SpotRefs) {
        self.forget_autofill_of_other_call(callsign);
        let of = |program| refs.first(program).unwrap_or_default().to_string();
        self.pota = of(AwardProgram::Pota);
        self.sota = of(AwardProgram::Sota);
        self.wwff = of(AwardProgram::Wwff);
        let filled = &mut self.lookup.autofilled.values;
        filled.pota.clone_from(&self.pota);
        filled.sota.clone_from(&self.sota);
        filled.wwff.clone_from(&self.wwff);
    }

    /// Referencje korespondenta z formularza; każdy park z listy osobno.
    pub fn references(&self) -> Vec<(AwardProgram, &str)> {
        crate::core::award_refs::split_reference_list(&self.pota)
            .into_iter()
            .map(|park| (AwardProgram::Pota, park))
            .chain([
                (AwardProgram::Sota, self.sota.trim()),
                (AwardProgram::Wwff, self.wwff.trim()),
            ])
            .filter(|(_, reference)| !reference.is_empty())
            .collect()
    }

    /// Usuwa wszystko, co wynikało z kraju poprzedniego znaku.
    pub fn forget_country(&mut self) {
        self.active_prefix_info = None;
        self.lookup.polish_district = None;
        self.active_award_status = None;
        self.active_distance_km = 0.0;
        self.active_bearing_deg = 0.0;
        self.active_propagation = None;
    }

    /// Wpisuje dane stacji `callsign` do pól formularza i zapamiętuje je jako wpisane przez
    /// program (`F-MED-10`).
    ///
    /// Pole puste jest uzupełniane, chyba że program już je wypełnił dla tego znaku — wtedy
    /// wyczyścił je operator i zostaje puste. Pole wypełnione zmienia się tylko przy
    /// [`Autofill::Refresh`] i tylko wtedy, gdy nadal zawiera wartość programu dla tego znaku.
    /// Zwraca `true`, gdy zmienił się lokator.
    pub fn autofill(&mut self, callsign: &str, data: CorrespondentFields, mode: Autofill) -> bool {
        self.forget_autofill_of_other_call(callsign);
        let filled = &mut self.lookup.autofilled.values;
        let write = |field: &mut String, own: &mut String, value: String| {
            let writable = if field.is_empty() {
                own.is_empty()
            } else {
                mode == Autofill::Refresh && field == own
            };
            if !writable || value.trim().is_empty() || *field == value {
                return false;
            }
            field.clone_from(&value);
            *own = value;
            true
        };
        write(&mut self.name, &mut filled.name, data.name);
        write(&mut self.qth, &mut filled.qth, data.qth);
        write(&mut self.pga, &mut filled.pga, data.pga);
        write(&mut self.state, &mut filled.state, data.state);
        write(
            &mut self.qsl_manager,
            &mut filled.qsl_manager,
            data.qsl_manager,
        );
        write(&mut self.grid, &mut filled.grid, data.grid)
    }

    /// Imię, QTH i lokator, które wpisał program, a nie operator.
    #[must_use]
    pub fn filled_by_program(&self) -> [&str; 3] {
        let own = &self.lookup.autofilled.values;
        [&own.name, &own.qth, &own.grid].map(|value| value.trim())
    }

    /// Czyści formularz po zapisaniu QSO.
    ///
    /// Własne referencje (`my_sota`, `my_pota`) **nie** są czyszczone: opisują
    /// bieżącą aktywację i obowiązują dla kolejnych łączności, dopóki operator
    /// ich nie zmieni. Referencje korespondenta są per-QSO i są czyszczone.
    pub fn clear(&mut self) {
        // Data, czas i częstotliwość serii zostają; koniec dotyczył tylko tego QSO.
        if let Some(manual) = &mut self.manual {
            manual.end.clear();
        }
        self.callsign.clear();
        self.suggestions.list.clear();
        self.exchange.clear();
        self.name.clear();
        self.qth.clear();
        self.grid.clear();
        self.pga.clear();
        self.comment.clear();
        self.iota.clear();
        self.state.clear();
        self.sota.clear();
        self.pota.clear();
        self.wwff.clear();
        self.qsl_manager.clear();
        self.programmes = ProgrammeFields::default();
        self.worked = WorkedPanel::default();
        self.active_prefix_info = None;
        self.lookup.polish_district = None;
        self.active_award_status = None;
        self.active_distance_km = 0.0;
        self.active_bearing_deg = 0.0;
        self.active_propagation = None;
        self.past_qsos_for_active_call.clear();
        self.focus_callsign_requested = true;
        // Ostatnie zapisane QSO nie należy do formularza: `SPOT` działa po jego wyczyszczeniu,
        // a czas ręczny zaczyna od jego chwili.
        self.lookup = EntryLookupState {
            last_saved: self.lookup.last_saved.take(),
            last_manual: self.lookup.last_manual,
            last_typed: self.lookup.last_typed,
            ..EntryLookupState::default()
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_matches_initial_values() {
        let state = QsoEntryState::default();
        assert_eq!(state.callsign, "");
        assert_eq!(state.band, "20m");
        assert_eq!(state.mode, "CW");
        assert_eq!(state.rst_sent, "599");
        assert_eq!(state.rst_rcvd, "599");
        assert_eq!(state.exchange, "");
        assert_eq!(state.name, "");
        assert_eq!(state.qth, "");
        assert_eq!(state.grid, "");
        assert_eq!(state.pga, "");
        assert_eq!(state.comment, "");
        assert_eq!(state.iota, "");
        assert_eq!(state.state, "");
        assert_eq!(state.sota, "");
        assert_eq!(state.pota, "");
        assert_eq!(state.my_refs, MyAwardRefs::default());
        assert_eq!(state.qsl_manager, "");
        assert!(state.lookup.qsl_manager_record.is_none());
        assert_eq!(state.suggestions.len(), 0);
        assert_eq!(state.worked.grid.rows.len(), 0);
        assert!(state.active_prefix_info.is_none());
        assert!(state.lookup.polish_district.is_none());
        assert!(state.active_award_status.is_none());
        assert_eq!(state.active_distance_km, 0.0);
        assert_eq!(state.active_bearing_deg, 0.0);
        assert!(state.active_propagation.is_none());
        assert_eq!(state.lookup.clubs.len(), 0);
        assert_eq!(state.past_qsos_for_active_call.len(), 0);
        assert!(!state.focus_callsign_requested);
        assert!(state.lookup.debounce_until.is_none());
    }

    #[test]
    fn new_inherits_own_references_into_the_local_side_only() {
        let mut cfg = AppConfig::default();
        cfg.station.sota_ref = Some("AA/BB-001".to_string());
        cfg.station.pota_ref = Some("XX-0001".to_string());
        cfg.station.wwff_ref = Some("XXFF-0001".to_string());
        let state = QsoEntryState::new(&cfg);
        // F-19: the station profile describes the LOCAL station, so its references
        // may only appear on the local side of the entry state.
        assert_eq!(state.my_refs.sota, "AA/BB-001");
        assert_eq!(state.my_refs.pota, "XX-0001");
        assert_eq!(state.my_refs.wwff, "XXFF-0001");
        assert_eq!(state.wwff, "");
        assert_eq!(state.sota, "");
        assert_eq!(state.pota, "");
    }

    #[test]
    fn clear_keeps_the_activation_context_on_the_local_side() {
        let mut state = QsoEntryState {
            callsign: "TSTREMOTE".to_string(),
            sota: "CC/DD-999".to_string(),
            pota: "YY-9999".to_string(),
            my_refs: MyAwardRefs {
                sota: "AA/BB-001".to_string(),
                pota: "XX-0001".to_string(),
                wwff: "SPFF-0001".to_string(),
            },
            ..Default::default()
        };
        state.clear();
        assert_eq!(state.sota, "", "the correspondent reference is per-QSO");
        assert_eq!(state.pota, "");
        assert_eq!(
            state.my_refs.sota, "AA/BB-001",
            "the activation context persists"
        );
        assert_eq!(state.my_refs.pota, "XX-0001");
        assert_eq!(state.my_refs.wwff, "SPFF-0001");
    }

    #[test]
    fn clear_resets_fields() {
        let mut state = QsoEntryState {
            callsign: "SP6INA".to_string(),
            name: "Mariusz".to_string(),
            grid: "JO81LA".to_string(),
            active_distance_km: 123.4,
            focus_callsign_requested: false,
            ..Default::default()
        };
        state.clear();
        assert_eq!(state.callsign, "");
        assert_eq!(state.name, "");
        assert_eq!(state.grid, "");
        assert_eq!(state.active_distance_km, 0.0);
        assert!(state.focus_callsign_requested);
    }
}
