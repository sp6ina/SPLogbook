// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Silnik zapytań widoku dziennika na `LogIndex` (roadmapa v3 §5.3, O5–O7).
//!
//! Semantyka jest identyczna ze starą ścieżką `Vec<QsoRecord>` w GUI (`LogViewState`:
//! szybki filtr, drill-down, sortowanie) i z `LogDatabase::search_qsos_advanced`:
//! * szybki filtr — znak, pasmo, emisja, kraj i lokator przez internery w RAM (dowolna długość,
//!   ta sama funkcja porównania), imię/QTH/komentarz przez [`TextSource`] (FTS5 od 3 znaków,
//!   `LIKE` krócej);
//! * drill-down — pasmo/emisja/kraj bez wielkości liter ASCII, miesiąc i godzina z `chrono_utc`
//!   albo z surowej daty rekordu z `chrono_utc = NULL`, QSL z flag;
//! * sortowanie stabilne nad porządkiem indeksu (kolumny 1–4 po randze internera, 0 po kluczu
//!   daty i czasu jak w GUI), kierunek przez odwrócenie porównania;
//! * filtr zaawansowany — pełna data jako zakres `chrono_utc`, niepełna przez SQL, pasma i
//!   emisje dokładnie, QSL z flag, tekst przez [`TextSource`].

use super::{IndexEntry, LogIndex, NO_CHRONO, flags};
use crate::core::awards::views::mode_class;
use crate::core::database::{AdvancedQsoFilter, DbError, DbHandle, LogDatabase};
use crate::core::text::{contains_case_insensitive, leading_digits};
use std::collections::HashSet;

/// Status QSL drill-down (jak `gui::drill_filter::QslDrillStatus`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QslDrill {
    Lotw,
    Eqsl,
    Paper,
    None,
}

/// Drill-down (jak `gui::drill_filter::DrillFilter`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Drill {
    Band(String),
    Mode(String),
    Country(String),
    /// `YYYY-MM` albo `YYYYMM`.
    Month(String),
    Hour(u32),
    Qsl(QslDrill),
    /// Stacja (`call`) albo każda stacja z kraju `dxcc` na paśmie jedną klasą emisji
    /// ([`mode_class`]).
    Worked {
        call: Option<String>,
        dxcc: u32,
        band: String,
        class: usize,
    },
}

/// Kolumna i kierunek sortowania (jak `LogViewState::sort_column`/`sort_asc`): 1 znak,
/// 2 pasmo, 3 emisja, 4 kraj, inne — data i czas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SortSpec {
    pub column: u8,
    pub ascending: bool,
}

/// Zapytanie widoku dziennika.
#[derive(Debug, Clone, Default)]
pub struct LogQuery {
    /// Tekst szybkiego filtra (bez przycinania i zmiany wielkości liter).
    pub quick: String,
    pub drill: Option<Drill>,
    /// Filtr zaawansowany (`journal_id` ignorowany — indeks jest jednego dziennika).
    pub advanced: Option<AdvancedQsoFilter>,
    pub sort: SortSpec,
}

/// Zbiory `id` z bazy dla pól spoza `LogIndex`.
pub trait TextSource {
    /// Imię, QTH lub komentarz zawierają `needle_upper`.
    fn quick_text_ids(&self, journal_id: &str, needle_upper: &str) -> rusqlite::Result<Vec<i64>>;
    /// Znak, imię lub komentarz zawierają `needle_upper` (filtr zaawansowany).
    fn advanced_text_ids(&self, journal_id: &str, needle_upper: &str)
    -> rusqlite::Result<Vec<i64>>;
    /// Zakres niepełnej daty (porównanie tekstu `qso_date`).
    fn date_text_ids(
        &self,
        journal_id: &str,
        from: Option<&str>,
        to: Option<&str>,
    ) -> rusqlite::Result<Vec<i64>>;
    /// QSO z wartością `Y` w polu dodatkowym `field`.
    fn marked_ids(&self, journal_id: &str, field: &str) -> rusqlite::Result<Vec<i64>>;
    /// Rejon RDA lub powiat, DOK albo inny program zawiera `needle`.
    fn reference_ids(&self, journal_id: &str, needle: &str) -> rusqlite::Result<Vec<i64>>;
}

