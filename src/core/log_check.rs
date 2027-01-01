// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! „Kontrola dziennika”: jakie usterki mają zapisane QSO i na co można je poprawić.
//!
//! Program niczego nie poprawia sam. Kontrola liczy grupy i pamięta skrót każdego QSO
//! ([`fingerprint`]); naprawa zmienia tylko QSO, które operator zaznaczył i które od tego czasu
//! są takie same. Nieprawdziwa częstotliwość jest usuwana, nigdy zamieniana na inną.

use crate::core::awards::AwardsEngine;
use crate::core::bandplan::{get_band_by_freq, get_band_by_name};
use crate::core::contest_multipliers::is_outside_countries;
use crate::core::database::Journal;
use crate::core::geo::locator_to_coordinates;
use crate::core::own_station::own_call;
use crate::core::prefix::{PrefixInfo, PrefixMatcher};
use crate::core::qso::{QsoIssue, QsoRecord};
use crate::core::upload_state::upload_status;
use std::collections::HashSet;
use std::hash::Hasher;

/// Częstotliwość, którą wersje do `1.4` wpisywały, gdy nie znały prawdziwej (`V150-L8`).
pub const INVENTED_MHZ: f64 = 14.025;

/// Rodzaj usterki; jedno QSO może być w kilku grupach.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Fault {
    /// `14.025 MHz` w innym paśmie niż 20 m: na pewno wpisana przez program.
    InventedOtherBand,
    /// `14.025 MHz` na 20 m, ale nie na CW: może być prawdziwa.
    InventedOtherMode,
    /// `14.025 MHz` na 20 m na CW: nie do odróżnienia od prawdziwej.
    InventedPossible,
    /// Inna częstotliwość spoza wpisanego pasma.
    OutsideBand,
    PaperConfirmation,
    LotwConfirmation,
    EqslConfirmation,
    NoOwnCall,
    NoOperator,
    NoOwnGrid,
    NoOwnPga,
    /// Brak pasma albo nazwa, której program nie zna.
    NoBand,
    NoMode,
    BadDate,
    /// JS8 z raportem `+0` w obie strony (`V160-L18`).
    Js8Report,
    /// Stacja `/MM` albo `/AM` z krajem swojego znaku: wersje do `1.5` wpisywały go same (`B9`).
    HomeCountry,
}

impl Fault {
    pub const ALL: [Self; 16] = [
        Self::InventedOtherBand,
        Self::InventedOtherMode,
        Self::InventedPossible,
        Self::OutsideBand,
        Self::PaperConfirmation,
        Self::LotwConfirmation,
        Self::EqslConfirmation,
        Self::NoOwnCall,
        Self::NoOperator,
        Self::NoOwnGrid,
        Self::NoOwnPga,
        Self::NoBand,
        Self::NoMode,
        Self::BadDate,
        Self::Js8Report,
        Self::HomeCountry,
    ];

    /// Naprawa zaznaczona od razu: wynik jest pewny.
    #[must_use]
    pub const fn is_certain(self) -> bool {
        matches!(self, Self::InventedOtherBand) || self.is_confirmation()
    }

    #[must_use]
    pub const fn is_confirmation(self) -> bool {
        matches!(
            self,
            Self::PaperConfirmation | Self::LotwConfirmation | Self::EqslConfirmation
        )
    }

    /// Program nie wie, jaka wartość jest prawdziwa; QSO poprawia operator.
    #[must_use]
    pub const fn only_by_hand(self) -> bool {
        matches!(
            self,
            Self::InventedPossible | Self::NoBand | Self::NoMode | Self::BadDate | Self::Js8Report
        )
    }

    const fn bit(self) -> u32 {
        1 << self as u32
    }
}

/// Dane stacji z dziennika, którymi można uzupełnić puste pola.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OwnValues {
    pub call: String,
    pub operator: String,
    pub grid: String,
    pub pga: String,
}

