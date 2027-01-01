// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use crate::cluster::aggregator::SpotAggregator;
use crate::cluster::award_spots::{AwardProgram, AwardSpotError};
use crate::cluster::spot_awards::SpotAward;
use crate::cluster::telnet::{ClusterEvent, DxSpot};
use crate::core::bandplan::BandPlan;
use crate::core::i18n::{Language, key, tr};
use crate::core::prefix::CountryZones;
use crate::core::spot_need::{NeedRules, SpotNeed};
use crate::gui::state::contest_spots::ContestSpotState;
use crate::gui::state::needed::NeededState;
use crate::gui::state::spot_alerts::SpotAlertState;
use crate::gui::state::spot_mark::SpotRating;
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::sync::mpsc::Receiver;

/// Status spotu na liście i panoramie. Symbol, nazwa i kolor mają tu jedno źródło, wspólne dla
/// tabeli klastra, legendy, podpowiedzi, filtra i panoramy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpotBadgeKind {
    NewDxcc,
    NewBand,
    /// Kraj zrobiony, ale jeszcze nigdy tą emisją.
    NewMode,
    /// Kraj zrobiony na tym paśmie i tą klasą emisji, ale nie razem.
    NewSlot,
    /// Ta stacja jest już w dzienniku na tym paśmie i tą emisją.
    Worked,
    /// Kraj zrobiony, ale bez potwierdzenia (karta albo LoTW) kraju, pasma lub klasy emisji.
    Unconfirmed,
    Standard,
}

impl From<SpotNeed> for SpotBadgeKind {
    fn from(need: SpotNeed) -> Self {
        match need {
            SpotNeed::Atno => Self::NewDxcc,
            SpotNeed::NewBand => Self::NewBand,
            SpotNeed::NewMode => Self::NewMode,
            SpotNeed::NewSlot => Self::NewSlot,
            SpotNeed::Worked => Self::Worked,
            SpotNeed::Unconfirmed => Self::Unconfirmed,
            SpotNeed::Standard => Self::Standard,
        }
    }
}

impl SpotBadgeKind {
    /// Wszystkie statusy w kolejności legendy.
    pub const ALL: [Self; 7] = [
        Self::NewDxcc,
        Self::NewBand,
        Self::NewMode,
        Self::NewSlot,
        Self::Unconfirmed,
        Self::Worked,
        Self::Standard,
    ];

    /// Czy stacja jest potrzebna: nowy kraj, pasmo, emisja albo slot.
    pub const fn is_needed(self) -> bool {
        matches!(
            self,
            Self::NewDxcc | Self::NewBand | Self::NewMode | Self::NewSlot
        )
    }

    /// Ważność na panoramie: mniejsza liczba = pierwszeństwo miejsca i rysowania.
    pub const fn rank(self) -> u8 {
        match self {
            Self::NewDxcc => 0,
            Self::NewBand => 1,
            Self::NewMode => 2,
            Self::NewSlot => 3,
            Self::Unconfirmed => 4,
            Self::Standard => 5,
            Self::Worked => 6,
        }
    }