impl TextSource for LogDatabase {
    fn quick_text_ids(&self, journal_id: &str, needle_upper: &str) -> rusqlite::Result<Vec<i64>> {
        LogDatabase::quick_text_ids(self, journal_id, needle_upper)
    }
    fn advanced_text_ids(
        &self,
        journal_id: &str,
        needle_upper: &str,
    ) -> rusqlite::Result<Vec<i64>> {
        LogDatabase::advanced_text_ids(self, journal_id, needle_upper)
    }
    fn date_text_ids(
        &self,
        journal_id: &str,
        from: Option<&str>,
        to: Option<&str>,
    ) -> rusqlite::Result<Vec<i64>> {
        LogDatabase::date_text_ids(self, journal_id, from, to)
    }
    fn marked_ids(&self, journal_id: &str, field: &str) -> rusqlite::Result<Vec<i64>> {
        LogDatabase::marked_ids(self, journal_id, field)
    }
    fn reference_ids(&self, journal_id: &str, needle: &str) -> rusqlite::Result<Vec<i64>> {
        LogDatabase::reference_ids(self, journal_id, needle)
    }
}

fn db_error(e: DbError) -> rusqlite::Error {
    match e {
        DbError::Sqlite(e) => e,
        other => rusqlite::Error::ToSqlConversionFailure(Box::new(other)),
    }
}

/// Odczyty przez pulę RO `DbHandle` — tylko z wątku systemowego (worker `log-view`).
impl TextSource for DbHandle {
    fn quick_text_ids(&self, journal_id: &str, needle_upper: &str) -> rusqlite::Result<Vec<i64>> {
        let (journal, needle) = (journal_id.to_string(), needle_upper.to_string());
        self.read_blocking(move |db| db.quick_text_ids(&journal, &needle))
            .map_err(db_error)
    }
    fn advanced_text_ids(
        &self,
        journal_id: &str,
        needle_upper: &str,
    ) -> rusqlite::Result<Vec<i64>> {
        let (journal, needle) = (journal_id.to_string(), needle_upper.to_string());
        self.read_blocking(move |db| db.advanced_text_ids(&journal, &needle))
            .map_err(db_error)
    }
    fn date_text_ids(
        &self,
        journal_id: &str,
        from: Option<&str>,
        to: Option<&str>,
    ) -> rusqlite::Result<Vec<i64>> {
        let journal = journal_id.to_string();
        let (from, to) = (from.map(str::to_string), to.map(str::to_string));
        self.read_blocking(move |db| db.date_text_ids(&journal, from.as_deref(), to.as_deref()))
            .map_err(db_error)
    }
    fn marked_ids(&self, journal_id: &str, field: &str) -> rusqlite::Result<Vec<i64>> {
        let (journal, field) = (journal_id.to_string(), field.to_string());
        self.read_blocking(move |db| db.marked_ids(&journal, &field))
            .map_err(db_error)
    }
    fn reference_ids(&self, journal_id: &str, needle: &str) -> rusqlite::Result<Vec<i64>> {
        let (journal, needle) = (journal_id.to_string(), needle.to_string());
        self.read_blocking(move |db| db.reference_ids(&journal, &needle))
            .map_err(db_error)
    }
}

/// Wynik zapytania: `id` w kolejności wyświetlania.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryResult {
    pub ids: Vec<i64>,
    /// Rewizja indeksu, na której policzono wynik.
    pub revision: u64,
}

