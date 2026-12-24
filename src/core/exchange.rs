// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Parser i walidacja wymiany (exchange) w zawodach krótkofalarskich.
//!
//! Zamiast wolnego tekstu, każda reguła kontestu deklaruje uporządkowaną listę
//! pól wymiany ([`ExchangeField`]). Parser zamienia wpisany przez operatora
//! ciąg znaków (np. `599 001 EU-115`) na ustrukturyzowane pola
//! ([`ParsedExchange`]), które można bezpośrednio przenieść do rekordu QSO
//! oraz zwalidować przed zapisem.

use crate::core::qso::QsoRecord;

/// Składowa wymiany w zawodach. Kolejność pól w regule odpowiada kolejności,
/// w jakiej operator je odbiera/nadaje.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExchangeField {
    /// Raport odbioru: `599`, `59`, `579` (2–3 cyfry).
    Rst,
    /// Numer kolejny (serial), np. `001`.
    Serial,
    /// Strefa CQ (1–40).
    Zone,
    /// Strefa CQ (1–40) LUB skrót centrali HQ (IARU HF).
    ZoneOrHq,
    /// Stan/prowincja US/VE (2 litery) LUB moc nadajnika (ARRL DX: DX wysyła moc).
    StateOrPower,
    /// Strefa ITU (1–90).
    ItuZone,
    /// Lokator Maidenhead (4/6/8 znaków), np. `JO80`.
    Grid,
    /// Stan/prowincja (2 litery), np. `NY`, `ON`, `DX`.
    State,
    /// Opcjonalny stan/prowincja US/VE (CQ WW RTTY: DX wysyła tylko strefę CQ).
    OptionalState,
    /// Stan/prowincja US/VE LUB strefa CQ 1–40 (CQ 160m: W/VE wysyła stan/prowincję, DX strefę CQ).
    StateOrZone,
    /// Prowincja hiszpańska EA (52 kody, w tym 1-literowe `M`, `B`…) LUB numer kolejny (King of Spain).
    EaProvinceOrSerial,
    /// Kanton szwajcarski HB (26 kodów) LUB numer kolejny (Helvetia Contest).
    CantonOrSerial,
    /// Moc nadajnika, np. `100W`, `1KW`, `KW`, `5`.
    Power,
    /// Wiek operatora (`00` dla YL w All Asian DX oraz `01..=130`).
    Age,
    /// Rok uzyskania pierwszej licencji (2 cyfry `00..=99`, EU HF Championship).
    Year,
    /// Referencja IOTA, np. `EU-115`.
    Iota,
    /// Imię operatora.
    Name,
    /// QTH / miejscowość.
    Qth,
    /// Czas UTC `HHMM` (BARTG).
    Time,
    /// Skrót centrali HQ, np. `ARRL`, `REF`.
    Hq,
    /// Kategoria (Field Day), np. `2A`.
    Category,
    /// Okręg / prowincja / oblast / prefektura / sekcja ARRL (token ogólny).
    District,
    /// Litera województwa w SP DX Contest (`B C D F G J K L M O P R S U W Z`).
    Voivodeship,
    /// SP DX: numer kolejny albo litera województwa, gdy strona operatora jest nieznana (D4).
    SerialOrVoivodeship,
    /// Sekcja ARRL/RAC w ARRL Field Day (2–3 litery, np. `CT`, `EPA`, `ONE`, `DX`).
    Section,
}

/// Wynik parsowania wymiany — pola ustrukturyzowane.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ParsedExchange {
    pub rst: Option<String>,
    pub serial: Option<u32>,
    pub zone: Option<u32>,
    pub ituz: Option<u32>,
    pub grid: Option<String>,
    pub state: Option<String>,
    pub power: Option<String>,
    pub age: Option<u32>,
    pub year: Option<u32>,
    pub iota: Option<String>,
    pub name: Option<String>,
    pub qth: Option<String>,
    pub time: Option<String>,
    pub hq: Option<String>,
    pub category: Option<String>,
    pub district: Option<String>,
    /// Oryginalny, nieprzetworzony tekst wymiany.
    pub raw: String,
    /// Wymiana cyframi, gdy wpis miał cyfry skrócone (`5NN A5` → `599 15`).
    pub read: Option<String>,
    /// Drugie możliwe znaczenie pól dwuznacznych: `AE` to stan albo strefa 15.
    pub other: Vec<(ExchangeField, String)>,
}

/// Rodzaj problemu z wymianą; interfejs buduje z niego komunikat w swoim języku.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExchangeIssue {
    Empty,
    Missing(ExchangeField),
    Invalid { token: String, field: ExchangeField },
    Extra(String),
}

/// Błąd parsowania wymiany: rodzaj problemu i opis do dziennika.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExchangeError {
    pub issue: ExchangeIssue,
    pub message: String,
}