    /// Pełna nazwa statusu.
    pub fn name(self, lang: Language) -> &'static str {
        tr(
            match self {
                Self::NewDxcc => key::CLUSTER_STATUS_NEW_DXCC,
                Self::NewBand => key::CLUSTER_STATUS_NEW_BAND,
                Self::NewMode => key::CLUSTER_STATUS_NEW_MODE,
                Self::NewSlot => key::CLUSTER_STATUS_NEW_SLOT,
                Self::Worked => key::CLUSTER_STATUS_WORKED,
                Self::Unconfirmed => key::CLUSTER_STATUS_UNCONFIRMED,
                Self::Standard => key::CLUSTER_STATUS_STANDARD,
            },
            lang,
        )
    }

    /// Symbol statusu; zwykły spot nie ma symbolu.
    pub fn symbol(self) -> &'static str {
        self.suffix().trim_start()
    }

    /// Symbol z pełną nazwą, np. „✨ nowe pasmo”.
    pub fn label(self, lang: Language) -> String {
        format!("{} {}", self.symbol(), self.name(lang))
            .trim_start()
            .to_string()
    }

    /// Nazwa odznaki przekazywana pluginom (`on_spot_badge`).
    pub const fn id(self) -> &'static str {
        match self {
            SpotBadgeKind::NewDxcc => "new_dxcc",
            SpotBadgeKind::NewBand => "new_band",
            SpotBadgeKind::NewMode => "new_mode",
            SpotBadgeKind::NewSlot => "new_slot",
            SpotBadgeKind::Worked => "worked",
            SpotBadgeKind::Unconfirmed => "unconfirmed",
            SpotBadgeKind::Standard => "standard",
        }
    }

    pub fn suffix(self) -> &'static str {
        match self {
            SpotBadgeKind::NewDxcc => " ⭐",
            SpotBadgeKind::NewBand => " ✨",
            SpotBadgeKind::NewMode => " ♦",
            SpotBadgeKind::NewSlot => " ◊",
            SpotBadgeKind::Worked => " ✔",
            SpotBadgeKind::Unconfirmed => " ○",
            SpotBadgeKind::Standard => "",
        }
    }

    /// Kolor spotu na panoramie SDR. Nie ma tam osobnych kolorów nowego slotu i braku
    /// potwierdzenia.
    pub const fn sdr_color(self) -> u32 {
        use crate::cluster::spot_info;
        match self {
            Self::NewDxcc => spot_info::SDR_COLOR_NEW_DXCC,
            Self::NewBand => spot_info::SDR_COLOR_NEW_BAND,
            Self::NewMode | Self::NewSlot => spot_info::SDR_COLOR_NEW_MODE,
            Self::Worked => spot_info::SDR_COLOR_WORKED,
            Self::Unconfirmed | Self::Standard => spot_info::SDR_COLOR_OTHER,
        }
    }

    pub fn color(self, palette: &crate::gui::theme::Palette) -> eframe::egui::Color32 {
        match self {
            SpotBadgeKind::NewDxcc => palette.accent_alt,
            SpotBadgeKind::NewBand => palette.success,
            SpotBadgeKind::NewMode => palette.info,
            SpotBadgeKind::NewSlot => palette.series(5),
            SpotBadgeKind::Worked => palette.dupe,
            SpotBadgeKind::Unconfirmed => palette.series(6),
            SpotBadgeKind::Standard => palette.accent,
        }
    }
}

/// Ocena spotu w cache z tym, od czego zależy: krajem i stacją (znak, pasmo i emisja), a w
/// zawodach także `ContestAssessment::depends_on`.
#[derive(Debug, Clone)]
pub struct CachedBadge {
    pub rating: SpotRating,
    pub dxcc: Option<u32>,
    pub station: Option<u64>,
    pub contest_basis: Box<[u64]>,
}

/// Dane, z których policzono oceny w `badge_cache`. Po zmianie dziennika znikają z niego oceny
/// spotów, których zmiana mogła dotyczyć, a po zmianie zasad, plików krajów albo planu pasm —
/// wszystkie.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BadgeBasis {
    /// Wersja migawki „needed” (`NeededState::version`).
    pub version: u64,
    /// Wersja migawki sesji zawodów; `0` — bez statusów zawodów.
    pub contest: u64,
    pub rules: NeedRules,
    /// Wersja plików krajów (`PrefixMatcher::rules_version`).
    pub countries: u64,
    /// Własny plan pasm operatora (wyznacza emisję spotu bez emisji w komentarzu).
    pub bandplan: Option<BandPlan>,
}

/// Ostatnie wymiany odebrane od stacji z listy, według znaku; `None` — takiego QSO nie ma.
pub type FoundExchanges = HashMap<String, Option<ReceivedExchange>>;

/// Ostatnie wymiany odebrane od stacji, czytane z dziennika w tle.
#[derive(Debug, Default)]
pub struct PreviousExchange {
    /// Dziennik i jego rewizja, których dotyczą.
    pub log: Option<(String, u64)>,
    pub found: FoundExchanges,
    /// Znaki do następnego odczytu.
    pub wanted: BTreeSet<String>,
    pub pending: Option<Receiver<FoundExchanges>>,
    /// Liczba rozpoczętych odczytów.
    pub reads: u64,
}

/// Odebrana wymiana i data QSO.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceivedExchange {
    pub exchange: String,
    pub date: String,
}

/// Oceny całej listy spotów, w jej kolejności.
#[derive(Debug, Default)]
pub struct SpotStatuses {
    /// Wersja listy spotów i `badge_epoch`, dla których policzono `list`.
    pub key: Option<(u64, u64)>,
    pub list: Vec<SpotRating>,
    /// Ile razy policzono całą listę (testy i pomiar).
    pub rebuilds: u64,
    /// Ile ocen policzono, zamiast wziąć je z cache (testy i pomiar).
    pub computed: u64,
}

