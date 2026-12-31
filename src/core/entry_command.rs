// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Polecenia wpisywane w polu znaku (`v1.6.0`, Bramka `#2`): częstotliwość, pasmo, emisja,
//! split, tryb zawodów, okno spotu i operator przy stacji.
//!
//! Moduł tylko czyta wpis ([`read`]) i układa plan ([`plan`]). Niczego nie wykonuje, więc ten
//! sam plan jest podglądem przed `Enter` i zleceniem dla warstwy GUI.
//!
//! Zasady:
//! * poleceniem jest wyłącznie **cały** wpis — znak, który tylko zaczyna się jak polecenie
//!   (`FT8WW`, `AM3DX`, `2M0ABC`), pozostaje znakiem,
//! * wpis z samych cyfr i znaków `+ - . ,` nigdy nie jest znakiem, także gdy jest błędny,
//! * nic nie jest zgadywane: brak danych albo dwuznaczność daje odmowę z powodem.

use crate::core::awards::views::mode_class;
use crate::core::bandplan::{
    self, BandDefinition, get_band_by_freq, get_band_by_name, same_band_tx, ssb_sideband,
};
use crate::core::contest_session::OperatingMode;

const CW: usize = 0;
const PHONE: usize = 1;

/// Granica zapisu skróconego: mniejsza liczba to najpierw część częstotliwości na bieżącym
/// paśmie (`475` na 80 m), a dopiero potem pasmo poniżej 1 MHz (`475` na 630 m).
const SHORT_BELOW_HZ: u64 = 1_000_000;
const MHZ: u64 = 1_000_000;

/// Emisje cyfrowe przyjmowane jako polecenie.
const DIGITAL_MODES: [&str; 14] = [
    "RTTY", "FT8", "FT4", "PSK31", "PSK63", "PSK125", "JS8", "SSTV", "Q65", "JT65", "FST4",
    "MSK144", "OLIVIA", "VARA",
];

/// Emisja z polecenia.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModeEntry {
    Cw,
    /// Wstęga zależy od pasma.
    Ssb,
    Usb,
    Lsb,
    Am,
    Fm,
    Digital(&'static str),
}

/// Częstotliwość nadawania w splicie.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitEntry {
    /// `SPLIT`: włącza split jak przycisk, bez zmiany częstotliwości.
    On,
    /// `NOSPLIT`.
    Off,
    /// `UP` / `DOWN` bez liczby: odstęp zależy od emisji (znak kierunku).
    Default { up: bool },
    /// `UP 2`, `SPLIT +5` (Hz).
    Offset(i64),
    /// `SPLIT 14205`.
    At(FrequencyEntry),
}

/// Liczba w kHz odczytana dokładnie, w Hz.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrequencyEntry {
    hz: u64,
}

/// Odczytane polecenie.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntryCommand {
    Frequency(FrequencyEntry),
    /// Przesunięcie w Hz od znanej częstotliwości.
    Offset(i64),
    Mode(ModeEntry),
    /// Nazwa pasma z `AMATEUR_BANDS`.
    Band(&'static str),
    Split(SplitEntry),
    Session(OperatingMode),
    Spot(Option<String>),
    SpotMe,
    OperatorOn(String),
    OperatorShow,
    OperatorOff,
    Help,
}

/// Wynik odczytu wpisu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    /// Znak (albo jego początek): polecenia tu nie ma.
    Callsign,
    Command(EntryCommand),
    /// To nie jest znak, ale polecenia też nie da się odczytać.
    Refused(Refusal),
}

/// Powód odmowy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// Liczba w złym zapisie (`14..2`, `+`, więcej niż trzy cyfry po przecinku).
    BadNumber,
    /// Zapis w MHz (`14.025`): pole przyjmuje kHz.
    MegahertzNotation { khz: u64 },
    /// Nieznane słowo po poleceniu (`SPLIT ABC`).
    BadArgument,
    /// To, co podano po `SPOT` albo `OPON`, nie jest znakiem.
    BadCallsign,
    /// Częstotliwość poza pasmami amatorskimi (Hz).
    OutOfBand(u64),
    /// Skrócony zapis nie pasuje do bieżącego pasma.
    NotOnBand(String),
    /// Nadawanie poza pasmem stacji (Hz).
    SplitOutOfBand(u64),
    /// Częstotliwość radia nie jest znana.
    UnknownFrequency,
    /// `UP` bez liczby przy emisji cyfrowej.
    SplitNeedsNumber,
    /// Stacja nadaje.
    Transmitting,
    /// Brak sesji zawodów w tym dzienniku.
    NoSession,
    /// Polecenie dotyczy radia albo bieżącej łączności, a formularz ma czas ręczny.
    ManualTime,
}

