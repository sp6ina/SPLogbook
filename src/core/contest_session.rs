// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Sesja zawodów (STAGE-V140-S7): które QSO należą do zawodów, jak je oznaczać
//! i z jakimi kategoriami Cabrillo zgłosić log.
//!
//! Do sesji należą QSO z polem `CONTEST_ID` równym identyfikatorowi sesji i czasem
//! w oknie od startu do zakończenia sesji. Dzięki temu punktacja, mnożniki, tempo
//! i eksport Cabrillo nie obejmują łączności sprzed lat z tego samego dziennika.

use crate::core::qso::{QsoRecord, utc_epoch_seconds};
use serde::{Deserialize, Serialize};

/// Sposób pracy w zawodach (wpływa na ESM: co wysyła klawisz Enter).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum OperatingMode {
    /// Wołanie CQ na własnej częstotliwości.
    #[default]
    Run,
    /// Szukanie i wołanie stacji (search and pounce).
    SearchAndPounce,
}

/// Kategorie i dane nagłówka Cabrillo 3.0 (wartości według specyfikacji WWROF).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CabrilloCategories {
    /// `SINGLE-OP`, `MULTI-OP`, `CHECKLOG`.
    pub operator: String,
    /// `ONE`, `TWO`, `LIMITED`, `UNLIMITED`, `SWL`.
    pub transmitter: String,
    /// `HIGH`, `LOW`, `QRP`.
    pub power: String,
    /// `ALL`, `160M` … `10M`, `6M`, `2M` …
    pub band: String,
    /// `CW`, `DIGI`, `FM`, `RTTY`, `SSB`, `MIXED`.
    pub mode: String,
    /// `FIXED`, `PORTABLE`, `MOBILE`, …
    pub station: String,
    /// `ASSISTED`, `NON-ASSISTED`.
    pub assisted: String,
    /// Opcjonalna nakładka: `CLASSIC`, `ROOKIE`, `TB-WIRES`, `YOUTH`, `NOVICE-TECH`, `YL`.
    pub overlay: String,
    /// `LOCATION:` — sekcja ARRL albo `DX` (wymagane w IARU HF, ARRL i CQ).
    pub location: String,
    pub club: String,
    /// Znaki operatorów; puste = znak stacji.
    pub operators: String,
    pub soapbox: String,
}

impl Default for CabrilloCategories {
    fn default() -> Self {
        Self {
            operator: "SINGLE-OP".to_string(),
            transmitter: "ONE".to_string(),
            power: "HIGH".to_string(),
            band: "ALL".to_string(),
            mode: "MIXED".to_string(),
            station: "FIXED".to_string(),
            assisted: "NON-ASSISTED".to_string(),
            overlay: String::new(),
            location: "DX".to_string(),
            club: String::new(),
            operators: String::new(),
            soapbox: String::new(),
        }
    }
}

/// Dozwolone wartości kategorii Cabrillo 3.0 (wwrof.org, nagłówek v3, 2025-06-05).
pub mod allowed {
    pub const OPERATOR: &[&str] = &["SINGLE-OP", "MULTI-OP", "CHECKLOG"];
    pub const TRANSMITTER: &[&str] = &["ONE", "TWO", "LIMITED", "UNLIMITED", "SWL"];
    pub const POWER: &[&str] = &["HIGH", "LOW", "QRP"];
    pub const BAND: &[&str] = &[
        "ALL", "160M", "80M", "60M", "40M", "30M", "20M", "17M", "15M", "12M", "10M", "6M", "4M",
        "2M", "222", "432", "902", "1.2G", "2.3G", "3.4G", "5.7G", "10G", "24G", "47G", "75G",
        "122G", "134G", "241G", "LIGHT", "VHF-50", "VHF-144", "VHF-222", "VHF-432", "VHF-902",
        "VHF-1.2G", "VHF-2.3G", "VHF-3.4G", "VHF-5.7G", "VHF-10G", "VHF-24G", "VHF-47G", "VHF-75G",
        "VHF-122G", "VHF-134G", "VHF-241G",
    ];
    pub const MODE: &[&str] = &["CW", "DIGI", "FM", "RTTY", "SSB", "MIXED"];
    pub const STATION: &[&str] = &[
        "FIXED",
        "PORTABLE",
        "MOBILE",
        "EXPEDITION",
        "HQ",
        "SCHOOL",
        "DISTRIBUTED",
        "ROVER",
        "ROVER-LIMITED",
        "ROVER-UNLIMITED",
        "EXPLORER",
    ];
    pub const ASSISTED: &[&str] = &["NON-ASSISTED", "ASSISTED"];
    pub const OVERLAY: &[&str] = &[
        "",
        "CLASSIC",
        "ROOKIE",
        "TB-WIRES",
        "YOUTH",
        "NOVICE-TECH",
        "YL",
    ];
}

