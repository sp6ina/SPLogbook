// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Stan listy stacji słyszanych przez WSJT-X / JTDX (`v1.6.0` #4, `4A`). Ocena, filtry i
//! kolejność są liczone po zmianie danych, a nie w każdej klatce.

use crate::core::awards::views::SlotStatus;
use crate::core::eqsl_ag::AgMember;
use crate::core::hearing::HeardSource;
use crate::core::lotw_users::LotwUser;
use crate::core::spot_alert::Continent;
use crate::core::worked_squares::Square;
use crate::digital::callers::{Caller, CallerList, Direction};
use crate::digital::callers_view::{CallerSettings, HiddenBy};
use crate::gui::state::spot_mark::SpotRating;
use std::collections::BTreeMap;

/// Gdzie jest stacja względem operatora.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place {
    pub km: f64,
    pub azimuth: f64,
    /// Z lokatora z komunikatu, a nie ze środka kraju.
    pub exact: bool,
}

/// Odbiór sygnału operatora u tej stacji.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HearsMe {
    pub at: i64,
    pub snr_db: Option<i16>,
    pub source: HeardSource,
}

/// Co program wie o stacji.
#[derive(Debug, Clone)]
pub struct CallerInfo {
    pub rating: SpotRating,
    pub country: Option<String>,
    pub continent: Option<Continent>,
    pub place: Option<Place>,
    /// Kwadrat czteroznakowy i jego stan na tym paśmie; `None` w miejscu stanu, gdy dziennik się
    /// jeszcze nie wczytał.
    pub square: Option<(Square, Option<SlotStatus>)>,
    pub lotw: Option<LotwUser>,
    pub eqsl_ag: Option<AgMember>,
    /// Do kogo jest jej CQ.
    pub direction: Direction,
    pub hears_me: Option<HearsMe>,
}

impl Default for CallerInfo {
    fn default() -> Self {
        Self {
            rating: SpotRating::UNKNOWN,
            country: None,
            continent: None,
            place: None,
            square: None,
            lotw: None,
            eqsl_ag: None,
            direction: Direction::ForMe,
            hears_me: None,
        }
    }
}

impl CallerInfo {
    /// Kwadrat, którego operator nie zrobił jeszcze na tym paśmie.
    #[must_use]
    pub fn new_square(&self) -> Option<Square> {
        let (square, status) = self.square?;
        (status == Some(SlotStatus::Needed)).then_some(square)
    }
}

pub type CallerRow = Caller<CallerInfo>;

/// Widok okna WSJT-X.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WsjtxView {
    #[default]
    Stations,
    Queue,
    Decodes,
}

/// Od czego zależą dane stacji: oceny, listy LoTW i eQSL AG oraz własna stacja.
pub type InfoBasis = (u64, u64, u64, String, String);

/// Od czego zależy widok: lista, zgłoszenia własnego sygnału, minuta i ustawienia.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewKey {
    pub list: u64,
    pub hearing: u64,
    pub minute: i64,
    pub settings: CallerSettings,
    pub square: Option<(String, String)>,
}

#[derive(Debug, Default)]
pub struct CallersState {
    pub list: CallerList<CallerInfo>,
    pub view: WsjtxView,
    pub basis: Option<InfoBasis>,
    /// Kiedy ostatnio usuwano stacje, które ucichły.
    pub pruned: i64,
    pub key: Option<ViewKey>,
    /// Kwadrat (`JO81`) albo pole (`JO`) i pasmo wybrane na mapie; do końca pracy programu.
    pub square: Option<(String, String)>,
    /// Pokazywane stacje, już po filtrach i w kolejności.
    pub shown: Vec<CallerRow>,
    pub hidden: BTreeMap<HiddenBy, usize>,
    pub bands: Vec<String>,
    pub programs: Vec<String>,
    /// Miejsce listy w oknie; pod wskaźnikiem lista stoi.
    pub area: Option<eframe::egui::Rect>,
    pub held: bool,
    /// Są nowsze dane, które czekają, aż operator przestanie wskazywać listę.
    pub waiting: bool,
    /// Ustawienia zmienione, a jeszcze niezapisane.
    pub unsaved: bool,
    /// Ile razy ułożono widok.
    pub rebuilds: u64,
}