/// Stan stacji potrzebny do ułożenia planu.
#[derive(Debug, Clone, Copy, Default)]
pub struct EntryContext<'a> {
    pub band: &'a str,
    pub mode: &'a str,
    /// Tylko częstotliwość znana (z radia albo od operatora).
    pub known_hz: Option<u64>,
    /// Czy radio jest połączone.
    pub radio: bool,
    pub split_on: bool,
    pub transmitting: bool,
    /// Czy bieżący dziennik ma sesję zawodów.
    pub has_session: bool,
    pub station_call: &'a str,
    /// Operator przy stacji; pusty = operator stacji.
    pub operator: &'a str,
    /// Ostatnio zapisane QSO: znak i częstotliwość (Hz), dla `SPOT` bez znaku.
    pub last_qso: Option<(&'a str, Option<u64>)>,
}

/// Emisja dla radia.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RigMode {
    /// Nazwa wspólna dla wszystkich sterowników i szerokość filtra (Hz).
    Named(&'static str, u32),
    /// Dane w górnej wstędze; nazwa zależy od sterownika radia.
    DataUsb,
}

/// Zmiana emisji: nazwa do formularza i ustawienie radia.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModeChange {
    pub form: &'static str,
    pub rig: RigMode,
}

/// Zmiana splitu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitChange {
    Keep,
    Off,
    /// Jak przycisk split: bez zmiany częstotliwości nadawania.
    On,
    /// Nadawanie na podanej częstotliwości (Hz).
    At(u64),
}

/// Strojenie po poleceniu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tuning {
    pub band: &'static str,
    /// `None`: częstotliwość się nie zmienia.
    pub frequency_hz: Option<u64>,
    pub mode: Option<ModeChange>,
    pub split: SplitChange,
}

/// Gotowy plan polecenia.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Plan {
    Tune(Tuning),
    /// Tylko emisja, bez dotykania częstotliwości.
    Mode(ModeChange),
    /// Tylko włączenie albo wyłączenie splitu.
    Split(bool),
    Session(OperatingMode),
    /// Okno wysyłania spotu; samo nic nie wysyła.
    Spot {
        call: String,
        hz: Option<u64>,
    },
    /// Nowy operator przy stacji; `None` = powrót do operatora stacji.
    Operator(Option<String>),
    ShowOperator(String),
    Help,
}

/// Czy wpis nie może być znakiem: jest poleceniem, jego błędnym zapisem albo samą liczbą.
#[must_use]
pub fn is_not_a_callsign(text: &str) -> bool {
    read(text) != Entry::Callsign
}

/// Odczytuje cały wpis z pola znaku.
#[must_use]
pub fn read(text: &str) -> Entry {
    let text = text.trim();
    if text.is_empty() {
        return Entry::Callsign;
    }
    if text
        .bytes()
        .all(|b| b.is_ascii_digit() || b" +-.,".contains(&b))
    {
        return read_number(text);
    }
    // Znaki i niemal wszystkie prefiksy odpadają bez alokacji.
    if text.len() > 40 {
        return Entry::Callsign;
    }
    let upper = text.to_ascii_uppercase();
    let mut words = upper.split_ascii_whitespace();
    let first = words.next().unwrap_or_default();
    let argument = words.next();
    if words.next().is_some() {
        return if takes_argument(first) {
            Entry::Refused(Refusal::BadArgument)
        } else {
            Entry::Callsign
        };
    }
    match argument {
        None => read_word(first).map_or(Entry::Callsign, Entry::Command),
        Some(argument) => read_with_argument(first, argument),
    }
}

fn takes_argument(word: &str) -> bool {
    matches!(word, "UP" | "DOWN" | "DN" | "SPLIT" | "SPOT" | "OPON")
}