impl QueryResult {
    /// Liczba wyników (moc zbioru, bez drugiego zapytania).
    #[must_use]
    pub fn total(&self) -> usize {
        self.ids.len()
    }

    /// `id` strony `page` po `page_size` wierszy (`page_size == 0`: wszystkie).
    #[must_use]
    pub fn page(&self, page: usize, page_size: usize) -> &[i64] {
        if page_size == 0 {
            return &self.ids;
        }
        let start = page.saturating_mul(page_size).min(self.ids.len());
        let end = start.saturating_add(page_size).min(self.ids.len());
        &self.ids[start..end]
    }
}

/// Anulowanie (np. nowsza generacja żądania w workerze widoku).
pub type Cancel<'a> = &'a dyn Fn() -> bool;

/// Data `YYYYMMDD` i czas `HHMMSS` z `chrono_utc` (UTC, kalendarz gregoriański).
fn civil_digits(chrono: i64) -> ([u8; 8], [u8; 6]) {
    let days = chrono.div_euclid(86_400);
    let secs = chrono.rem_euclid(86_400);
    // Howard Hinnant, `civil_from_days`.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    let mut date = [b'0'; 8];
    let mut time = [b'0'; 6];
    let put = |out: &mut [u8], mut value: i64| {
        for slot in out.iter_mut().rev() {
            *slot = b'0' + (value.rem_euclid(10)) as u8;
            value /= 10;
        }
    };
    put(&mut date[0..4], year);
    put(&mut date[4..6], month);
    put(&mut date[6..8], day);
    put(&mut time[0..2], secs / 3600);
    put(&mut time[2..4], (secs / 60) % 60);
    put(&mut time[4..6], secs % 60);
    (date, time)
}

/// Data bez `-` i czas rekordu, jak widzi je stara ścieżka (`qso_date`, `time_on`).
fn date_and_time(index: &LogIndex, entry: &IndexEntry) -> (String, String) {
    if entry.chrono_utc == NO_CHRONO {
        return index.raw_time(entry.id).map_or_else(
            || (String::new(), String::new()),
            |raw| (raw.qso_date.replace('-', ""), raw.time_on.clone()),
        );
    }
    let (date, time) = civil_digits(entry.chrono_utc);
    (
        String::from_utf8_lossy(&date).into_owned(),
        String::from_utf8_lossy(&time).into_owned(),
    )
}

/// Data QSO bez `-` (cyfry `RRRRMMDD`; dla `chrono_utc = NULL` surowa data bez `-`).
#[must_use]
pub fn entry_date(index: &LogIndex, entry: &IndexEntry) -> String {
    date_and_time(index, entry).0
}

/// Klucz sortowania kolumny daty (jak GUI: pierwsze 8 i 6 cyfr, potem `id`).
fn date_sort_key(index: &LogIndex, entry: &IndexEntry) -> ([u8; 8], [u8; 6], i64) {
    if entry.chrono_utc == NO_CHRONO {
        let (date, time) = index
            .raw_time(entry.id)
            .map_or(([b'0'; 8], [b'0'; 6]), |raw| {
                (
                    leading_digits::<8>(&raw.qso_date),
                    leading_digits::<6>(&raw.time_on),
                )
            });
        return (date, time, entry.id);
    }
    let (date, time) = civil_digits(entry.chrono_utc);
    (date, time, entry.id)
}

/// Dopasowanie drill-down dla wpisu (maski internerów policzone raz).
struct DrillMatcher {
    drill: Drill,
    mask: Vec<bool>,
    /// Emisje klasy i numer znaku dla [`Drill::Worked`].
    modes: Vec<bool>,
    call: Option<u32>,
    month: String,
    hour: String,
}