impl OwnValues {
    #[must_use]
    pub fn of(journal: &Journal) -> Self {
        let clean = |text: &str| text.trim().to_uppercase();
        Self {
            call: own_call(&journal.station_callsign).unwrap_or_default(),
            // Część osób wpisuje tu imię; `OPERATOR` w ADIF to znak.
            operator: own_call(&journal.operator).unwrap_or_default(),
            grid: Some(clean(&journal.my_gridsquare))
                .filter(|grid| locator_to_coordinates(grid).is_ok())
                .unwrap_or_default(),
            pga: clean(&journal.my_pga),
        }
    }

    /// Wartość dla pola, którego brak zgłasza `fault`.
    #[must_use]
    pub fn value(&self, fault: Fault) -> &str {
        match fault {
            Fault::NoOwnCall => &self.call,
            Fault::NoOperator => &self.operator,
            Fault::NoOwnGrid => &self.grid,
            Fault::NoOwnPga => &self.pga,
            _ => "",
        }
    }
}

/// Co zrobić z jednym QSO: usterki do naprawienia i sposób naprawy częstotliwości.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Repairs(u32);

/// Bit poza [`Fault::ALL`]: pasmo z częstotliwości zamiast usunięcia częstotliwości.
const SET_BAND: u32 = 1 << 31;
/// Strefy QSO nie są strefami kraju znaku, więc nie wpisał ich program.
const KEEP_ZONES: u32 = 1 << 30;

impl Repairs {
    pub fn add(&mut self, fault: Fault, set_band: bool) {
        self.0 |= fault.bit();
        if fault == Fault::OutsideBand && set_band {
            self.0 |= SET_BAND;
        }
    }

    /// [`Fault::HomeCountry`] zostawia strefy: podał je operator albo plik.
    pub const fn keep_zones(&mut self) {
        self.0 |= KEEP_ZONES;
    }

    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    const fn has(self, fault: Fault) -> bool {
        self.0 & fault.bit() != 0
    }

    /// Czy naprawa zmienia treść QSO, a nie tylko potwierdzenia.
    #[must_use]
    pub fn change_content(self) -> bool {
        let mut content = Fault::ALL.into_iter().filter(|f| !f.is_confirmation());
        content.any(|fault| self.has(fault))
    }

    /// Nakłada naprawę na QSO, którego usterki są takie jak przy kontroli.
    pub fn apply(self, qso: &mut QsoRecord, own: &OwnValues) {
        let set_band = self.0 & SET_BAND != 0;
        for fault in Fault::ALL.into_iter().filter(|fault| self.has(*fault)) {
            let value = || Some(own.value(fault).to_string()).filter(|text| !text.is_empty());
            match fault {
                Fault::OutsideBand if set_band => {
                    if let Some(band) = band_of(qso) {
                        qso.band = band.to_string();
                    }
                }
                Fault::InventedOtherBand | Fault::InventedOtherMode | Fault::OutsideBand => {
                    qso.freq = None;
                }
                Fault::PaperConfirmation => qso.qsl_rcvd = "Y".into(),
                Fault::LotwConfirmation => qso.lotw_qsl_rcvd = "Y".into(),
                Fault::EqslConfirmation => qso.eqsl_qsl_rcvd = "Y".into(),
                Fault::NoOwnCall => qso.station_callsign = value(),
                Fault::NoOperator => qso.operator = value(),
                Fault::NoOwnGrid => qso.my_gridsquare = value(),
                Fault::NoOwnPga => {
                    qso.my_sig = value().map(|_| "PGA".to_string());
                    qso.my_sig_info = value();
                }
                Fault::HomeCountry => {
                    (qso.dxcc, qso.country, qso.continent) = (None, None, None);
                    if self.0 & KEEP_ZONES == 0 {
                        (qso.cqz, qso.ituz) = (None, None);
                    }
                }
                _ => {}
            }
        }
    }
}

/// Pasmo, w którym leży częstotliwość QSO.
#[must_use]
pub fn band_of(qso: &QsoRecord) -> Option<&'static str> {
    let mhz = qso.freq.filter(|mhz| mhz.is_finite() && *mhz > 0.0)?;
    get_band_by_freq((mhz * 1_000_000.0).round() as u64).map(|band| band.name)
}