fn read_word(word: &str) -> Option<EntryCommand> {
    let mode = |mode| Some(EntryCommand::Mode(mode));
    match word {
        "CW" => return mode(ModeEntry::Cw),
        "SSB" => return mode(ModeEntry::Ssb),
        "USB" => return mode(ModeEntry::Usb),
        "LSB" => return mode(ModeEntry::Lsb),
        "AM" => return mode(ModeEntry::Am),
        "FM" => return mode(ModeEntry::Fm),
        "UP" => return Some(EntryCommand::Split(SplitEntry::Default { up: true })),
        "DOWN" | "DN" => return Some(EntryCommand::Split(SplitEntry::Default { up: false })),
        "SPLIT" => return Some(EntryCommand::Split(SplitEntry::On)),
        "NOSPLIT" => return Some(EntryCommand::Split(SplitEntry::Off)),
        "RUN" => return Some(EntryCommand::Session(OperatingMode::Run)),
        "S&P" | "SP" => return Some(EntryCommand::Session(OperatingMode::SearchAndPounce)),
        "SPOT" => return Some(EntryCommand::Spot(None)),
        "SPOTME" => return Some(EntryCommand::SpotMe),
        "OPON" => return Some(EntryCommand::OperatorShow),
        "OPOFF" => return Some(EntryCommand::OperatorOff),
        "HELP" => return Some(EntryCommand::Help),
        _ => {}
    }
    if let Some(name) = DIGITAL_MODES.iter().find(|name| **name == word) {
        return mode(ModeEntry::Digital(name));
    }
    get_band_by_name(word).map(|band| EntryCommand::Band(band.name))
}

fn read_with_argument(word: &str, argument: &str) -> Entry {
    let split = |entry| Entry::Command(EntryCommand::Split(entry));
    match word {
        "UP" | "DOWN" | "DN" => match parse_khz(argument) {
            Ok(0) | Err(()) => Entry::Refused(Refusal::BadNumber),
            Ok(hz) => split(SplitEntry::Offset(if word == "UP" {
                signed(hz)
            } else {
                -signed(hz)
            })),
        },
        "SPLIT" => match read_number(argument) {
            Entry::Command(EntryCommand::Frequency(entry)) => split(SplitEntry::At(entry)),
            Entry::Command(EntryCommand::Offset(hz)) => split(SplitEntry::Offset(hz)),
            Entry::Refused(refusal) => Entry::Refused(refusal),
            _ => Entry::Refused(Refusal::BadArgument),
        },
        "SPOT" if is_station_call(argument) => {
            Entry::Command(EntryCommand::Spot(Some(argument.to_string())))
        }
        "OPON" if is_station_call(argument) => {
            Entry::Command(EntryCommand::OperatorOn(argument.to_string()))
        }
        "SPOT" | "OPON" => Entry::Refused(Refusal::BadCallsign),
        _ => Entry::Callsign,
    }
}

/// Znak podany jako argument: litery, cyfry i `/`, z co najmniej jedną literą i cyfrą.
pub(crate) fn is_station_call(text: &str) -> bool {
    (3..=20).contains(&text.len())
        && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'/')
        && text.bytes().any(|b| b.is_ascii_digit())
        && text.bytes().any(|b| b.is_ascii_alphabetic())
        && !is_not_a_callsign(text)
}

fn signed(hz: u64) -> i64 {
    i64::try_from(hz).unwrap_or(i64::MAX)
}

/// Wpis z samych cyfr i znaków `+ - . ,`.
fn read_number(text: &str) -> Entry {
    let command = |c| Entry::Command(c);
    let (sign, digits) = match text.as_bytes() {
        [b'+', ..] => (1, &text[1..]),
        [b'-', ..] => (-1, &text[1..]),
        _ => (0, text),
    };
    let Ok(hz) = parse_khz(digits) else {
        return Entry::Refused(Refusal::BadNumber);
    };
    if sign != 0 {
        return if hz == 0 {
            Entry::Refused(Refusal::BadNumber)
        } else {
            command(EntryCommand::Offset(sign * signed(hz)))
        };
    }
    // `14.025` to zapis w MHz. Jako kHz oznaczałby 14 kHz i 25 Hz, więc zamiast zgadywać
    // podpowiadamy zapis w kHz.
    let decimals = digits
        .split_once(['.', ','])
        .map_or(0, |(_, fraction)| fraction.len());
    if decimals == 3 && get_band_by_freq(hz.saturating_mul(1000)).is_some() {
        return Entry::Refused(Refusal::MegahertzNotation { khz: hz });
    }
    command(EntryCommand::Frequency(FrequencyEntry { hz }))
}