/// Aktywna albo zakończona sesja zawodów.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ContestSession {
    /// Nazwa zawodów z listy reguł albo własnych zawodów.
    pub contest_name: String,
    /// Identyfikator Cabrillo zapisywany w polu `CONTEST_ID` każdego QSO (A-Z, 0-9, `-`).
    pub contest_id: String,
    /// Dziennik, w którym sesję rozpoczęto (H-16). QSO innych dzienników do niej nie należą,
    /// a w innym dzienniku sesja nie jest aktywna. Pusta wartość nie pasuje do żadnego dziennika.
    pub journal_id: String,
    /// Początek sesji (sekundy UTC od epoki).
    pub started_at: i64,
    /// Koniec sesji; `None` = trwa.
    pub ended_at: Option<i64>,
    pub mode: OperatingMode,
    /// Wymiana nadawana; `#` zastępuje numer kolejny (np. `#` w WPX, `15` w CQ WW).
    pub sent_exchange: String,
    /// Enter wysyła makro właściwe dla etapu łączności (Enter Sends Message).
    pub esm: bool,
    pub categories: CabrilloCategories,
    /// Identyfikator nadajnika tego stanowiska (`v1.5.0` #7): 0 albo 1 w M/2 (`TWO`) i CQWW
    /// M/S (`ONE` + `MULTI-OP`), zapisywany w `QsoRecord::tx_id` nowych QSO sesji.
    pub tx_id: Option<u8>,
    /// Następny numer kolejny na paśmie, gdy zawody numerują pasma osobno
    /// ([`Self::numbers_per_band`]); pasmo bez wpisu zaczyna od 001.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub band_serials: std::collections::BTreeMap<String, u32>,
}

impl Default for ContestSession {
    fn default() -> Self {
        Self {
            contest_name: String::new(),
            contest_id: String::new(),
            journal_id: String::new(),
            started_at: 0,
            ended_at: None,
            mode: OperatingMode::Run,
            sent_exchange: "#".to_string(),
            esm: true,
            categories: CabrilloCategories::default(),
            tx_id: None,
            band_serials: std::collections::BTreeMap::new(),
        }
    }
}

/// Identyfikator Cabrillo dla nazwy zawodów: znane nazwy mają ustalone identyfikatory,
/// pozostałe są sprowadzane do dozwolonych znaków (A-Z, 0-9, `-`, najwyżej 32 znaki).
pub fn cabrillo_id_for(contest_name: &str) -> String {
    if let Some(id) = crate::core::contest_rules::ContestId::parse_from_name(contest_name) {
        return id.cabrillo_contest_name().to_string();
    }
    let known = [
        ("IARU HF Championship", "IARU-HF"),
        ("RSGB IOTA Contest", "RSGB-IOTA"),
        ("ARRL Field Day", "ARRL-FD"),
    ];
    if let Some((_, id)) = known
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(contest_name.trim()))
    {
        return (*id).to_string();
    }
    sanitize_contest_id(contest_name)
}