impl ExchangeError {
    fn new(issue: ExchangeIssue) -> Self {
        let message = match &issue {
            ExchangeIssue::Empty => "Pusta wymiana — wpisz raport i wymianę".to_string(),
            ExchangeIssue::Missing(field) => {
                format!("Brak elementu wymiany: {}", field_label(*field))
            }
            ExchangeIssue::Invalid { token, field } => format!(
                "Nieprawidłowa wartość „{token}” dla pola: {}",
                field_label(*field)
            ),
            ExchangeIssue::Extra(extra) => format!("Nadmiarowe elementy wymiany: {extra}"),
        };
        Self { issue, message }
    }
}

impl std::fmt::Display for ExchangeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ExchangeError {}

/// Parsuje wymianę wg uporządkowanej listy pól reguły kontestu.
///
/// Zwraca ustrukturyzowaną wymianę lub [`ExchangeError`] z opisem problemu.
pub fn parse_exchange(
    fields: &[ExchangeField],
    text: &str,
) -> Result<ParsedExchange, ExchangeError> {
    parse_received(fields, text, false)
}

/// Jak [`parse_exchange`]; na CW (`cut`) element, który nie pasuje dosłownie do pola liczbowego,
/// jest czytany jako cyfry skrócone.
pub fn parse_received(
    fields: &[ExchangeField],
    text: &str,
    cut: bool,
) -> Result<ParsedExchange, ExchangeError> {
    let raw = text.trim().to_string();
    if fields.is_empty() {
        // Brak zdefiniowanej struktury wymiany — nic nie walidujemy.
        return Ok(ParsedExchange {
            raw,
            ..Default::default()
        });
    }
    if raw.is_empty() {
        return Err(ExchangeError::new(ExchangeIssue::Empty));
    }

    let (tokens, mut converted) = tokenize_received(&raw, fields, cut);
    let mut read: Vec<String> = Vec::new();
    let mut parsed = ParsedExchange {
        raw,
        ..Default::default()
    };

    let mut ti = 0usize;
    for field in fields.iter().copied() {
        if ti >= tokens.len() {
            if field.is_optional() {
                continue;
            }
            return Err(ExchangeError::new(ExchangeIssue::Missing(field)));
        }
        let token = &tokens[ti];
        let number = cut.then(|| cut_number(field, token)).flatten();
        if match_token(field, token, &mut parsed) {
            read.push(token.clone());
            if let Some(number) = number.filter(|n| n.bytes().any(|b| b != b'0')) {
                parsed.other.push((field, number));
            }
            ti += 1;
        } else if let Some(number) = number {
            match_token(field, &number, &mut parsed);
            read.push(number);
            converted = true;
            ti += 1;
        } else {
            return Err(ExchangeError::new(ExchangeIssue::Invalid {
                token: token.clone(),
                field,
            }));
        }
    }

    if ti < tokens.len() {
        let extra: Vec<&str> = tokens[ti..]
            .iter()
            .map(std::string::String::as_str)
            .collect();
        return Err(ExchangeError::new(ExchangeIssue::Extra(extra.join(" "))));
    }
    if converted {
        parsed.read = Some(read.join(" "));
    }

    Ok(parsed)
}

/// Liczba z cyfr skróconych, jeśli pole jest liczbowe i ją przyjmuje.
fn cut_number(field: ExchangeField, token: &str) -> Option<String> {
    use ExchangeField as F;
    let numeric = matches!(
        field,
        F::Rst
            | F::Serial
            | F::Zone
            | F::ZoneOrHq
            | F::StateOrPower
            | F::ItuZone
            | F::StateOrZone
            | F::EaProvinceOrSerial
            | F::CantonOrSerial
            | F::SerialOrVoivodeship
            | F::Power
            | F::Age
            | F::Year
            | F::Time
    );
    let number = numeric.then(|| crate::core::cut_numbers::digits(token))??;
    fits(field, &number).then_some(number)
}

/// Elementy wpisu; `true`, gdy sklejony raport z numerem (`5NNTT1`) miał cyfry skrócone.
fn tokenize_received(text: &str, fields: &[ExchangeField], cut: bool) -> (Vec<String>, bool) {
    let tokens = tokenize(text, fields);
    if let ([single], Some(ExchangeField::Rst), true) = (tokens.as_slice(), fields.first(), cut)
        && let Some(number) = crate::core::cut_numbers::digits(single)
    {
        let split = tokenize(&number, fields);
        if split.len() > 1 {
            return (split, true);
        }
    }
    (tokens, false)
}