/// Liczba w kHz z najwyżej trzema cyframi po kropce albo przecinku, dokładnie w Hz.
fn parse_khz(text: &str) -> Result<u64, ()> {
    let (whole, fraction) = text.split_once(['.', ',']).unwrap_or((text, ""));
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    let bare_point = whole.len() < text.len() && fraction.is_empty();
    if whole.is_empty()
        || whole.len() > 9
        || fraction.len() > 3
        || bare_point
        || !digits(whole)
        || !digits(fraction)
    {
        return Err(());
    }
    let khz: u64 = whole.parse().map_err(|_| ())?;
    let hz: u64 = format!("{fraction:0<3}").parse().map_err(|_| ())?;
    Ok(khz * 1000 + hz)
}

/// `Ctrl+Enter`: sama częstotliwość albo przesunięcie staje się częstotliwością nadawania.
/// Pozostałe polecenia znaczą to samo co przy `Enter`.
#[must_use]
pub fn as_split(command: EntryCommand) -> EntryCommand {
    match command {
        EntryCommand::Frequency(entry) => EntryCommand::Split(SplitEntry::At(entry)),
        EntryCommand::Offset(hz) => EntryCommand::Split(SplitEntry::Offset(hz)),
        other => other,
    }
}

/// Układa plan polecenia albo podaje powód odmowy.
pub fn plan(command: &EntryCommand, ctx: &EntryContext<'_>) -> Result<Plan, Refusal> {
    let radio_command = matches!(
        command,
        EntryCommand::Frequency(_)
            | EntryCommand::Offset(_)
            | EntryCommand::Mode(_)
            | EntryCommand::Band(_)
            | EntryCommand::Split(_)
    );
    if radio_command && ctx.transmitting {
        return Err(Refusal::Transmitting);
    }
    Ok(match command {
        EntryCommand::Frequency(entry) => {
            let hz = resolve(*entry, ctx)?;
            // Nowa częstotliwość to nowa stacja, a stary split nadawałby na poprzedniej.
            let split = if ctx.split_on {
                SplitChange::Off
            } else {
                SplitChange::Keep
            };
            Plan::Tune(tune_to(hz, split, ctx)?)
        }
        EntryCommand::Offset(offset) => {
            let hz = shifted(known(ctx)?, *offset)?;
            Plan::Tune(tune_to(hz, SplitChange::Keep, ctx)?)
        }
        EntryCommand::Band(name) => {
            let band = get_band_by_name(name).ok_or(Refusal::BadArgument)?;
            Plan::Tune(select_band(band, ctx))
        }
        EntryCommand::Mode(mode) => Plan::Mode(mode_change(*mode, ctx)),
        EntryCommand::Split(split) => plan_split(*split, ctx)?,
        EntryCommand::Session(_) if !ctx.has_session => return Err(Refusal::NoSession),
        EntryCommand::Session(mode) => Plan::Session(*mode),
        EntryCommand::Spot(Some(call)) => Plan::Spot {
            call: call.clone(),
            hz: ctx.known_hz,
        },
        EntryCommand::Spot(None) => match ctx.last_qso {
            Some((call, hz)) => Plan::Spot {
                call: call.to_string(),
                hz: hz.or(ctx.known_hz),
            },
            None => Plan::Spot {
                call: String::new(),
                hz: ctx.known_hz,
            },
        },
        EntryCommand::SpotMe => Plan::Spot {
            call: ctx.station_call.trim().to_ascii_uppercase(),
            hz: ctx.known_hz,
        },
        EntryCommand::OperatorOn(call) if call.eq_ignore_ascii_case(ctx.station_call.trim()) => {
            Plan::Operator(None)
        }
        EntryCommand::OperatorOn(call) => Plan::Operator(Some(call.clone())),
        EntryCommand::OperatorOff => Plan::Operator(None),
        EntryCommand::OperatorShow => Plan::ShowOperator(
            if ctx.operator.is_empty() {
                ctx.station_call
            } else {
                ctx.operator
            }
            .to_string(),
        ),
        EntryCommand::Help => Plan::Help,
    })
}

