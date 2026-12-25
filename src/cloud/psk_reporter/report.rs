// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Które QSO wolno zgłosić do PSK Reporter i kolejka zgłoszeń (`v1.6.0` #3, `3A`).
//!
//! Zgłoszenie mówi „ta stacja słyszała tamtą, tu i wtedy”, więc idzie tylko z QSO zapisanego
//! ręcznie przez operatora, ze znaną częstotliwością i świeżym czasem.

use super::ipfix::{self, Descriptors, Header, SenderRecord, Station};
use crate::core::feed::Moment;
use crate::core::geo::locator_to_coordinates;
use crate::core::qso::QsoRecord;
use crate::core::relay_frequencies::is_relay_frequency;
use crate::core::station::PskSendSettings;
use std::collections::HashMap;
use std::time::Duration;

/// `informationSource`: z dziennika łączności.
const FROM_LOG: u8 = 2;
/// Bit zgłoszenia próbnego.
const TEST_BIT: u8 = 0x80;
/// Najstarsze QSO, które jeszcze jest zgłaszane.
pub const MAX_QSO_AGE_SECS: i64 = 10 * 60;
/// Czas QSO ma dokładność minuty, a zegary lekko się różnią.
const MAX_AHEAD_SECS: i64 = 60;
/// Ta sama stacja na tym samym paśmie najwyżej raz na godzinę.
pub const REPEAT_SECS: u64 = 3600;
/// Pierwsze zgłoszenie czeka co najmniej tyle: w tym czasie operator może poprawić QSO.
pub const FIRST_WAIT_SECS: u64 = 60;
/// Tyle pakietów na początku ma opisy pól, potem raz na godzinę.
const DESCRIPTOR_PACKETS: u32 = 3;
const DESCRIPTOR_SECS: u64 = 3600;
pub const MAX_QUEUE: usize = 200;

/// QSO gotowe do zgłoszenia.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// QSO w dzienniku; po jego zmianie albo usunięciu zgłoszenie jest wycofywane.
    pub qso_id: Option<i64>,
    pub station: Station,
    pub band: String,
    pub record: SenderRecord,
}

/// Dlaczego QSO nie jest zgłaszane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotReported {
    /// Stacja nie ma poprawnego znaku albo lokatora.
    Station,
    Callsign,
    /// Emisja spoza listy albo wyłączona przez operatora.
    Mode,
    /// QSO ma wpisaną łączność przez satelitę, przemiennik albo internet: to nie jest odbiór
    /// sygnału stacji.
    Relayed,
    /// Częstotliwość satelitów albo przemienników. Formularz i okno zawodów nie pytają o rodzaj
    /// łączności, więc tylko ona o nim mówi.
    RelayFrequency,
    /// Czas QSO nieznany, starszy niż [`MAX_QSO_AGE_SECS`] albo z przyszłości.
    Time,
    /// Częstotliwość nieznana albo za duża dla formatu.
    Frequency,
}

/// Nazwa programu w zgłoszeniu; serwis pokazuje ją w statystykach.
pub const SOFTWARE: &str = concat!("SPLogbook ", env!("CARGO_PKG_VERSION"));

/// Stacja zgłaszająca z ustawień; `None`, gdy znak albo lokator nie nadaje się do wysłania.
#[must_use]
pub fn reporting_station(callsign: &str, locator: &str, fine: bool) -> Option<Station> {
    Some(Station {
        callsign: super::query_call(callsign)?,
        locator: locator_text(locator, if fine { 6 } else { 4 })?,
        software: SOFTWARE.to_string(),
    })
}

/// Poprawny lokator skrócony do `length` znaków (krótszy zostaje taki, jaki jest).
fn locator_text(locator: &str, length: usize) -> Option<String> {
    let locator = locator.trim();
    let fits = locator.is_ascii() && locator_to_coordinates(locator).is_ok();
    fits.then(|| locator.chars().take(length).collect())
}

/// Czy operator zgadza się na zgłaszanie emisji `mode` (nazwa `MODE` z ADIF): CW, SSB i AM
/// zawsze, FM, RTTY i PSK po włączeniu.
fn is_allowed(mode: &str, rules: &PskSendSettings) -> bool {
    match mode {
        "CW" | "SSB" | "AM" => true,
        "FM" => rules.fm,
        "RTTY" => rules.rtty,
        "PSK" => rules.psk,
        _ => false,
    }
}

/// Emisja do zgłoszenia. Wstęga z radia (`CW-U`, `FM-N`) to ta sama emisja, a wariant danych
/// (`AM-D`, `DATA-U`) nie jest fonią i nie jest zgłaszany.
fn reported_mode(qso: &QsoRecord, rules: &PskSendSettings) -> Option<String> {
    let mode = crate::core::adif::AdifEngine::base_mode(&qso.mode, qso.submode.as_deref());
    if mode.ends_with("-D") {
        return None;
    }
    let mode = crate::core::qso::station_mode(&mode, None);
    is_allowed(&mode, rules).then_some(mode)
}