/// Pola wymiany dopasowane po kolei do wpisu, z odczytanymi elementami. Inaczej niż
/// [`parse_received`] nie wymaga kompletu: kończy się na pierwszym brakującym albo złym polu.
#[must_use]
pub fn read_fields(
    fields: &[ExchangeField],
    text: &str,
    cut: bool,
) -> Vec<(ExchangeField, String)> {
    let mut tokens = tokenize_received(text.trim(), fields, cut).0.into_iter();
    fields
        .iter()
        .map_while(|field| Some((*field, tokens.next()?)))
        .map_while(|(field, token)| Some((field, read_token(field, &token, cut)?)))
        .collect()
}

/// Wartość pola z wpisanego elementu: dosłowna, a na CW także z cyfr skróconych.
#[must_use]
pub fn read_token(field: ExchangeField, token: &str, cut: bool) -> Option<String> {
    if fits(field, token) {
        return Some(token.to_string());
    }
    cut.then(|| cut_number(field, token)).flatten()
}

/// Czy `token` (wielkie litery) jest poprawną wartością pola.
#[must_use]
pub fn fits(field: ExchangeField, token: &str) -> bool {
    match_token(field, token, &mut ParsedExchange::default())
}

/// Zgaduje strukturę wymiany na podstawie opisu tekstowego (format niestandardowy).
///
/// Używane dla własnych kontestów, gdzie operator podaje np. `RST + Serial`.
pub fn fields_from_format_string(format: &str) -> Vec<ExchangeField> {
    let upper = format.to_uppercase();
    let mut out = Vec::new();
    for part in upper.split('+') {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        out.push(field_from_token(trimmed));
    }
    out
}

fn field_from_token(p: &str) -> ExchangeField {
    if p.contains("RST") {
        return ExchangeField::Rst;
    }
    if p.contains("SERIAL") || p.contains("NR") || p.contains("NUM") {
        return ExchangeField::Serial;
    }
    if p.contains("IOTA") || p.contains("ISLAND") {
        return ExchangeField::Iota;
    }
    if p.contains("ITU") {
        return ExchangeField::ItuZone;
    }
    if p.contains("ZONE") || p.contains("HQ") {
        if p.contains("HQ") && p.contains("ZONE") {
            return ExchangeField::ZoneOrHq;
        }
        if p.contains("HQ") {
            return ExchangeField::Hq;
        }
        return ExchangeField::Zone;
    }
    if p.contains("GRID") || p.contains("LOC") || p.contains("MAIDENHEAD") || p.contains("SQUARE") {
        return ExchangeField::Grid;
    }
    if p.contains("STATE") {
        return ExchangeField::State;
    }
    if p.contains("POWER") {
        return ExchangeField::Power;
    }
    if p.contains("AGE") {
        return ExchangeField::Age;
    }
    if p.contains("YEAR") || p.contains("LICENSE") || p.contains("LICENCE") {
        return ExchangeField::Year;
    }
    if p.contains("NAME") {
        return ExchangeField::Name;
    }
    if p.contains("QTH") || p.contains("CITY") {
        return ExchangeField::Qth;
    }
    if p.contains("TIME") {
        return ExchangeField::Time;
    }
    if p.contains("CATEGORY") || p.contains("CLASS") {
        return ExchangeField::Category;
    }
    if p.contains("PROVINCE")
        || p.contains("DISTRICT")
        || p.contains("OBLAST")
        || p.contains("PREFECTURE")
        || p.contains("SECTION")
    {
        return ExchangeField::District;
    }
    // Domyślnie traktujemy jako ogólny token (okręg/prowincja/…).
    ExchangeField::District
}

/// Przenosi sparsowaną wymianę do pól rekordu QSO (w tym pól mnożnikowych).
pub fn apply_to_qso(parsed: &ParsedExchange, qso: &mut QsoRecord) {
    if let Some(rst) = &parsed.rst {
        qso.rst_rcvd.clone_from(rst);
    }
    if let Some(serial) = parsed.serial {
        qso.srx = Some(serial);
    }
    if let Some(zone) = parsed.zone {
        qso.cqz = Some(zone);
    }
    if let Some(ituz) = parsed.ituz {
        qso.ituz = Some(ituz);
    }
    if let Some(grid) = &parsed.grid {
        qso.gridsquare = Some(grid.clone());
    }
    if let Some(state) = &parsed.state {
        qso.state = Some(state.clone());
    }
    if let Some(district) = &parsed.district {
        // Prowincje/oblasty/okręgi/prefektury/sekcyjne ARRL pełnią rolę mnożnika
        // w tych samych polach, w których punkty liczy się po `state`.
        if qso.state.is_none() {
            qso.state = Some(district.clone());
        }
    }
    if let Some(iota) = &parsed.iota {
        qso.iota = Some(iota.clone());
    }
    if let Some(name) = &parsed.name {
        qso.name = Some(name.clone());
    }
    if let Some(qth) = &parsed.qth {
        qso.qth = Some(qth.clone());
    }
    // Wymiana odebrana bez raportu RST trafia do SRX_STRING (ADIF) — w Cabrillo raport ma
    // osobną kolumnę i nie może się powtórzyć w polu wymiany.
    if qso.srx_string.is_none() {
        let received = parsed.read.as_deref().unwrap_or(&parsed.raw);
        let exchange = exchange_without_rst(received, parsed.rst.as_deref());
        if !exchange.is_empty() {
            qso.srx_string = Some(exchange);
        }
    }
    // Dodatkowe, nie-ADIF pola (moc/wiek/rok/czas/HQ/kategoria) — do komentarza.
    let extras = extra_fields_summary(parsed);
    if !extras.is_empty() {
        qso.comment = Some(match &qso.comment {
            Some(existing) if !existing.is_empty() => format!("{existing} | {extras}"),
            _ => extras,
        });
    }
}