/// Sprowadza tekst do znaków dozwolonych w `CONTEST:` (A-Z, 0-9, `-`, najwyżej 32 znaki).
pub fn sanitize_contest_id(text: &str) -> String {
    let mut out = String::new();
    for c in text.trim().chars() {
        let c = c.to_ascii_uppercase();
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let mut id: String = out.trim_end_matches('-').chars().take(32).collect();
    while id.ends_with('-') {
        id.pop();
    }
    id
}

/// Domyślna wymiana nadawana według regulaminu zawodów i kraju własnej stacji (`my_dxcc`).
/// Pusta — wymianę zna tylko operator (moc, stan, województwo, DOK, wiek, rok licencji) albo
/// brakuje strefy w danych stacji; numer kolejny byłby wtedy błędem.
#[must_use]
pub fn default_sent_exchange(
    contest_name: &str,
    my_dxcc: u32,
    my_cq_zone: u32,
    my_itu_zone: u32,
) -> String {
    use crate::core::contest_rules::find_rule;
    use crate::core::exchange::ExchangeField;
    const SERIAL: &str = "#";
    let zone = |zone: u32| match zone {
        0 => String::new(),
        zone => zone.to_string(),
    };
    // Gospodarze zawodów podają swój okręg, pozostali numer kolejny.
    let serial_unless = |hosts: &[u32]| {
        if hosts.contains(&my_dxcc) {
            String::new()
        } else {
            SERIAL.to_string()
        }
    };
    let w_ve = matches!(my_dxcc, 1 | 291);
    let Some(rule) = find_rule(contest_name) else {
        // Nieznane zawody: wymianę wpisuje operator, a okno o nią prosi.
        let cq_ww = contest_name.to_ascii_uppercase().contains("CQ WW");
        return if cq_ww {
            zone(my_cq_zone)
        } else {
            String::new()
        };
    };
    let fields = rule.exchange_fields.iter();
    let mut fields = fields.filter(|field| **field != ExchangeField::Rst);
    match fields.next() {
        // CQ WW RTTY: USA i Kanada podają po strefie stan albo prowincję.
        Some(ExchangeField::Zone) if w_ve && fields.next().is_some() => String::new(),
        Some(ExchangeField::Zone) => zone(my_cq_zone),
        Some(ExchangeField::ZoneOrHq) => zone(my_itu_zone),
        Some(ExchangeField::StateOrZone) if !w_ve => zone(my_cq_zone),
        Some(ExchangeField::SerialOrVoivodeship) => serial_unless(&[269]),
        Some(ExchangeField::EaProvinceOrSerial) => serial_unless(&[21, 29, 32, 281]),
        Some(ExchangeField::District) => match rule.name {
            "Worked All Germany" => serial_unless(&[230]),
            "OK/OM DX Contest" => serial_unless(&[503, 504]),
            "RDA Contest" => serial_unless(&[15, 54, 61, 126, 151]),
            "JIDX Contest" if my_dxcc != 339 => zone(my_cq_zone),
            // Gospodarze JIDX i zawody, których wymiany nie potwierdza regulamin.
            _ => String::new(),
        },
        Some(
            ExchangeField::StateOrZone
            | ExchangeField::StateOrPower
            | ExchangeField::Year
            | ExchangeField::Age
            | ExchangeField::Grid
            | ExchangeField::Category,
        ) => String::new(),
        _ => SERIAL.to_string(),
    }
}

impl ContestSession {
    /// Nowa sesja dziennika `journal_id` rozpoczęta w chwili `now`.
    pub fn start(contest_name: &str, journal_id: &str, sent_exchange: String, now: i64) -> Self {
        Self {
            contest_name: contest_name.to_string(),
            contest_id: cabrillo_id_for(contest_name),
            journal_id: journal_id.to_string(),
            started_at: now,
            sent_exchange,
            ..Self::default()
        }
    }

    pub fn is_active(&self) -> bool {
        self.ended_at.is_none() && !self.contest_id.is_empty()
    }

    /// Czy sesję rozpoczęto w dzienniku `journal_id`.
    pub fn belongs_to(&self, journal_id: &str) -> bool {
        !self.journal_id.is_empty() && self.journal_id == journal_id
    }

    /// Dziennik rekordu QSO; rekord bez dziennika należy do dziennika domyślnego.
    fn qso_journal(qso: &QsoRecord) -> &str {
        qso.journal_id.as_deref().unwrap_or("DEFAULT")
    }

    /// Czy QSO należy do tej sesji (dziennik, identyfikator zawodów i czas w oknie sesji).
    pub fn contains(&self, qso: &QsoRecord) -> bool {
        if !self.belongs_to(Self::qso_journal(qso)) {
            return false;
        }
        if self.contest_id.is_empty()
            || !qso
                .contest_id
                .as_deref()
                .is_some_and(|id| id.trim().eq_ignore_ascii_case(&self.contest_id))
        {
            return false;
        }
        let Some(at) = utc_epoch_seconds(&qso.qso_date, &qso.time_on) else {
            return false;
        };
        // Czas QSO z formularza bywa zaokrąglony do minuty — minuta tolerancji na starcie.
        at >= self.started_at - 60 && self.ended_at.is_none_or(|end| at <= end)
    }

    /// Okno `chrono_utc` (sekundy UTC) obejmujące każde QSO, które może przyjąć
    /// [`Self::contains`], z zapasem dwóch dób; kandydaci z tego okna (i z `chrono_utc = NULL`)
    /// są potem filtrowani dokładnie (`v1.5.0` #5: bez wczytywania całego dziennika).
    #[must_use]
    pub fn chrono_window(&self) -> (i64, i64) {
        const MARGIN: i64 = 2 * 86_400;
        (
            self.started_at.saturating_sub(60 + MARGIN),
            self.ended_at
                .map_or(i64::MAX, |end| end.saturating_add(MARGIN)),
        )
    }

    /// QSO sesji z dziennika (dowolna kolejność wejściowa, wynik w tej samej kolejności).
    pub fn qsos(&self, journal: &[QsoRecord]) -> Vec<QsoRecord> {
        journal
            .iter()
            .filter(|q| self.contains(q))
            .cloned()
            .collect()
    }

    /// Oznacza QSO zapisywane w trakcie sesji: identyfikator zawodów i wymiana nadawana
    /// z numerem kolejnym `serial` (jeśli wymiana go zawiera).
    pub fn tag(&self, qso: &mut QsoRecord, serial: u32) {
        if !self.is_active() {
            return;
        }
        qso.contest_id = Some(self.contest_id.clone());
        if let Some(tx_id) = self.transmitter_id() {
            qso.tx_id = Some(tx_id);
        }
        let sent = self.sent_exchange.trim();
        if sent.contains('#') {
            qso.stx = Some(serial);
            qso.stx_string = Some(sent.replace('#', &format!("{serial:03}")));
        } else if !sent.is_empty() {
            qso.stx_string = Some(sent.to_string());
        }
    }

    /// Czy kategorie zgłoszenia używają kolumny nadajnika `t` (M/2, CQWW M/S, `v1.5.0` #7).
    #[must_use]
    pub fn uses_transmitter_id(&self) -> bool {
        use crate::core::cabrillo::{
            CabrilloOperatorCategory, CabrilloTransmitterCategory, TxColumn, transmitter_column,
        };
        match (
            CabrilloTransmitterCategory::parse(&self.categories.transmitter),
            CabrilloOperatorCategory::parse(&self.categories.operator),
        ) {
            (Some(tx), Some(op)) => transmitter_column(tx, op) != TxColumn::Absent,
            _ => false,
        }
    }

    /// Identyfikator nadajnika dla nowych QSO: tylko 0/1 i tylko w kategoriach z kolumną `t`.
    #[must_use]
    pub fn transmitter_id(&self) -> Option<u8> {
        self.tx_id
            .filter(|id| *id <= 1)
            .filter(|_| self.uses_transmitter_id())
    }

    /// Czy każde pasmo ma własną numerację od 001: CQ WPX w M/2, M/U i M/D.
    #[must_use]
    pub fn numbers_per_band(&self) -> bool {
        use crate::core::cabrillo::CabrilloTransmitterCategory;
        let transmitter = CabrilloTransmitterCategory::parse(&self.categories.transmitter);
        self.contest_id.starts_with("CQ-WPX")
            && (transmitter.is_some_and(CabrilloTransmitterCategory::numbers_per_band)
                || self.categories.station == "DISTRIBUTED")
    }

    /// Czy wymiana nadawana zawiera numer kolejny (po każdym QSO rośnie licznik).
    pub fn uses_serial(&self) -> bool {
        self.sent_exchange.contains('#')
    }
}

/// Co robi Enter w zawodach przy włączonym ESM (Enter Sends Message), zależnie od trybu
/// pracy i tego, co jest już wpisane. Makra: F1 = CQ, F2 = wymiana, F3 = TU, F4 = mój znak.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EsmStep {
    /// Nic do zrobienia (S&P bez znaku).
    Nothing,
    /// Nadaj makro o podanym indeksie i przejdź do pola wymiany.
    SendThenExchange(usize),
    /// Nadaj makro i zapisz QSO.
    SendThenLog(usize),
    /// Nadaj makro, pole znaku zostaje aktywne.
    Send(usize),
}

