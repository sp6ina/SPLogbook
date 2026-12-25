// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Stan widoku „kto mnie słyszy”. Wiersze są liczone po zmianie danych, a nie w każdej klatce.

use crate::cloud::psk_reporter::{Activity, PskQuery};
use crate::core::feed::FeedError;
use crate::core::hearing::map::{Direction, HeardMark};
use crate::core::hearing::{BandSummary, HeardRow, HeardSet, HeardView};
use crate::gui::state::WorldMapState;

/// Zgłoszenia, lokator stacji i baza prefiksów, z których powstały wiersze.
pub type RowsKey = (u64, String, u64);

#[derive(Default)]
pub struct HearingState {
    pub set: HeardSet,
    /// Zadanie pytające PSK Reporter; tylko przy włączonym odbiorze.
    pub query: Option<PskQuery>,
    pub activity: Option<Activity>,
    /// Kiedy klaster przysłał ostatni spot skimmera, także cudzy.
    pub last_skimmer: Option<i64>,
    /// Kliknięcia „Sprawdź teraz”.
    pub checks: u64,
    pub error: Option<FeedError>,
    /// Znak stacji, którego dotyczą zgłoszenia.
    pub station: String,
    /// Minuta ostatniego usunięcia starych zgłoszeń.
    pub pruned: i64,
    pub view: HeardView,
    pub rows_key: Option<RowsKey>,
    pub rows: Vec<HeardRow>,
    /// Pasma i emisje do filtrów.
    pub band_names: Vec<&'static str>,
    pub modes: Vec<String>,
    /// Widok i minuta, dla których wybrano [`Self::picked`]; `None` = wybierz od nowa.
    pub picked_for: Option<(HeardView, i64)>,
    pub picked: Vec<usize>,
    /// Podsumowanie pasm z okna czasu, bez filtra pasma i emisji.
    pub bands: Vec<BandSummary>,
    pub directions: Vec<Direction>,
    pub marks: Vec<HeardMark>,
    /// Ilu wybranych odbiorców nie ma na mapie, bo ich prefiks jest nieznany.
    pub lost: usize,
    /// Rośnie przy każdym liczeniu wierszy albo wyboru.
    pub version: u64,
    /// Mapa w oknie listy, z własnym przybliżeniem i pamięcią warstw.
    pub map: WorldMapState,
    /// Kierunek zaznaczony w tabeli.
    pub sector: Option<usize>,
    /// Kierunek pod kursorem i klatka okna głównego, w której tam był; po zamknięciu okna sam wygasa.
    pub hovered_sector: Option<(usize, u64)>,
    pub sending: super::psk_sending::PskSendingState,
    pub compare: super::antenna_compare::AntennaCompareState,
}