/// Wymiana bez początkowego raportu RST (także w sklejonej formie `599042`).
fn exchange_without_rst(raw: &str, rst: Option<&str>) -> String {
    let mut tokens: Vec<&str> = raw.split_whitespace().collect();
    if let (Some(rst), Some(first)) = (rst, tokens.first().copied()) {
        if first.eq_ignore_ascii_case(rst) {
            tokens.remove(0);
        } else if let Some(rest) = first.strip_prefix(rst)
            && !rest.is_empty()
        {
            tokens[0] = rest;
        }
    }
    tokens.join(" ")
}

/// Buduje tekst nadawanej wymiany (RST + numer) dla danej reguły.
///
/// Dla większości zawodów nadawana wymiana to `RST + Serial`. W razie potrzeby
/// zwraca pola nieznane jako ich etykiety (do ręcznego uzupełnienia).
pub fn format_sent_exchange(fields: &[ExchangeField], rst: &str, serial: u32) -> String {
    let mut parts: Vec<String> = Vec::new();
    for field in fields {
        match field {
            ExchangeField::Rst => parts.push(rst.to_string()),
            ExchangeField::Serial => parts.push(format!("{serial:03}")),
            ExchangeField::Zone
            | ExchangeField::ZoneOrHq
            | ExchangeField::StateOrPower
            | ExchangeField::ItuZone
            | ExchangeField::Grid
            | ExchangeField::State
            | ExchangeField::OptionalState
            | ExchangeField::StateOrZone
            | ExchangeField::EaProvinceOrSerial
            | ExchangeField::CantonOrSerial
            | ExchangeField::Power
            | ExchangeField::Age
            | ExchangeField::Year
            | ExchangeField::Iota
            | ExchangeField::Name
            | ExchangeField::Qth
            | ExchangeField::Time
            | ExchangeField::Hq
            | ExchangeField::Category
            | ExchangeField::District
            | ExchangeField::Voivodeship
            | ExchangeField::SerialOrVoivodeship
            | ExchangeField::Section => parts.push("?".to_string()),
        }
    }
    parts.join(" ")
}

fn extra_fields_summary(parsed: &ParsedExchange) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(v) = &parsed.power {
        parts.push(format!("Power={v}"));
    }
    if let Some(v) = parsed.age {
        parts.push(format!("Age={v}"));
    }
    if let Some(v) = parsed.year {
        parts.push(format!("Year={v}"));
    }
    if let Some(v) = &parsed.time {
        parts.push(format!("Time={v}"));
    }
    if let Some(v) = &parsed.hq {
        parts.push(format!("HQ={v}"));
    }
    if let Some(v) = &parsed.category {
        parts.push(format!("Category={v}"));
    }
    parts.join(", ")
}

impl ExchangeField {
    /// Czytelna etykieta pola (używana w GUI do podpowiedzi formatu wymiany).
    pub fn label(self) -> &'static str {
        field_label(self)
    }

    /// Czy wymiana bez tego pola jest kompletna.
    #[must_use]
    pub fn is_optional(self) -> bool {
        matches!(self, Self::Iota | Self::OptionalState)
    }
}

fn field_label(field: ExchangeField) -> &'static str {
    match field {
        ExchangeField::Rst => "RST",
        ExchangeField::Serial => "numer (serial)",
        ExchangeField::Zone => "strefa CQ",
        ExchangeField::ZoneOrHq => "strefa ITU / skrót HQ",
        ExchangeField::StateOrPower => "stan/prowincja lub moc",
        ExchangeField::ItuZone => "strefa ITU",
        ExchangeField::Grid => "lokator (grid)",
        ExchangeField::State => "stan/prowincja",
        ExchangeField::OptionalState => "stan/prowincja (opcjonalnie)",
        ExchangeField::StateOrZone => "stan/prowincja lub strefa CQ",
        ExchangeField::EaProvinceOrSerial => "prowincja EA lub numer",
        ExchangeField::CantonOrSerial => "kanton CH lub numer",
        ExchangeField::Power => "moc",
        ExchangeField::Age => "wiek",
        ExchangeField::Year => "rok licencji",
        ExchangeField::Iota => "numer IOTA",
        ExchangeField::Name => "imię",
        ExchangeField::Qth => "QTH (miejscowość)",
        ExchangeField::Time => "czas",
        ExchangeField::Hq => "skrót HQ",
        ExchangeField::Category => "kategoria",
        ExchangeField::District => "okręg/prowincja/oblast",
        ExchangeField::Voivodeship => "litera województwa",
        ExchangeField::SerialOrVoivodeship => "numer lub litera województwa",
        ExchangeField::Section => "sekcja ARRL/RAC",
    }
}