impl DrillMatcher {
    fn new(index: &LogIndex, drill: &Drill) -> Self {
        let i = index.interners();
        let mask = match drill {
            Drill::Band(b) | Drill::Worked { band: b, .. } => {
                i.band.matching(|v| v.eq_ignore_ascii_case(b))
            }
            Drill::Mode(m) => i.mode.matching(|v| v.eq_ignore_ascii_case(m)),
            Drill::Country(c) => i.country.matching(|v| v.eq_ignore_ascii_case(c)),
            _ => Vec::new(),
        };
        let (modes, call) = match drill {
            Drill::Worked { call, class, .. } => (
                i.mode.matching(|v| mode_class(v) == *class),
                call.as_deref().and_then(|call| i.call.lookup(call)),
            ),
            _ => (Vec::new(), None),
        };
        Self {
            drill: drill.clone(),
            mask,
            modes,
            call,
            month: match drill {
                Drill::Month(m) => m.replace('-', ""),
                _ => String::new(),
            },
            hour: match drill {
                Drill::Hour(h) => format!("{h:02}"),
                _ => String::new(),
            },
        }
    }

    fn matches(&self, index: &LogIndex, e: &IndexEntry) -> bool {
        let hit = |id: usize| self.mask.get(id).copied().unwrap_or(false);
        match &self.drill {
            Drill::Band(_) => hit(usize::from(e.band)),
            Drill::Mode(_) => hit(usize::from(e.mode)),
            Drill::Country(_) => hit(usize::from(e.country)),
            Drill::Worked { call, dxcc, .. } => {
                let same_station = match call {
                    Some(_) => self.call == Some(e.call),
                    None => u32::from(e.dxcc) == *dxcc,
                };
                let class = self.modes.get(usize::from(e.mode)).copied();
                same_station && hit(usize::from(e.band)) && class.unwrap_or(false)
            }
            Drill::Month(_) => date_and_time(index, e).0.starts_with(&self.month),
            Drill::Hour(_) => {
                let (_, time) = date_and_time(index, e);
                time.chars().take(2).collect::<String>() == self.hour
            }
            Drill::Qsl(QslDrill::Lotw) => e.flags & flags::LOTW_Y != 0,
            Drill::Qsl(QslDrill::Eqsl) => e.flags & flags::EQSL_Y != 0,
            Drill::Qsl(QslDrill::Paper) => e.flags & flags::QSL_Y != 0,
            Drill::Qsl(QslDrill::None) => {
                e.flags & (flags::LOTW_Y | flags::EQSL_Y | flags::QSL_Y) == 0
            }
        }
    }
}

/// Dopasowanie szybkiego filtra (maski internerów + `id` z pól tekstowych bazy).
struct QuickMatcher {
    call: Vec<bool>,
    band: Vec<bool>,
    mode: Vec<bool>,
    country: Vec<bool>,
    grid: Vec<bool>,
    text_ids: HashSet<i64>,
}

impl QuickMatcher {
    fn matches(&self, e: &IndexEntry) -> bool {
        let hit = |mask: &[bool], id: usize| mask.get(id).copied().unwrap_or(false);
        hit(&self.call, e.call as usize)
            || hit(&self.band, usize::from(e.band))
            || hit(&self.mode, usize::from(e.mode))
            || hit(&self.country, usize::from(e.country))
            || hit(&self.grid, e.grid as usize)
            || self.text_ids.contains(&e.id)
    }
}

/// Filtr zaawansowany przełożony na indeks.
struct AdvancedMatcher {
    from: Option<i64>,
    to: Option<i64>,
    text_dates: Option<HashSet<i64>>,
    bands: Option<Vec<bool>>,
    modes: Option<Vec<bool>>,
    lotw: Option<bool>,
    eqsl: Option<bool>,
    qsl: Option<bool>,
    /// Pola dodatkowe: QSO z wartością `Y` i czy takich szukamy.
    marked: Vec<(HashSet<i64>, bool)>,
    text_ids: Option<HashSet<i64>>,
    reference_ids: Option<HashSet<i64>>,
}