fn blank(value: Option<&str>) -> bool {
    value.is_none_or(|text| text.trim().is_empty())
}

fn frequency_fault(qso: &QsoRecord) -> Option<Fault> {
    let (mhz, band) = (qso.freq?, qso.band.trim());
    if (mhz - INVENTED_MHZ).abs() < 1e-9 && !band.is_empty() {
        return Some(if !band.eq_ignore_ascii_case("20m") {
            Fault::InventedOtherBand
        } else if qso.mode.trim().eq_ignore_ascii_case("CW") {
            Fault::InventedPossible
        } else {
            Fault::InventedOtherMode
        });
    }
    let written = get_band_by_name(band)?;
    (band_of(qso) != Some(written.name)).then_some(Fault::OutsideBand)
}

/// Usterki QSO w kolejności [`Fault::ALL`].
#[must_use]
pub fn faults(qso: &QsoRecord) -> Vec<Fault> {
    // Tylko wartości, które wersje do `1.5` zapisywały z pliku ADIF bez zmian (`V160-L1`).
    let unread = |status: &str| matches!(status.trim(), "V" | "v" | "y");
    let js8 = [Some(qso.mode.as_str()), qso.submode.as_deref()]
        .into_iter()
        .flatten()
        .any(|mode| mode.trim().eq_ignore_ascii_case("JS8"));
    let bad_date = matches!(
        QsoRecord {
            callsign: "SP6AAA".into(),
            band: "20m".into(),
            mode: "CW".into(),
            qso_date: qso.qso_date.clone(),
            time_on: qso.time_on.clone(),
            ..QsoRecord::default()
        }
        .validate(),
        Err(QsoIssue::DateFormat(_) | QsoIssue::DateInvalid(_) | QsoIssue::Time { .. })
    );
    let found = [
        (unread(&qso.qsl_rcvd), Fault::PaperConfirmation),
        (unread(&qso.lotw_qsl_rcvd), Fault::LotwConfirmation),
        (unread(&qso.eqsl_qsl_rcvd), Fault::EqslConfirmation),
        (blank(qso.station_callsign.as_deref()), Fault::NoOwnCall),
        (blank(qso.operator.as_deref()), Fault::NoOperator),
        (blank(qso.my_gridsquare.as_deref()), Fault::NoOwnGrid),
        (
            blank(qso.my_sig.as_deref()) && blank(qso.my_sig_info.as_deref()),
            Fault::NoOwnPga,
        ),
        (get_band_by_name(qso.band.trim()).is_none(), Fault::NoBand),
        (qso.mode.trim().is_empty(), Fault::NoMode),
        (bad_date, Fault::BadDate),
        (
            js8 && qso.rst_sent.trim() == "+0" && qso.rst_rcvd.trim() == "+0",
            Fault::Js8Report,
        ),
    ];
    let rest = found
        .into_iter()
        .filter_map(|(is, fault)| is.then_some(fault));
    frequency_fault(qso).into_iter().chain(rest).collect()
}

/// Kraj, który dla znaku `/MM` albo `/AM` wpisywały wersje do `1.5`: kraj znaku bez dodatków.
/// `None`, gdy QSO go nie ma.
fn home_country(qso: &QsoRecord, countries: &PrefixMatcher) -> Option<PrefixInfo> {
    if !is_outside_countries(&qso.callsign) {
        return None;
    }
    let base = qso.callsign.trim().split('/').next()?;
    let home = countries.lookup(base)?;
    (home.dxcc > 0 && qso.dxcc == Some(home.dxcc)).then_some(home)
}

struct HashText(std::hash::DefaultHasher);