/// Dzieli tekst na tokeny, obsługując sklejoną formę `RST+numer` (np. `599001`).
fn tokenize(text: &str, fields: &[ExchangeField]) -> Vec<String> {
    if fields.first() == Some(&ExchangeField::Rst) && text.split_whitespace().count() == 1 {
        let compact = text.trim();
        let bytes = compact.as_bytes();
        if compact.len() >= 5 && compact.len() <= 6 && bytes.iter().all(u8::is_ascii_digit) {
            let is_3digit_cw_rst = (b'1'..=b'5').contains(&bytes[0])
                && (b'1'..=b'9').contains(&bytes[1])
                && (bytes[2] == b'8' || bytes[2] == b'9');
            let expects_zone_or_serial = fields.get(1).is_some_and(|f| {
                matches!(
                    f,
                    ExchangeField::Zone
                        | ExchangeField::ZoneOrHq
                        | ExchangeField::ItuZone
                        | ExchangeField::Serial
                        | ExchangeField::SerialOrVoivodeship
                )
            });
            let rst_len = if is_3digit_cw_rst && (compact.len() == 6 || expects_zone_or_serial) {
                3
            } else {
                2
            };
            let rst = &compact[..rst_len];
            let rest = &compact[rst_len..];
            if is_rst(rst) && !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()) {
                return vec![rst.to_string(), rest.to_string()];
            }
        }
    }
    text.split_whitespace().map(str::to_uppercase).collect()
}

fn match_token(field: ExchangeField, token: &str, out: &mut ParsedExchange) -> bool {
    match field {
        ExchangeField::Rst => {
            if is_rst(token) {
                out.rst = Some(token.to_string());
                true
            } else {
                false
            }
        }
        ExchangeField::Serial => {
            if is_digits(token) && token.len() <= 6 {
                out.serial = token.parse::<u32>().ok();
                true
            } else {
                false
            }
        }
        ExchangeField::Zone => {
            if is_zone(token) {
                out.zone = token.parse::<u32>().ok();
                true
            } else {
                false
            }
        }
        ExchangeField::ZoneOrHq => {
            // IARU HF: strefa ITU (1-90) albo skrót stacji HQ / urzędnika IARU (AC, R1…).
            if is_itu_zone(token) {
                out.ituz = token.parse::<u32>().ok();
                true
            } else if is_hq(token) || is_iaru_official(token) {
                out.hq = Some(token.to_string());
                true
            } else {
                false
            }
        }
        ExchangeField::StateOrPower => {
            // ARRL DX (B-13): W/VE wysyłają stan/prowincję, DX moc; `KW`, `LP` itd. to moc.
            if is_power_keyword(token) {
                out.power = Some(token.to_string());
                true
            } else if is_state(token) {
                out.state = Some(token.to_string());
                true
            } else if is_power(token) {
                out.power = Some(token.to_string());
                true
            } else {
                false
            }
        }
        ExchangeField::ItuZone => {
            if is_itu_zone(token) {
                out.ituz = token.parse::<u32>().ok();
                true
            } else {
                false
            }
        }
        ExchangeField::Grid => {
            if is_grid(token) {
                out.grid = Some(token.to_string());
                true
            } else {
                false
            }
        }
        ExchangeField::State => {
            if is_state(token) {
                out.state = Some(token.to_string());
                true
            } else {
                false
            }
        }
        ExchangeField::OptionalState => {
            if let Some(norm) = crate::core::contest_multipliers::normalize_us_ve_mult(token) {
                out.state = Some(norm.to_string());
                true
            } else if is_state(token) {
                out.state = Some(token.to_string());
                true
            } else {
                false
            }
        }
        ExchangeField::StateOrZone => {
            if let Some(norm) = crate::core::contest_multipliers::normalize_us_ve_mult(token) {
                out.state = Some(norm.to_string());
                true
            } else if is_state(token) {
                out.state = Some(token.to_string());
                true
            } else if is_zone(token) {
                out.zone = token.parse::<u32>().ok();
                true
            } else {
                false
            }
        }
        ExchangeField::EaProvinceOrSerial => {
            if let Some(prov) = crate::core::contest_multipliers::normalize_ea_province(token) {
                out.state = Some(prov.to_string());
                true
            } else if is_digits(token) && token.len() <= 6 {
                out.serial = token.parse::<u32>().ok();
                true
            } else {
                false
            }
        }
        ExchangeField::CantonOrSerial => {
            if let Some(canton) = crate::core::contest_multipliers::normalize_hb_canton(token) {
                out.state = Some(canton.to_string());
                true
            } else if is_digits(token) && token.len() <= 6 {
                out.serial = token.parse::<u32>().ok();
                true
            } else {
                false
            }
        }
        ExchangeField::Power => {
            if is_power(token) {
                out.power = Some(token.to_string());
                true
            } else {
                false
            }
        }
        ExchangeField::Age => {
            if is_age(token) {
                out.age = token.parse::<u32>().ok();
                true
            } else {
                false
            }
        }
        ExchangeField::Year => {
            if is_year(token) {
                out.year = token.parse::<u32>().ok();
                true
            } else {
                false
            }
        }
        ExchangeField::Iota => {
            if is_iota(token) {
                out.iota = Some(normalize_iota(token));
                true
            } else {
                false
            }
        }
        ExchangeField::Name => {
            if is_word(token) {
                out.name = Some(title_case(token));
                true
            } else {
                false
            }
        }
        ExchangeField::Qth => {
            if is_word(token) {
                out.qth = Some(title_case(token));
                true
            } else {
                false
            }
        }
        ExchangeField::Time => {
            if is_time(token) {
                out.time = Some(token.to_string());
                true
            } else {
                false
            }
        }
        ExchangeField::Hq => {
            if is_hq(token) {
                out.hq = Some(token.to_string());
                true
            } else {
                false
            }
        }
        ExchangeField::Category => {
            if is_category(token) {
                out.category = Some(token.to_string());
                true
            } else {
                false
            }
        }
        ExchangeField::District => {
            if is_token(token) {
                out.district = Some(token.to_string());
                true
            } else {
                false
            }
        }
        // Województwo i sekcja trafiają do pola stanu (ADIF `STATE`, mnożnik zawodów).
        ExchangeField::Voivodeship => {
            if is_voivodeship(token) {
                out.state = Some(token.to_string());
                true
            } else {
                false
            }
        }
        ExchangeField::SerialOrVoivodeship => {
            if is_voivodeship(token) {
                out.state = Some(token.to_string());
                true
            } else if is_digits(token) && token.len() <= 6 {
                out.serial = token.parse::<u32>().ok();
                true
            } else {
                false
            }
        }
        ExchangeField::Section => {
            if is_section(token) {
                out.state = Some(token.to_string());
                true
            } else {
                false
            }
        }
    }
}