/// Czy QSO ma wpisaną łączność przez satelitę, przemiennik albo internet (`PROP_MODE` z ADIF).
fn is_relayed(qso: &QsoRecord) -> bool {
    const RELAYED: [&str; 5] = ["SAT", "RPT", "ECH", "IRL", "INTERNET"];
    let satellite = qso.sat_name.as_deref().unwrap_or_default().trim();
    let path = qso.prop_mode.as_deref().unwrap_or_default().trim();
    !satellite.is_empty() || RELAYED.iter().any(|name| path.eq_ignore_ascii_case(name))
}

/// Zgłoszenie z QSO albo powód, dla którego go nie ma. `typed_locator` to lokator, który
/// operator wpisał sam; lokator z callbooka nie jest zgłaszany.
pub fn report_of(
    qso: &QsoRecord,
    typed_locator: Option<&str>,
    station: Option<Station>,
    rules: &PskSendSettings,
    now: i64,
) -> Result<Report, NotReported> {
    let station = station.ok_or(NotReported::Station)?;
    let callsign = super::query_call(&qso.callsign).ok_or(NotReported::Callsign)?;
    if is_relayed(qso) {
        return Err(NotReported::Relayed);
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let hz = qso.freq.map(|mhz| (mhz * 1_000_000.0).round() as u64);
    // Przed emisją: tego powodu nie usuwa włączenie FM, RTTY ani PSK.
    if hz.is_some_and(is_relay_frequency) {
        return Err(NotReported::RelayFrequency);
    }
    let mode = reported_mode(qso, rules).ok_or(NotReported::Mode)?;
    let at = crate::core::database::schema::chrono_utc(&qso.qso_date, &qso.time_on)
        .filter(|at| (now - MAX_QSO_AGE_SECS..=now + MAX_AHEAD_SECS).contains(at))
        .ok_or(NotReported::Time)?;
    let frequency_hz = hz
        .and_then(|hz| u32::try_from(hz).ok())
        .filter(|hz| *hz > 0)
        .ok_or(NotReported::Frequency)?;
    Ok(Report {
        qso_id: qso.id,
        station,
        band: qso.band.trim().to_lowercase(),
        record: SenderRecord {
            callsign,
            frequency_hz,
            mode,
            information_source: FROM_LOG,
            locator: typed_locator.and_then(|locator| locator_text(locator, 6)),
            at: u32::try_from(at).map_err(|_| NotReported::Time)?,
        },
    })
}

/// Kiedy ostatnio wyszedł opis pól danego rodzaju.
#[derive(Debug, Clone, Copy, Default)]
struct DescriptorUse {
    packets: u32,
    last: Option<Duration>,
}

impl DescriptorUse {
    fn due(self, now: Duration) -> bool {
        self.packets < DESCRIPTOR_PACKETS
            || self
                .last
                .is_none_or(|last| now.saturating_sub(last).as_secs() >= DESCRIPTOR_SECS)
    }

    fn sent(&mut self, now: Duration) {
        self.packets = self.packets.saturating_add(1);
        self.last = Some(now);
    }
}

/// Pakiet gotowy do wysłania.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packet {
    pub bytes: Vec<u8>,
    /// Tyle pierwszych zgłoszeń z kolejki zawiera.
    pub reports: usize,
    descriptors: Descriptors,
}

/// Kolejka zgłoszeń jednej sesji programu.
#[derive(Debug)]
pub struct Reporter {
    session: u32,
    /// Numer pierwszego zgłoszenia w następnym pakiecie: liczy zgłoszenia, nie pakiety.
    sequence: u32,
    queue: Vec<Report>,
    /// Najwcześniejsza wysyłka pierwszego zgłoszenia z kolejki.
    not_before: Duration,
    sent: HashMap<(String, String), Duration>,
    receiver: DescriptorUse,
    plain: DescriptorUse,
    located: DescriptorUse,
}

impl Report {
    /// Czy zgoda operatora nadal obejmuje emisję tego zgłoszenia.
    #[must_use]
    pub fn is_allowed(&self, rules: &PskSendSettings) -> bool {
        rules.enabled && is_allowed(&self.record.mode, rules)
    }
}

impl Reporter {
    #[must_use]
    pub fn new(session: u32) -> Self {
        Self {
            session,
            sequence: 1,
            queue: Vec::new(),
            not_before: Duration::ZERO,
            sent: HashMap::new(),
            receiver: DescriptorUse::default(),
            plain: DescriptorUse::default(),
            located: DescriptorUse::default(),
        }
    }

    #[must_use]
    pub fn queue(&self) -> &[Report] {
        &self.queue
    }