impl AdvancedMatcher {
    fn new(
        index: &LogIndex,
        filter: &AdvancedQsoFilter,
        source: &dyn TextSource,
    ) -> rusqlite::Result<Self> {
        let journal = index.journal_id();
        let digits = |s: &Option<String>| {
            s.as_ref()
                .map(|v| v.chars().filter(char::is_ascii_digit).collect::<String>())
                .filter(|v| !v.is_empty())
        };
        let (from_digits, to_digits) = (digits(&filter.date_from), digits(&filter.date_to));
        let from = from_digits
            .as_deref()
            .and_then(|d| crate::core::database::schema::chrono_utc(d, "000000"));
        let to = to_digits
            .as_deref()
            .and_then(|d| crate::core::database::schema::chrono_utc(d, "235959"));
        let text_from = from_digits.filter(|_| from.is_none());
        let text_to = to_digits.filter(|_| to.is_none());
        let text_dates = if text_from.is_some() || text_to.is_some() {
            Some(
                source
                    .date_text_ids(journal, text_from.as_deref(), text_to.as_deref())?
                    .into_iter()
                    .collect(),
            )
        } else {
            None
        };
        let exact = |interner: &super::Interner, values: &[String]| {
            (!values.is_empty())
                .then(|| interner.matching(|v| values.iter().any(|w| w.eq_ignore_ascii_case(v))))
        };
        let text_ids = match filter
            .callsign_query
            .as_deref()
            .map(|q| q.trim().to_uppercase())
        {
            Some(q) if !q.is_empty() => {
                Some(source.advanced_text_ids(journal, &q)?.into_iter().collect())
            }
            _ => None,
        };
        let reference = filter.reference_query.as_deref().map(str::trim);
        let reference_ids = match reference.filter(|text| !text.is_empty()) {
            Some(text) => Some(source.reference_ids(journal, text)?.into_iter().collect()),
            None => None,
        };
        let mut marked = Vec::new();
        for (field, wanted) in filter.marks() {
            let ids = source.marked_ids(journal, field)?.into_iter().collect();
            marked.push((ids, wanted));
        }
        let i = index.interners();
        Ok(Self {
            from,
            to,
            text_dates,
            bands: exact(&i.band, &filter.bands),
            modes: exact(&i.mode, &filter.modes),
            lotw: filter.lotw_confirmed,
            eqsl: filter.eqsl_confirmed,
            qsl: filter.qsl_rcvd,
            marked,
            text_ids,
            reference_ids,
        })
    }

    fn matches(&self, e: &IndexEntry) -> bool {
        let in_mask = |mask: &Option<Vec<bool>>, id: usize| {
            mask.as_ref()
                .is_none_or(|m| m.get(id).copied().unwrap_or(false))
        };
        let flag = |want: Option<bool>, bit: u8| want.is_none_or(|w| (e.flags & bit != 0) == w);
        let has_chrono = e.chrono_utc != NO_CHRONO;
        self.from.is_none_or(|f| has_chrono && e.chrono_utc >= f)
            && self.to.is_none_or(|t| has_chrono && e.chrono_utc <= t)
            && self.text_dates.as_ref().is_none_or(|s| s.contains(&e.id))
            && in_mask(&self.bands, usize::from(e.band))
            && in_mask(&self.modes, usize::from(e.mode))
            && flag(self.lotw, flags::LOTW_Y)
            && flag(self.eqsl, flags::EQSL_Y)
            && flag(self.qsl, flags::QSL_Y)
            && self
                .marked
                .iter()
                .all(|(ids, wanted)| ids.contains(&e.id) == *wanted)
            && [&self.text_ids, &self.reference_ids]
                .into_iter()
                .flatten()
                .all(|ids| ids.contains(&e.id))
    }
}