impl std::io::Write for HashText {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.write(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Skrót QSO: inny, gdy od kontroli zmieniło się w nim cokolwiek poza polami dodatkowymi ADIF,
/// których kontrola nie czyta.
#[must_use]
pub fn fingerprint(qso: &QsoRecord) -> u64 {
    let mut hash = HashText(std::hash::DefaultHasher::new());
    let known = QsoRecord {
        extra_fields: Vec::new(),
        ..qso.clone()
    };
    if let Err(e) = serde_json::to_writer(&mut hash, &known) {
        log::error!("fingerprint of QSO {:?}: {e}", qso.id);
    }
    hash.0.finish()
}

/// QSO z co najmniej jedną usterką.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckedQso {
    pub id: i64,
    pub seen: u64,
    pub call: Box<str>,
    pub date: Box<str>,
    pub time: Box<str>,
    pub band: Box<str>,
    pub mode: Box<str>,
    pub freq: Option<f64>,
    /// Pasmo częstotliwości, gdy QSO jest w grupie [`Fault::OutsideBand`].
    pub real_band: Option<&'static str>,
    /// Serwis ma już to QSO.
    pub sent: bool,
    /// Kraj do usunięcia, gdy QSO jest w grupie [`Fault::HomeCountry`].
    pub country: Box<str>,
    /// Strefy inne niż strefy kraju znaku.
    pub own_zones: bool,
}

/// Usterka QSO o numerze `row` w [`LogCheck::rows`].
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub row: u32,
    /// Zapisana wartość, gdy nie widać jej w [`CheckedQso`].
    pub now: Box<str>,
}

/// O ile zmienią się potwierdzone pozycje dyplomu po naprawie wszystkich potwierdzeń.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AwardGain {
    pub award: &'static str,
    pub before: usize,
    pub after: usize,
}

/// Wynik kontroli jednego dziennika.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LogCheck {
    pub journal_id: String,
    pub own: OwnValues,
    /// Ile QSO sprawdzono.
    pub total: usize,
    pub rows: Vec<CheckedQso>,
    groups: [Vec<Found>; Fault::ALL.len()],
    pub gains: Vec<AwardGain>,
}

impl LogCheck {
    #[must_use]
    pub fn group(&self, fault: Fault) -> &[Found] {
        &self.groups[fault as usize]
    }

    /// Czy program ma co wpisać: dziennik bez lokatora nie uzupełni lokatora.
    #[must_use]
    pub fn can_repair(&self, fault: Fault) -> bool {
        let own = matches!(
            fault,
            Fault::NoOwnCall | Fault::NoOperator | Fault::NoOwnGrid | Fault::NoOwnPga
        );
        !(fault.only_by_hand() || own && self.own.value(fault).is_empty())
    }

    /// Wartość przed naprawą i po niej; pusta druga znaczy usunięcie. `None`, gdy tej usterki nie
    /// da się naprawić w ten sposób.
    #[must_use]
    pub fn change(&self, fault: Fault, found: &Found, set_band: bool) -> Option<(String, String)> {
        if !self.can_repair(fault) {
            return None;
        }
        let row = self.rows.get(found.row as usize)?;
        let mhz = || row.freq.map(|mhz| format!("{mhz} MHz")).unwrap_or_default();
        Some(match fault {
            Fault::OutsideBand if set_band => (row.band.to_string(), row.real_band?.to_string()),
            Fault::InventedOtherBand | Fault::InventedOtherMode | Fault::OutsideBand => {
                (mhz(), String::new())
            }
            Fault::HomeCountry => (row.country.to_string(), String::new()),
            fault if fault.is_confirmation() => (found.now.to_string(), "Y".to_string()),
            fault => (String::new(), self.own.value(fault).to_string()),
        })
    }
}

/// Buduje [`LogCheck`] z kolejnych QSO dziennika.
pub struct LogChecker<'a> {
    check: LogCheck,
    countries: &'a PrefixMatcher,
    /// QSO wysłane do serwisów, których oznaczenie jest tylko w polach dodatkowych.
    sent: HashSet<i64>,
    now: AwardsEngine,
    /// Dyplomy po naprawie wszystkich potwierdzeń.
    repaired: AwardsEngine,
}