    /// Dopisuje zgłoszenie. Zgłoszenia poprzedniego znaku albo lokatora stacji wypadają, żeby
    /// jeden pakiet nie mieszał dwóch stacji. `false` = powtórka albo pełna kolejka.
    pub fn add(&mut self, report: Report, now: Duration, offset_secs: u64) -> bool {
        self.queue.retain(|other| other.station == report.station);
        let same = |call: &str, band: &str| call == report.record.callsign && band == report.band;
        let sent = self.sent.iter().any(|((call, band), at)| {
            same(call, band) && now.saturating_sub(*at).as_secs() < REPEAT_SECS
        });
        let queued = (self.queue.iter()).any(|r| same(&r.record.callsign, &r.band));
        if sent || queued || self.queue.len() >= MAX_QUEUE {
            return false;
        }
        if self.queue.is_empty() {
            self.not_before = now + Duration::from_secs(FIRST_WAIT_SECS + offset_secs);
        }
        self.queue.push(report);
        true
    }

    /// Wycofuje zgłoszenie QSO, które operator zmienił albo usunął.
    pub fn withdraw(&mut self, qso_id: i64) {
        self.queue.retain(|report| report.qso_id != Some(qso_id));
    }

    /// Wycofuje zgłoszenia emisji, na które operator już się nie zgadza.
    pub fn keep_allowed(&mut self, rules: &PskSendSettings) {
        self.queue.retain(|report| report.is_allowed(rules));
    }

    pub fn clear(&mut self) {
        self.queue.clear();
    }

    /// Za ile sekund kolejka chce wysłać pakiet; `None` = nie ma czego wysyłać.
    #[must_use]
    pub fn wait_secs(&self, now: Duration) -> Option<u64> {
        let left = self.not_before.saturating_sub(now);
        (!self.queue.is_empty()).then(|| left.as_secs() + u64::from(left.subsec_nanos() > 0))
    }

    /// Składa pakiet z początku kolejki. Zgłoszenia, które zdążyły się zestarzeć, wypadają.
    pub fn packet(&mut self, now: Moment) -> Option<Packet> {
        self.queue
            .retain(|report| now.unix - i64::from(report.record.at) <= MAX_QSO_AGE_SECS);
        let station = self.queue.first()?.station.clone();
        let records: Vec<SenderRecord> = self.queue.iter().map(|r| r.record.clone()).collect();
        let has = |located: bool| records.iter().any(|r| r.locator.is_some() == located);
        let descriptors = Descriptors {
            receiver: self.receiver.due(now.mono),
            plain: has(false) && self.plain.due(now.mono),
            located: has(true) && self.located.due(now.mono),
        };
        let (bytes, reports) = ipfix::encode(self.header(now)?, descriptors, &station, &records);
        Some(Packet {
            bytes,
            reports,
            descriptors,
        })
    }

    /// Pakiet wyszedł: zgłoszenia opuszczają kolejkę, numeracja rośnie o ich liczbę.
    pub fn sent(&mut self, packet: &Packet, now: Duration) {
        self.sent
            .retain(|_, at| now.saturating_sub(*at).as_secs() < REPEAT_SECS);
        let count = packet.reports.min(self.queue.len());
        for report in self.queue.drain(..count) {
            self.sent.insert((report.record.callsign, report.band), now);
        }
        self.sequence = self
            .sequence
            .wrapping_add(u32::try_from(packet.reports).unwrap_or(0));
        for (included, using) in [
            (packet.descriptors.receiver, &mut self.receiver),
            (packet.descriptors.plain, &mut self.plain),
            (packet.descriptors.located, &mut self.located),
        ] {
            if included {
                using.sent(now);
            }
        }
    }

    /// Pakiet na port testowy: dane stacji i jeden przykładowy wpis z jej własnym znakiem,
    /// oznaczony jako próba. Nie zawiera żadnego QSO.
    #[must_use]
    pub fn test_packet(&self, station: &Station, now: Moment) -> Option<Vec<u8>> {
        let header = Header {
            sequence: 1,
            ..self.header(now)?
        };
        let example = test_record(station, header.sent_at);
        let descriptors = Descriptors {
            receiver: true,
            plain: true,
            located: false,
        };
        Some(ipfix::encode(header, descriptors, station, &[example]).0)
    }

    fn header(&self, now: Moment) -> Option<Header> {
        Some(Header {
            sent_at: u32::try_from(now.unix).ok()?,
            sequence: self.sequence,
            session: self.session,
        })
    }
}

/// Przykładowy wpis pakietu próbnego.
#[must_use]
pub fn test_record(station: &Station, at: u32) -> SenderRecord {
    SenderRecord {
        callsign: station.callsign.clone(),
        frequency_hz: 14_025_000,
        mode: "CW".to_string(),
        information_source: TEST_BIT | FROM_LOG,
        locator: None,
        at,
    }
}

#[cfg(test)]
#[path = "report_tests.rs"]
mod tests;