pub const MACRO_CQ: usize = 0;
pub const MACRO_EXCHANGE: usize = 1;
pub const MACRO_TU: usize = 2;
pub const MACRO_MY_CALL: usize = 3;

pub fn esm_step(mode: OperatingMode, has_call: bool, has_exchange: bool) -> EsmStep {
    match (mode, has_call, has_exchange) {
        (OperatingMode::Run, false, _) => EsmStep::Send(MACRO_CQ),
        (OperatingMode::Run, true, false) => EsmStep::SendThenExchange(MACRO_EXCHANGE),
        (OperatingMode::Run, true, true) => EsmStep::SendThenLog(MACRO_TU),
        (OperatingMode::SearchAndPounce, false, _) => EsmStep::Nothing,
        (OperatingMode::SearchAndPounce, true, false) => EsmStep::SendThenExchange(MACRO_MY_CALL),
        (OperatingMode::SearchAndPounce, true, true) => EsmStep::SendThenLog(MACRO_EXCHANGE),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn esm_follows_the_run_and_search_and_pounce_sequences() {
        use OperatingMode::{Run, SearchAndPounce};
        assert_eq!(esm_step(Run, false, false), EsmStep::Send(MACRO_CQ));
        assert_eq!(
            esm_step(Run, true, false),
            EsmStep::SendThenExchange(MACRO_EXCHANGE)
        );
        assert_eq!(esm_step(Run, true, true), EsmStep::SendThenLog(MACRO_TU));
        assert_eq!(esm_step(SearchAndPounce, false, false), EsmStep::Nothing);
        assert_eq!(
            esm_step(SearchAndPounce, true, false),
            EsmStep::SendThenExchange(MACRO_MY_CALL)
        );
        assert_eq!(
            esm_step(SearchAndPounce, true, true),
            EsmStep::SendThenLog(MACRO_EXCHANGE)
        );
    }

    fn qso(call: &str, date: &str, time: &str, contest: Option<&str>) -> QsoRecord {
        let mut q = QsoRecord::new(call, "20m", "CW");
        q.qso_date = date.to_string();
        q.time_on = time.to_string();
        q.contest_id = contest.map(str::to_string);
        q
    }

    #[test]
    fn known_contests_get_their_cabrillo_ids_and_others_are_sanitised() {
        assert_eq!(cabrillo_id_for("SP DX Contest"), "SP-DX-CONTEST");
        assert_eq!(cabrillo_id_for("CQ World Wide DX Contest (CW)"), "CQ-WW-CW");
        assert_eq!(cabrillo_id_for("IARU HF Championship"), "IARU-HF");
        assert_eq!(
            cabrillo_id_for("  Moje zawody / klubowe #3 "),
            "MOJE-ZAWODY-KLUBOWE-3"
        );
        assert!(sanitize_contest_id(&"A".repeat(50)).len() <= 32);
        assert_eq!(sanitize_contest_id("--x--"), "X");
    }

    #[test]
    fn only_tagged_qsos_inside_the_session_window_belong_to_it() {
        let start = utc_epoch_seconds("20261121", "120000").unwrap();
        let end = utc_epoch_seconds("20261122", "120000").unwrap();
        let mut session = ContestSession::start("SP DX Contest", "DEFAULT", "#".into(), start);
        session.ended_at = Some(end);
        let journal = vec![
            qso("A1", "20261121", "1300", Some("SP-DX-CONTEST")),
            qso("A2", "20251121", "1300", Some("SP-DX-CONTEST")), // rok wcześniej
            qso("A3", "20261121", "1300", Some("CQ-WW-CW")),      // inne zawody
            qso("A4", "20261121", "1300", None),                  // zwykłe QSO
            qso("A5", "20261122", "1201", Some("sp-dx-contest")), // po końcu sesji
            qso("A6", "20261121", "1159", Some("SP-DX-CONTEST")), // minuta tolerancji
        ];
        let calls: Vec<String> = session
            .qsos(&journal)
            .into_iter()
            .map(|q| q.callsign)
            .collect();
        assert_eq!(calls, vec!["A1", "A6"]);
    }

    #[test]
    fn tagging_writes_the_contest_id_and_the_sent_exchange() {
        let session = ContestSession::start("CQ WPX Contest (CW)", "DEFAULT", "#".into(), 0);
        let mut q = QsoRecord::new("K1ABC", "20m", "CW");
        session.tag(&mut q, 7);
        assert_eq!(q.contest_id.as_deref(), Some("CQ-WPX-CW"));
        assert_eq!(q.stx, Some(7));
        assert_eq!(q.stx_string.as_deref(), Some("007"));

        let zone =
            ContestSession::start("CQ World Wide DX Contest (CW)", "DEFAULT", "15".into(), 0);
        let mut q = QsoRecord::new("K1ABC", "20m", "CW");
        zone.tag(&mut q, 7);
        assert_eq!(q.stx, None, "CQ WW sends the zone, not a serial");
        assert_eq!(q.stx_string.as_deref(), Some("15"));
        assert!(!zone.uses_serial());

        let mut ended = session.clone();
        ended.ended_at = Some(1);
        let mut q = QsoRecord::new("K1ABC", "20m", "CW");
        ended.tag(&mut q, 1);
        assert_eq!(
            q.contest_id, None,
            "a finished session does not tag new QSOs"
        );
    }

    #[test]
    fn h16_a_session_belongs_to_the_journal_it_was_started_in() {
        let start = utc_epoch_seconds("20261121", "120000").unwrap();
        let session = ContestSession::start("SP DX Contest", "PORTABLE", "#".into(), start);
        assert!(session.belongs_to("PORTABLE"));
        assert!(!session.belongs_to("DEFAULT"));
        let mut own = qso("A1", "20261121", "1300", Some("SP-DX-CONTEST"));
        own.journal_id = Some("PORTABLE".to_string());
        let mut other = qso("A2", "20261121", "1300", Some("SP-DX-CONTEST"));
        other.journal_id = Some("DEFAULT".to_string());
        let untagged_journal = qso("A3", "20261121", "1300", Some("SP-DX-CONTEST"));
        let calls: Vec<String> = session
            .qsos(&[own, other, untagged_journal])
            .into_iter()
            .map(|q| q.callsign)
            .collect();
        assert_eq!(
            calls,
            vec!["A1"],
            "QSOs of other journals are not in the session"
        );

        // A session saved before journal_id existed belongs to no journal.
        let legacy: ContestSession = serde_json::from_str(
            r#"{"contest_name":"SP DX Contest","contest_id":"SP-DX-CONTEST"}"#,
        )
        .expect("legacy session");
        assert_eq!(legacy.journal_id, "");
        assert!(!legacy.belongs_to("DEFAULT"));
        assert!(!legacy.belongs_to(""));

        let json = serde_json::to_string(&session).expect("json");
        let back: ContestSession = serde_json::from_str(&json).expect("round trip");
        assert_eq!(back.journal_id, "PORTABLE");
    }

    #[test]
    fn default_sent_exchange_depends_on_the_contest() {
        let sent = |name: &str, dxcc: u32| default_sent_exchange(name, dxcc, 15, 28);
        assert_eq!(sent("CQ World Wide DX Contest (CW)", 269), "15");
        assert_eq!(sent("IARU HF Championship", 269), "28");
        assert_eq!(sent("CQ WPX Contest (CW)", 269), "#");
        assert_eq!(default_sent_exchange("CQ WW SSB", 269, 0, 0), "");
    }

    /// `D-05-MED-11`: numer kolejny tylko tam, gdzie regulamin każe go nadawać. Pusta wymiana
    /// czeka na operatora.
    #[test]
    fn v160_7b_the_default_exchange_follows_the_rules_of_the_contest() {
        let sent = |name: &str, dxcc: u32| default_sent_exchange(name, dxcc, 15, 28);
        for (contest, poland, host, expected) in [
            ("ARRL International DX (CW)", "", 291, ""),
            ("CQ 160-Meter Contest (CW)", "15", 291, ""),
            ("Worked All Germany", "#", 230, ""),
            ("King of Spain DX Contest (CW)", "#", 281, ""),
            ("EU HF Championship", "", 230, ""),
            ("All Asian DX Contest (CW)", "", 339, ""),
        ] {
            assert!(
                crate::core::contest_rules::find_rule(contest).is_some(),
                "{contest}"
            );
            assert_eq!(sent(contest, 269), poland, "{contest} from Poland");
            assert_eq!(sent(contest, host), expected, "{contest} from {host}");
        }
        // Nieznanych zawodów program nie zgaduje.
        assert_eq!(sent("My club contest", 269), "");
    }

    /// `D-05-MED-03`: CQ WPX numeruje pasma osobno w kategoriach z kilkoma nadajnikami.
    #[test]
    fn v160_7b_cq_wpx_numbers_the_bands_only_with_many_transmitters() {
        let mut session = ContestSession::start("CQ WPX Contest (CW)", "DEFAULT", "#".into(), 0);
        for (transmitter, station, expected) in [
            ("ONE", "", false),
            ("TWO", "", true),
            ("UNLIMITED", "", true),
            ("ONE", "DISTRIBUTED", true),
        ] {
            session.categories.transmitter = transmitter.to_string();
            session.categories.station = station.to_string();
            assert_eq!(
                session.numbers_per_band(),
                expected,
                "{transmitter} {station}"
            );
        }
        session.contest_id = "CQ-WW-CW".to_string();
        assert!(!session.numbers_per_band());
    }

    #[test]
    fn cabrillo_band_category_covers_the_full_wwrof_list() {
        for band in ["902", "1.2G", "2.3G", "241G", "LIGHT", "VHF-50", "VHF-241G"] {
            assert!(
                crate::core::contest_session::allowed::BAND.contains(&band),
                "missing {band}"
            );
        }
        assert!(
            crate::core::contest_session::allowed::BAND.contains(&"VHF-144"),
            "VHF designators are accepted"
        );
    }

    #[test]
    fn v150_session_stamps_the_transmitter_id_only_for_multi_transmitter_categories() {
        let mut session = ContestSession::start("CQ WPX Contest (CW)", "DEFAULT", "#".into(), 0);
        session.tx_id = Some(1);
        let tagged = |session: &ContestSession| {
            let mut q = QsoRecord::new("K1ABC", "20m", "CW");
            session.tag(&mut q, 1);
            q.tx_id
        };
        // Domyślnie SINGLE-OP / ONE: kolumny `t` nie ma, `tx_id` nie jest zapisywany.
        assert!(!session.uses_transmitter_id());
        assert_eq!(tagged(&session), None);
        session.categories.operator = "MULTI-OP".into();
        session.categories.transmitter = "TWO".into();
        assert!(session.uses_transmitter_id());
        assert_eq!(tagged(&session), Some(1));
        session.categories.transmitter = "ONE".into();
        assert!(session.uses_transmitter_id(), "CQWW M/S");
        assert_eq!(tagged(&session), Some(1));
        session.categories.transmitter = "UNLIMITED".into();
        assert!(!session.uses_transmitter_id(), "M/M has no t column");
        assert_eq!(tagged(&session), None);
        // Wartość spoza 0/1 (np. z ręcznie edytowanej konfiguracji) nie trafia do QSO.
        session.categories.transmitter = "TWO".into();
        session.tx_id = Some(5);
        assert_eq!(tagged(&session), None);
        // Zgodność konfiguracji: brak pola w JSON = `None`.
        let json = serde_json::to_string(&ContestSession::default()).unwrap();
        let legacy = json.replace(",\"tx_id\":null", "");
        assert!(!legacy.contains("tx_id"));
        let back: ContestSession = serde_json::from_str(&legacy).unwrap();
        assert_eq!(back.tx_id, None);
    }

    /// `D-05-MED-11`: wymiany nieznanych zawodów program nie zgaduje.
    #[test]
    fn v160_7c_the_exchange_of_an_unknown_contest_is_left_to_the_operator() {
        for name in ["My club contest", ""] {
            assert_eq!(default_sent_exchange(name, 269, 15, 28), "", "{name}");
        }
        let wpx = default_sent_exchange("CQ WPX Contest (CW)", 269, 15, 28);
        assert_eq!(wpx, "#");
    }
}