fn known(ctx: &EntryContext<'_>) -> Result<u64, Refusal> {
    ctx.known_hz.ok_or(Refusal::UnknownFrequency)
}

fn shifted(hz: u64, offset: i64) -> Result<u64, Refusal> {
    hz.checked_add_signed(offset).ok_or(Refusal::OutOfBand(0))
}

/// Strojenie na `hz` z właściwą wstęgą fonii po zmianie pasma.
fn tune_to(hz: u64, split: SplitChange, ctx: &EntryContext<'_>) -> Result<Tuning, Refusal> {
    let band = get_band_by_freq(hz).ok_or(Refusal::OutOfBand(hz))?;
    Ok(Tuning {
        band: band.name,
        frequency_hz: Some(hz),
        mode: sideband_after_move(band, hz, ctx),
        split,
    })
}

/// Pasmo jak przycisk w panelu VFO: jego częstotliwość, a bez radia samo pasmo formularza —
/// częstotliwości, której nikt nie ustawił, nie wolno wpisać do QSO.
fn select_band(band: &'static BandDefinition, ctx: &EntryContext<'_>) -> Tuning {
    let hz = bandplan::band_button_hz(band);
    Tuning {
        band: band.name,
        frequency_hz: ctx.radio.then_some(hz),
        mode: sideband_after_move(band, hz, ctx),
        split: if ctx.split_on {
            SplitChange::Off
        } else {
            SplitChange::Keep
        },
    }
}

/// Fonia SSB dostaje wstęgę nowego pasma; na tym samym paśmie i w innych emisjach nic się
/// nie zmienia.
fn sideband_after_move(
    band: &BandDefinition,
    hz: u64,
    ctx: &EntryContext<'_>,
) -> Option<ModeChange> {
    if band.name.eq_ignore_ascii_case(ctx.band.trim()) {
        return None;
    }
    let mode = ctx.mode.trim();
    let named_sideband = mode.eq_ignore_ascii_case("USB") || mode.eq_ignore_ascii_case("LSB");
    if !named_sideband && !mode.eq_ignore_ascii_case("SSB") {
        return None;
    }
    let sideband = ssb_sideband(hz);
    Some(ModeChange {
        form: if named_sideband { sideband } else { "SSB" },
        rig: RigMode::Named(sideband, 2700),
    })
}

fn mode_change(mode: ModeEntry, ctx: &EntryContext<'_>) -> ModeChange {
    let named = |name, width| ModeChange {
        form: name,
        rig: RigMode::Named(name, width),
    };
    match mode {
        ModeEntry::Cw => named("CW", 500),
        ModeEntry::Usb => named("USB", 2700),
        ModeEntry::Lsb => named("LSB", 2700),
        ModeEntry::Am => named("AM", 6000),
        ModeEntry::Fm => named("FM", 12_000),
        ModeEntry::Ssb => {
            let on_band = ctx
                .known_hz
                .filter(|hz| bandplan::freq_mhz_in_band(*hz, ctx.band).is_some());
            let hz = on_band
                .or_else(|| get_band_by_name(ctx.band.trim()).map(|band| band.min_freq_hz))
                .or(ctx.known_hz)
                .unwrap_or(14_000_000);
            ModeChange {
                form: "SSB",
                rig: RigMode::Named(ssb_sideband(hz), 2700),
            }
        }
        ModeEntry::Digital("RTTY") => named("RTTY", 500),
        ModeEntry::Digital(name) => ModeChange {
            form: name,
            rig: RigMode::DataUsb,
        },
    }
}

fn plan_split(split: SplitEntry, ctx: &EntryContext<'_>) -> Result<Plan, Refusal> {
    let tx_hz = match split {
        SplitEntry::On => return Ok(Plan::Split(true)),
        SplitEntry::Off => return Ok(Plan::Split(false)),
        SplitEntry::Default { up } => {
            let khz = match mode_class(ctx.mode) {
                CW => 1,
                PHONE => 5,
                _ => return Err(Refusal::SplitNeedsNumber),
            };
            shifted(known(ctx)?, if up { khz * 1000 } else { -khz * 1000 })?
        }
        SplitEntry::Offset(offset) => shifted(known(ctx)?, offset)?,
        SplitEntry::At(entry) => {
            known(ctx)?;
            resolve(entry, ctx)?
        }
    };
    let rx_hz = known(ctx)?;
    let band = get_band_by_freq(rx_hz).ok_or(Refusal::OutOfBand(rx_hz))?;
    let tx_hz = same_band_tx(rx_hz, tx_hz).ok_or(Refusal::SplitOutOfBand(tx_hz))?;
    Ok(Plan::Tune(Tuning {
        band: band.name,
        frequency_hz: Some(rx_hz),
        mode: None,
        split: SplitChange::At(tx_hz),
    }))
}