/// Spoty i zapowiedzi pobierane z serwisów programów dyplomowych.
#[derive(Default)]
pub struct AwardFeedState {
    /// Zadanie w tle działające według ustawień spotów.
    pub poller: Option<crate::cluster::award_spots::AwardSpotPoller>,
    /// Ostatni błąd spotów każdej usługi, czyszczony po udanym pobraniu.
    pub errors: Vec<(AwardProgram, AwardSpotError)>,
    /// Zapowiedzi aktywacji WWFF; to nie spoty.
    pub agendas: Arc<Vec<crate::cluster::wwff::Agenda>>,
    /// Referencje spotów listy.
    pub refs: SpotRefList,
}

/// Referencje spotów w kolejności listy: komentarze są czytane raz po zmianie listy albo
/// dziennika, a nie w każdej klatce.
#[derive(Default)]
pub struct SpotRefList {
    /// Wersja listy spotów, dziennika i to, czy dyplomy są wczytane.
    pub key: Option<(u64, u64, bool)>,
    /// Referencje spotu i to, czy każda jest nowa do dyplomu.
    pub list: Vec<Vec<(SpotAward, bool)>>,
}

/// Dane statusów zawodów na spotach.
#[derive(Default)]
pub struct ContestSpotData {
    /// QSO bieżącej sesji zawodów.
    pub session: ContestSpotState,
    /// Strefy krajów i wersja plików krajów, z której pochodzą.
    pub country_zones: (Option<u64>, Arc<CountryZones>),
    /// Co stacja spod wskaźnika podała w poprzednich QSO (podpowiedź „możliwy mnożnik”).
    pub previous_exchange: RefCell<PreviousExchange>,
}

/// Uruchomiony klient klastra.
#[derive(Debug, Default)]
pub struct ClusterSession {
    pub stop_tx: Option<tokio::sync::watch::Sender<bool>>,
    /// Własne spoty do wysłania; wynik wraca zdarzeniem [`ClusterEvent::OwnSpot`].
    pub spot_tx: Option<tokio::sync::mpsc::UnboundedSender<DxSpot>>,
    /// Licznik zdarzeń, które czekają na okno, i pominiętych spotów.
    pub backlog: std::sync::Arc<crate::cluster::telnet::ClusterBacklog>,
}

pub struct ClusterState {
    /// Spoty ze wszystkich źródeł (agregator `v1.6.0` #1): odczyt jak z `[DxSpot]`, a każda
    /// zmiana przez agregator, który pilnuje limitów i podnosi wersję listy
    /// (`spots.version()`, `10B.1b`, `B-14`) — po jej zmianie przebudowuje się indeks pasków
    /// panoramy.
    pub spots: SpotAggregator,
    /// Oceny spotów według skrótu ich danych (znak, częstotliwość, pasmo, komentarz). Jeden
    /// cache dla tabeli, panoramy pasma, panoramy SDR i wtyczek.
    pub badge_cache: HashMap<u64, CachedBadge>,
    pub badge_basis: BadgeBasis,
    /// Rośnie przy każdym usunięciu ocen z `badge_cache`.
    pub badge_epoch: u64,
    /// Oceny wszystkich spotów dla filtra statusu i panoramy.
    pub statuses: SpotStatuses,
    /// Cel ostatniego skoku do potrzebnej stacji: częstotliwość (Hz) i znak.
    pub last_jump: Option<(u64, String)>,
    /// Migawka „needed” aktywnego dziennika do oceny spotów (`v1.6.0` #1, `1C.1`).
    pub needed: NeededState,
    /// Dane statusów zawodów (`v1.6.0` #1, `1C.3`).
    pub contest: ContestSpotData,
    /// Alerty spotów (`v1.6.0` #1, `1D`).
    pub alerts: SpotAlertState,
    pub connected: bool,
    pub connecting: bool,
    pub status_text: String,
    pub show_filter_sidebar: bool,
    pub search_query: String,
    pub filter_band_selection: String,
    pub filter_mode_selection: String,
    /// Filtr statusu w postaci zapisywanej w konfiguracji
    /// ([`crate::gui::state::spot_filter::StatusFilter`]).
    pub filter_status: String,
    /// Filtr statusu w trwających zawodach
    /// ([`crate::gui::state::spot_filter::ContestFilter`]).
    pub filter_contest: String,
    pub filter_source: String,
    pub filter_pota_sota_only: bool,
    pub show_add_cluster_dialog: bool,
    pub new_cluster_name: String,
    pub new_cluster_host: String,
    pub new_cluster_port: u16,
    pub event_rx: Option<std::sync::mpsc::Receiver<ClusterEvent>>,
    pub cmd_tx: Option<tokio::sync::mpsc::UnboundedSender<String>>,
    pub session: ClusterSession,
    /// Rozpoznanie węzła i polecenia spotów skimmerów RBN w bieżącym połączeniu.
    pub skimmer_control: crate::cluster::skimmer_node::SkimmerControl,
    /// F-08: spoty i zapowiedzi serwisów POTA i WWFF.
    pub awards: AwardFeedState,
    /// Lista „Gdzie teraz zawołać?”.
    pub advice: super::call_advice::CallAdviceState,
}