fn is_voivodeship(token: &str) -> bool {
    let mut chars = token.chars();
    matches!((chars.next(), chars.next()), (Some(c), None)
        if crate::core::contest_rules::SP_VOIVODESHIPS.contains(&c.to_ascii_uppercase()))
}

fn is_section(token: &str) -> bool {
    (2..=3).contains(&token.len()) && token.bytes().all(|b| b.is_ascii_alphabetic())
}

fn is_rst(token: &str) -> bool {
    (token.len() == 2 || token.len() == 3) && is_digits(token)
}

fn is_digits(token: &str) -> bool {
    !token.is_empty() && token.bytes().all(|b| b.is_ascii_digit())
}

fn is_zone(token: &str) -> bool {
    if token.is_empty() || token.len() > 2 || !is_digits(token) {
        return false;
    }
    token.parse::<u32>().is_ok_and(|z| (1..=40).contains(&z))
}

fn is_itu_zone(token: &str) -> bool {
    if token.is_empty() || token.len() > 2 || !is_digits(token) {
        return false;
    }
    token.parse::<u32>().is_ok_and(|z| (1..=90).contains(&z))
}

fn is_grid(token: &str) -> bool {
    let bytes = token.as_bytes();
    let alpha2 = |i: usize| bytes[i].is_ascii_alphabetic();
    let digit2 = |i: usize| bytes[i].is_ascii_digit();
    match bytes.len() {
        4 => alpha2(0) && alpha2(1) && digit2(2) && digit2(3),
        6 => alpha2(0) && alpha2(1) && digit2(2) && digit2(3) && alpha2(4) && alpha2(5),
        8 => {
            alpha2(0)
                && alpha2(1)
                && digit2(2)
                && digit2(3)
                && alpha2(4)
                && alpha2(5)
                && digit2(6)
                && digit2(7)
        }
        _ => false,
    }
}

fn is_state(token: &str) -> bool {
    token.len() == 2 && token.bytes().all(|b| b.is_ascii_alphabetic())
}

fn is_power_keyword(token: &str) -> bool {
    matches!(token, "KW" | "QRP" | "LP" | "HP" | "LOW" | "HIGH")
}