/// Pełna częstotliwość z liczby w kHz. Mała liczba to najpierw końcówka na bieżącym paśmie:
/// za MHz pasma (`525` na 80 m = 3525), potem od dolnej krawędzi (`25` na 80 m = 3525).
fn resolve(entry: FrequencyEntry, ctx: &EntryContext<'_>) -> Result<u64, Refusal> {
    let hz = entry.hz;
    let in_band = get_band_by_freq(hz).is_some();
    if hz >= SHORT_BELOW_HZ {
        return if in_band {
            Ok(hz)
        } else {
            Err(Refusal::OutOfBand(hz))
        };
    }
    let band = get_band_by_name(ctx.band.trim());
    if let Some(found) = band.and_then(|band| short_on_band(hz, band, ctx.known_hz)) {
        return Ok(found);
    }
    if in_band && hz > 0 {
        return Ok(hz);
    }
    Err(Refusal::NotOnBand(ctx.band.trim().to_string()))
}

fn short_on_band(short: u64, band: &BandDefinition, known_hz: Option<u64>) -> Option<u64> {
    let range = band.min_freq_hz..=band.max_freq_hz;
    if short == 0 {
        return Some(band.min_freq_hz);
    }
    // Bieżący MHz ma pierwszeństwo: na 29,1 MHz `600` to 29 600, a nie 28 600.
    let current = known_hz.filter(|hz| range.contains(hz)).map(|hz| hz / MHZ);
    current
        .into_iter()
        .chain(band.min_freq_hz / MHZ..=band.max_freq_hz / MHZ)
        .map(|mhz| mhz * MHZ + short)
        .chain(std::iter::once(band.min_freq_hz + short))
        .find(|hz| range.contains(hz))
}

/// Czy to emisja cyfrowa, którą operator podaje z nazwy.
#[must_use]
pub fn is_digital_mode(mode: &str) -> bool {
    DIGITAL_MODES.contains(&mode.trim().to_ascii_uppercase().as_str())
}

/// Czy odczyt emisji radia zmienia formularz. Same „dane” (`DATA-U`, `DIGU`) nie nazywają emisji,
/// więc drugi taki sam odczyt nie kasuje tej, którą podał operator.
#[must_use]
pub fn follows_radio_mode(radio_before: &str, radio_now: &str) -> bool {
    !radio_now.trim().is_empty()
        && (radio_before != radio_now || crate::core::qso::log_mode_of_radio(radio_now).is_some())
}

/// Czy odczyt emisji radia nie przeczy emisji cyfrowej z formularza: radio podaje dane albo
/// nadal tę samą emisję co przedtem.
#[must_use]
pub fn radio_keeps_digital_mode(form: &str, radio_before: &str, radio_now: &str) -> bool {
    let radio = radio_now.trim().to_ascii_uppercase();
    let data = ["DATA", "PKT", "DIG", "PSK"]
        .iter()
        .any(|name| radio.starts_with(name))
        || radio.ends_with("-D");
    is_digital_mode(form) && (data || radio == radio_before.trim().to_ascii_uppercase())
}

/// Częstotliwość w kHz do pokazania: grupy cyfr co trzy, bez zbędnych zer po przecinku.
#[must_use]
pub fn format_khz(hz: u64, decimal_separator: char) -> String {
    let whole = (hz / 1000).to_string();
    let mut out = String::with_capacity(whole.len() + 8);
    for (index, digit) in whole.chars().enumerate() {
        if index > 0 && (whole.len() - index).is_multiple_of(3) {
            out.push('\u{a0}');
        }
        out.push(digit);
    }
    if !hz.is_multiple_of(1000) {
        out.push(decimal_separator);
        out.push_str(format!("{:03}", hz % 1000).trim_end_matches('0'));
    }
    out
}

#[cfg(test)]
#[path = "entry_command_tests.rs"]
mod tests;