impl<'a> LogChecker<'a> {
    #[must_use]
    pub fn new(journal: &Journal, countries: &'a PrefixMatcher) -> Self {
        Self {
            countries,
            check: LogCheck {
                journal_id: journal.id.clone(),
                own: OwnValues::of(journal),
                ..LogCheck::default()
            },
            sent: HashSet::new(),
            now: AwardsEngine::for_journal(&journal.id),
            repaired: AwardsEngine::for_journal(&journal.id),
        }
    }

    /// `ids` wysłanych QSO, których [`Self::add`] nie rozpozna, bo dostaje rekord bez pól
    /// dodatkowych.
    pub fn note_sent(&mut self, ids: HashSet<i64>) {
        self.sent = ids;
    }

    pub fn add(&mut self, qso: &QsoRecord) {
        self.check.total += 1;
        let mut faults = faults(qso);
        let home = home_country(qso, self.countries);
        faults.extend(home.as_ref().map(|_| Fault::HomeCountry));
        let mut confirm = Repairs::default();
        for fault in faults.iter().filter(|fault| fault.is_confirmation()) {
            confirm.add(*fault, false);
        }
        if confirm.is_empty() {
            self.repaired.register_qso_record(qso);
        } else {
            let mut after = qso.clone();
            confirm.apply(&mut after, &self.check.own);
            self.repaired.register_qso_record(&after);
        }
        self.now.register_qso_record(qso);
        self.note(qso, &faults, home.as_ref());
    }

    fn note(&mut self, qso: &QsoRecord, faults: &[Fault], home: Option<&PrefixInfo>) {
        let (Some(id), false) = (qso.id, faults.is_empty()) else {
            return;
        };
        let Ok(row) = u32::try_from(self.check.rows.len()) else {
            return;
        };
        let text = |text: &str| Box::from(text.trim());
        self.check.rows.push(CheckedQso {
            id,
            seen: fingerprint(qso),
            call: text(&qso.callsign),
            date: text(&qso.qso_date),
            time: text(&qso.time_on),
            band: text(&qso.band),
            mode: text(&qso.mode),
            freq: qso.freq,
            real_band: band_of(qso).filter(|_| faults.contains(&Fault::OutsideBand)),
            sent: self.sent.contains(&id)
                || crate::core::upload_plan::UploadTarget::ALL
                    .into_iter()
                    .any(|target| upload_status(qso, target) == Some("Y")),
            country: text(home.map_or("", |home| home.country.as_str())),
            own_zones: home.is_some_and(|home| {
                qso.cqz.is_some_and(|zone| zone != home.cqz)
                    || qso.ituz.is_some_and(|zone| zone != home.ituz)
            }),
        });
        for fault in faults {
            let now = match fault {
                Fault::PaperConfirmation => qso.qsl_rcvd.as_str(),
                Fault::LotwConfirmation => &qso.lotw_qsl_rcvd,
                Fault::EqslConfirmation => &qso.eqsl_qsl_rcvd,
                _ => "",
            };
            self.check.groups[*fault as usize].push(Found {
                row,
                now: text(now),
            });
        }
    }

    #[must_use]
    pub fn finish(mut self) -> LogCheck {
        self.check.gains = gains(&self.now, &self.repaired);
        self.check
    }
}

/// Dyplomy, których liczba potwierdzonych pozycji się zmieni.
fn gains(now: &AwardsEngine, repaired: &AwardsEngine) -> Vec<AwardGain> {
    let counts = |engine: &AwardsEngine| {
        [
            ("DXCC", engine.confirmed_dxcc().len()),
            ("WAZ", engine.confirmed_waz().len()),
            ("WAS", engine.confirmed_was().len()),
            ("WAC", engine.confirmed_wac().len()),
            ("WAE", engine.wae_confirmed_count()),
            ("WWFF", engine.confirmed_wwff().len()),
            ("RDA", engine.confirmed_rda().len()),
        ]
    };
    counts(now)
        .into_iter()
        .zip(counts(repaired))
        .filter(|(before, after)| before.1 != after.1)
        .map(|((award, before), (_, after))| AwardGain {
            award,
            before,
            after,
        })
        .collect()
}

#[cfg(test)]
#[path = "log_check_tests.rs"]
mod tests;