/// Wykonuje zapytanie. `None`, gdy `cancel()` zgłosiło anulowanie między etapami.
pub fn run_query(
    index: &LogIndex,
    query: &LogQuery,
    source: &dyn TextSource,
    cancel: Cancel<'_>,
) -> rusqlite::Result<Option<QueryResult>> {
    let journal = index.journal_id();
    let needle = query.quick.trim().to_uppercase();
    let quick = if needle.is_empty() {
        None
    } else {
        let i = index.interners();
        let has = |v: &str| contains_case_insensitive(v, &needle);
        let mut text_ids: HashSet<i64> = source
            .quick_text_ids(journal, &needle)?
            .into_iter()
            .collect();
        // Jeden znak jest w prawie każdym polu, więc nic by nie zawęził.
        if needle.chars().count() > 1 {
            text_ids.extend(source.reference_ids(journal, &needle)?);
        }
        Some(QuickMatcher {
            call: i.call.matching(has),
            band: i.band.matching(has),
            mode: i.mode.matching(has),
            country: i.country.matching(has),
            grid: i.grid.matching(has),
            text_ids,
        })
    };
    if cancel() {
        return Ok(None);
    }
    let advanced = match &query.advanced {
        Some(filter) => Some(AdvancedMatcher::new(index, filter, source)?),
        None => None,
    };
    if cancel() {
        return Ok(None);
    }
    // `10B.1b` (pkt 13, klatka po zapisie @500k): bez filtrów, przy domyślnym sortowaniu (data
    // malejąco) i bez rekordów `chrono_utc = NULL` wynik to naturalny porządek bloków indeksu —
    // malejący klucz `(chrono_utc, id)` jest tym samym porządkiem co klucz daty
    // `(YYYYMMDD, HHMMSS, id)` malejąco (wartości `id` są unikalne). Bez 500k par kluczy,
    // `civil_digits()` i sortowania.
    if quick.is_none()
        && advanced.is_none()
        && query.drill.is_none()
        && query.sort.column == 0
        && !query.sort.ascending
        && index.has_no_invalid_chrono()
    {
        return Ok(Some(QueryResult {
            ids: index.entries().map(|e| e.id).collect(),
            revision: index.revision(),
        }));
    }
    let drill = query.drill.as_ref().map(|d| DrillMatcher::new(index, d));
    let mut selected: Vec<&IndexEntry> = index
        .entries()
        .filter(|e| {
            advanced.as_ref().is_none_or(|a| a.matches(e))
                && drill.as_ref().is_none_or(|d| d.matches(index, e))
                && quick.as_ref().is_none_or(|q| q.matches(e))
        })
        .collect();
    if cancel() {
        return Ok(None);
    }
    sort_entries(index, &mut selected, query.sort);
    if cancel() {
        return Ok(None);
    }
    Ok(Some(QueryResult {
        ids: selected.iter().map(|e| e.id).collect(),
        revision: index.revision(),
    }))
}

/// Sortowanie stabilne nad porządkiem indeksu (porządek dawnego bufora tabeli GUI sprzed
/// `v1.5.0` #10 — wyrocznia w `tests/support/log_view_oracle.rs`).
fn sort_entries(index: &LogIndex, entries: &mut [&IndexEntry], sort: SortSpec) {
    let i = index.interners();
    let by_rank = |ranks: Vec<u32>, field: fn(&IndexEntry) -> usize| {
        move |a: &&IndexEntry, b: &&IndexEntry| ranks.get(field(a)).cmp(&ranks.get(field(b)))
    };
    let directed = |ord: std::cmp::Ordering| if sort.ascending { ord } else { ord.reverse() };
    match sort.column {
        1 => {
            let cmp = by_rank(i.call.ranks(), |e| e.call as usize);
            entries.sort_by(|a, b| directed(cmp(a, b)));
        }
        2 => {
            let cmp = by_rank(i.band.ranks(), |e| usize::from(e.band));
            entries.sort_by(|a, b| directed(cmp(a, b)));
        }
        3 => {
            let cmp = by_rank(i.mode.ranks(), |e| usize::from(e.mode));
            entries.sort_by(|a, b| directed(cmp(a, b)));
        }
        4 => {
            let cmp = by_rank(i.country.ranks(), |e| usize::from(e.country));
            entries.sort_by(|a, b| directed(cmp(a, b)));
        }
        _ => {
            let mut keyed: Vec<(([u8; 8], [u8; 6], i64), &IndexEntry)> = entries
                .iter()
                .map(|e| (date_sort_key(index, e), *e))
                .collect();
            keyed.sort_by(|a, b| directed(a.0.cmp(&b.0)));
            for (slot, (_, e)) in entries.iter_mut().zip(keyed) {
                *slot = e;
            }
        }
    }
}