fn is_power(token: &str) -> bool {
    if is_power_keyword(token) {
        return true;
    }
    let (num, _suffix) = if let Some(stripped) = token.strip_suffix("KW") {
        (stripped, "KW")
    } else if let Some(stripped) = token.strip_suffix('W') {
        (stripped, "W")
    } else if let Some(stripped) = token.strip_suffix('K') {
        (stripped, "K")
    } else {
        (token, "")
    };
    !num.is_empty() && num.bytes().all(|b| b.is_ascii_digit())
}

fn is_age(token: &str) -> bool {
    if token.is_empty() || token.len() > 3 || !is_digits(token) {
        return false;
    }
    token.parse::<u32>().is_ok_and(|a| a <= 130)
}

fn is_year(token: &str) -> bool {
    token.len() == 2 && is_digits(token)
}

fn is_iota(token: &str) -> bool {
    // Formy: EU-115, EU115, 115.
    if is_digits(token) {
        return token.len() == 3;
    }
    let bytes = token.as_bytes();
    // "EU-115" (6 znaków, z myślnikiem na pozycji 2).
    if bytes.len() == 6 && bytes[2] == b'-' {
        return bytes[0].is_ascii_alphabetic()
            && bytes[1].is_ascii_alphabetic()
            && bytes[3].is_ascii_digit()
            && bytes[4].is_ascii_digit()
            && bytes[5].is_ascii_digit();
    }
    // "EU115" (5 znaków, bez myślnika).
    if bytes.len() == 5 {
        return bytes[0].is_ascii_alphabetic()
            && bytes[1].is_ascii_alphabetic()
            && bytes[2].is_ascii_digit()
            && bytes[3].is_ascii_digit()
            && bytes[4].is_ascii_digit();
    }
    false
}

fn normalize_iota(token: &str) -> String {
    let upper = token.to_uppercase();
    if upper.len() == 5 && !upper.contains('-') {
        format!("{}-{}", &upper[..2], &upper[2..])
    } else {
        upper
    }
}

fn is_word(token: &str) -> bool {
    token.len() >= 2 && token.bytes().all(|b| b.is_ascii_alphabetic())
}

fn is_time(token: &str) -> bool {
    if token.len() != 4 || !is_digits(token) {
        return false;
    }
    let hh: u32 = token[..2].parse().unwrap_or(99);
    let mm: u32 = token[2..].parse().unwrap_or(99);
    hh < 24 && mm < 60
}

fn is_iaru_official(token: &str) -> bool {
    matches!(token, "AC" | "R1" | "R2" | "R3")
}

fn is_hq(token: &str) -> bool {
    token.len() >= 2 && token.len() <= 6 && token.bytes().all(|b| b.is_ascii_alphabetic())
}

fn is_category(token: &str) -> bool {
    let bytes = token.as_bytes();
    if token.len() == 2 {
        return bytes[0].is_ascii_digit() && bytes[1].is_ascii_alphabetic();
    }
    // Field Day (B-13): liczba nadajników może być dwucyfrowa, np. `10A`, `22A`.
    if token.len() == 3
        && bytes[0].is_ascii_digit()
        && bytes[1].is_ascii_digit()
        && bytes[2].is_ascii_alphabetic()
    {
        return true;
    }
    is_word(token) && token.len() <= 3
}

fn is_token(token: &str) -> bool {
    !token.is_empty() && token.bytes().all(|b| b.is_ascii_alphanumeric())
}