impl ClusterState {
    /// Opróżnia cache ocen; następna klatka policzy je od nowa.
    pub fn clear_badges(&mut self) {
        self.badge_cache.clear();
        self.badge_epoch = self.badge_epoch.wrapping_add(1);
    }
}

impl Default for ClusterState {
    fn default() -> Self {
        Self {
            spots: SpotAggregator::new(),
            badge_cache: HashMap::new(),
            badge_basis: BadgeBasis::default(),
            badge_epoch: 0,
            statuses: SpotStatuses::default(),
            last_jump: None,
            needed: NeededState::default(),
            contest: ContestSpotData::default(),
            alerts: SpotAlertState::default(),
            connected: false,
            connecting: false,
            status_text: String::new(),
            show_filter_sidebar: false,
            search_query: String::new(),
            filter_band_selection: "ALL".to_string(),
            filter_mode_selection: "ALL".to_string(),
            filter_status: "ALL".to_string(),
            filter_contest: "ALL".to_string(),
            filter_source: "ALL".to_string(),
            filter_pota_sota_only: false,
            show_add_cluster_dialog: false,
            new_cluster_name: String::new(),
            new_cluster_host: String::new(),
            new_cluster_port: 7300,
            event_rx: None,
            cmd_tx: None,
            session: ClusterSession::default(),
            skimmer_control: crate::cluster::skimmer_node::SkimmerControl::default(),
            awards: AwardFeedState::default(),
            advice: super::call_advice::CallAdviceState::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cluster_state_default() {
        let state = ClusterState::default();
        assert_eq!(state.spots.len(), 0);
        assert_eq!(state.spots.version(), 0);
        assert!(state.badge_cache.is_empty());
        assert!(!state.connected);
        assert!(!state.connecting);
        assert_eq!(state.status_text, "");
        assert!(!state.show_filter_sidebar);
        assert_eq!(state.search_query, "");
        assert_eq!(state.filter_band_selection, "ALL");
        assert_eq!(state.filter_mode_selection, "ALL");
        assert_eq!(state.filter_status, "ALL");
        assert_eq!(state.filter_source, "ALL");
        assert!(!state.filter_pota_sota_only);
        assert!(!state.show_add_cluster_dialog);
        assert_eq!(state.new_cluster_port, 7300);
        assert!(state.event_rx.is_none());
        assert!(state.session.stop_tx.is_none());
        assert!(state.cmd_tx.is_none());
        assert!(state.needed.snapshot("DEFAULT").is_none());
    }

    /// Nazwy odznak to API pluginów (`on_spot_badge`): dotychczasowe się nie zmieniają.
    #[test]
    fn v160_badge_ids_of_the_plugin_hook() {
        assert_eq!(
            SpotBadgeKind::ALL.map(SpotBadgeKind::id),
            [
                "new_dxcc",
                "new_band",
                "new_mode",
                "new_slot",
                "unconfirmed",
                "worked",
                "standard"
            ]
        );
    }

    /// Każda odznaka ma własny symbol; nowe odznaki mają go we wbudowanych czcionkach, a w każdym
    /// motywie kolor inny niż pozostałe.
    #[test]
    fn v160_new_badges_have_their_own_symbol_and_colour() {
        use eframe::egui;
        for badge in SpotBadgeKind::ALL {
            let same_symbol = SpotBadgeKind::ALL
                .iter()
                .filter(|b| b.suffix() == badge.suffix());
            assert_eq!(same_symbol.count(), 1, "{badge:?}");
        }
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(egui::RawInput::default(), |_| {});
        output.textures_delta.clear();
        let font = egui::FontId::proportional(14.0);
        for badge in [SpotBadgeKind::NewSlot, SpotBadgeKind::Unconfirmed] {
            let known = ctx.fonts_mut(|fonts| fonts.has_glyphs(&font, badge.suffix().trim()));
            assert!(known, "{badge:?} has no glyph");
        }
        for preset in crate::gui::theme::ThemePreset::ALL {
            let palette = preset.palette();
            for badge in [SpotBadgeKind::NewSlot, SpotBadgeKind::Unconfirmed] {
                let same_colour = SpotBadgeKind::ALL
                    .iter()
                    .filter(|b| b.color(&palette) == badge.color(&palette));
                assert_eq!(same_colour.count(), 1, "{badge:?} in {preset:?}");
            }
        }
    }
}