#[cfg(test)]
mod fast_path_tests {
    use super::*;
    use crate::core::database::LogDatabase;
    use crate::core::qso::QsoRecord;

    /// Wynik pełnej ścieżki (filtr + `sort_entries`) — wyrocznia szybkiej ścieżki.
    fn slow_ids(index: &LogIndex, sort: SortSpec) -> Vec<i64> {
        let mut entries: Vec<&IndexEntry> = index.entries().collect();
        sort_entries(index, &mut entries, sort);
        entries.iter().map(|e| e.id).collect()
    }

    /// `10B.1b` (pkt 13): szybka ścieżka domyślnego sortowania daje dokładnie wynik pełnego
    /// sortowania (także remisy w tej samej sekundzie i daty sprzed 1970), a z rekordem
    /// `chrono_utc = NULL` albo innym sortowaniem działa pełna ścieżka.
    #[test]
    fn default_sort_fast_path_equals_the_full_sort() {
        let db = LogDatabase::open_in_memory().unwrap();
        let mut rows = Vec::new();
        for n in 0..600u32 {
            let mut q = QsoRecord::new(format!("SP{}F{}", n % 7, n % 13), "20m", "CW");
            q.qso_date = format!("{}{:02}{:02}", 1960 + n % 70, 1 + n % 12, 1 + n % 28);
            // Co piąty rekord w tej samej sekundzie co poprzedni (remis rozstrzyga `id`).
            q.time_on = format!("{:02}{:02}00", (n / 5) % 24, (n / 5) % 60);
            q.journal_id = Some("DEFAULT".to_string());
            rows.push(q);
        }
        db.batch_insert_qsos(&rows).unwrap();
        let index = LogIndex::build(&db, "DEFAULT").unwrap();
        assert!(index.has_no_invalid_chrono());
        let query = LogQuery {
            sort: SortSpec {
                column: 0,
                ascending: false,
            },
            ..LogQuery::default()
        };
        let fast = run_query(&index, &query, &db, &|| false).unwrap().unwrap();
        assert_eq!(fast.ids, slow_ids(&index, query.sort));
        assert_eq!(fast.ids.len(), 600);

        // Rekord bez `chrono_utc`: szybka ścieżka nieaktywna, wynik nadal = pełne sortowanie.
        let mut bad = QsoRecord::new("SP0BAD", "20m", "CW");
        bad.qso_date = "2026XX01".to_string();
        bad.time_on = "120000".to_string();
        bad.journal_id = Some("DEFAULT".to_string());
        db.insert_qso(&bad).unwrap();
        let index = LogIndex::build(&db, "DEFAULT").unwrap();
        assert!(!index.has_no_invalid_chrono());
        let full = run_query(&index, &query, &db, &|| false).unwrap().unwrap();
        assert_eq!(full.ids, slow_ids(&index, query.sort));
        let ascending = LogQuery {
            sort: SortSpec {
                column: 0,
                ascending: true,
            },
            ..LogQuery::default()
        };
        let asc = run_query(&index, &ascending, &db, &|| false)
            .unwrap()
            .unwrap();
        assert_eq!(asc.ids, slow_ids(&index, ascending.sort));
    }
}