fn title_case(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        None => String::new(),
        Some(first) => {
            let mut out = first.to_uppercase().collect::<String>();
            out.push_str(&chars.as_str().to_lowercase());
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields_serial() -> Vec<ExchangeField> {
        vec![ExchangeField::Rst, ExchangeField::Serial]
    }

    #[test]
    fn parses_rst_serial() {
        let p = parse_exchange(&fields_serial(), "599 001").unwrap();
        assert_eq!(p.rst.as_deref(), Some("599"));
        assert_eq!(p.serial, Some(1));
    }

    #[test]
    fn parses_concatenated_rst_serial() {
        let p = parse_exchange(&fields_serial(), "599001").unwrap();
        assert_eq!(p.rst.as_deref(), Some("599"));
        assert_eq!(p.serial, Some(1));
    }

    #[test]
    fn parses_two_digit_rst() {
        let p = parse_exchange(&fields_serial(), "59 1234").unwrap();
        assert_eq!(p.rst.as_deref(), Some("59"));
        assert_eq!(p.serial, Some(1234));
    }

    #[test]
    fn rejects_missing_serial() {
        let err = parse_exchange(&fields_serial(), "599").unwrap_err();
        assert!(err.message.contains("numer"));
        assert_eq!(err.issue, ExchangeIssue::Missing(ExchangeField::Serial));
    }

    #[test]
    fn rejects_invalid_serial() {
        let err = parse_exchange(&fields_serial(), "599 ABC").unwrap_err();
        assert!(err.message.contains("ABC"));
        assert_eq!(
            err.issue,
            ExchangeIssue::Invalid {
                token: "ABC".to_string(),
                field: ExchangeField::Serial
            }
        );
    }

    #[test]
    fn parses_zone() {
        let p = parse_exchange(&[ExchangeField::Rst, ExchangeField::Zone], "599 15").unwrap();
        assert_eq!(p.zone, Some(15));
    }

    #[test]
    fn rejects_zone_out_of_range() {
        let err = parse_exchange(&[ExchangeField::Rst, ExchangeField::Zone], "599 99").unwrap_err();
        assert!(err.message.contains("strefa CQ"));
        assert!(matches!(
            err.issue,
            ExchangeIssue::Invalid {
                field: ExchangeField::Zone,
                ..
            }
        ));
    }

    #[test]
    fn parses_grid() {
        let p = parse_exchange(&[ExchangeField::Rst, ExchangeField::Grid], "59 JO80").unwrap();
        assert_eq!(p.grid.as_deref(), Some("JO80"));
    }

    #[test]
    fn parses_iota_with_optional_missing() {
        let p = parse_exchange(
            &[
                ExchangeField::Rst,
                ExchangeField::Serial,
                ExchangeField::Iota,
            ],
            "599 007 EU-115",
        )
        .unwrap();
        assert_eq!(p.serial, Some(7));
        assert_eq!(p.iota.as_deref(), Some("EU-115"));

        let p = parse_exchange(
            &[
                ExchangeField::Rst,
                ExchangeField::Serial,
                ExchangeField::Iota,
            ],
            "599 007",
        )
        .unwrap();
        assert_eq!(p.serial, Some(7));
        assert_eq!(p.iota, None);
    }

    #[test]
    fn parses_zone_or_hq() {
        let p = parse_exchange(&[ExchangeField::Rst, ExchangeField::ZoneOrHq], "599 ARRL").unwrap();
        assert_eq!(p.hq.as_deref(), Some("ARRL"));
        let p = parse_exchange(&[ExchangeField::Rst, ExchangeField::ZoneOrHq], "599 33").unwrap();
        assert_eq!(p.ituz, Some(33), "IARU HF exchanges an ITU zone");
        let p = parse_exchange(&[ExchangeField::Rst, ExchangeField::ZoneOrHq], "599 R1").unwrap();
        assert_eq!(p.hq.as_deref(), Some("R1"));
    }

    #[test]
    fn parses_field_day_category_section() {
        let p = parse_exchange(
            &[ExchangeField::Category, ExchangeField::District],
            "2A EPA",
        )
        .unwrap();
        assert_eq!(p.category.as_deref(), Some("2A"));
        assert_eq!(p.district.as_deref(), Some("EPA"));
    }

    #[test]
    fn parses_name_qth() {
        let p = parse_exchange(
            &[
                ExchangeField::Rst,
                ExchangeField::Serial,
                ExchangeField::Name,
                ExchangeField::Qth,
            ],
            "599 001 JOHN NYC",
        )
        .unwrap();
        assert_eq!(p.name.as_deref(), Some("John"));
        assert_eq!(p.qth.as_deref(), Some("Nyc"));
    }

    #[test]
    fn parses_time() {
        let p = parse_exchange(
            &[
                ExchangeField::Rst,
                ExchangeField::Serial,
                ExchangeField::Time,
            ],
            "599 001 1452",
        )
        .unwrap();
        assert_eq!(p.time.as_deref(), Some("1452"));
    }

    #[test]
    fn applies_to_qso() {
        let p = parse_exchange(&fields_serial(), "599 042").unwrap();
        let mut q = QsoRecord::default();
        apply_to_qso(&p, &mut q);
        assert_eq!(q.rst_rcvd, "599");
        assert_eq!(q.srx, Some(42));
        assert_eq!(
            q.srx_string.as_deref(),
            Some("042"),
            "the RST has its own column"
        );
    }

    #[test]
    fn fields_from_format() {
        assert_eq!(
            fields_from_format_string("RST + Serial"),
            vec![ExchangeField::Rst, ExchangeField::Serial]
        );
        assert_eq!(
            fields_from_format_string("RST + CQ Zone"),
            vec![ExchangeField::Rst, ExchangeField::Zone]
        );
    }

    #[test]
    fn normalizes_iota_without_dash() {
        let p = parse_exchange(
            &[
                ExchangeField::Rst,
                ExchangeField::Serial,
                ExchangeField::Iota,
            ],
            "599 001 EU115",
        )
        .unwrap();
        assert_eq!(p.iota.as_deref(), Some("EU-115"));
    }
}

#[cfg(test)]
#[path = "exchange_cut_tests.rs"]
mod cut_tests;
