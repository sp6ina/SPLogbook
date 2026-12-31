// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Plik Call History w formacie N1MM+ (`v1.6.0`, Bramka `#2`): odczyt strumieniowy z limitami,
//! zapis i wyszukiwanie znaku. Nic nie ginie po cichu: pominięte wiersze, powtórzenia oraz
//! nieznane kolumny i dyrektywy są w [`Report`], a nieznane kolumny zostają przy znaku.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};

/// Kolumny formatu w kolejności obowiązującej bez dyrektywy `!!Order!!`.
const NAMES: [&str; 15] = [
    "Call",
    "Name",
    "Loc1",
    "Loc2",
    "Sect",
    "State",
    "CK",
    "BirthDate",
    "Exch1",
    "Misc",
    "Power",
    "CqZone",
    "ITUZone",
    "UserText",
    "LastUpdateNote",
];

/// Znana kolumna; wartość to jej miejsce w [`NAMES`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u16)]
pub enum Column {
    Call,
    Name,
    Loc1,
    Loc2,
    Sect,
    State,
    Ck,
    BirthDate,
    Exch1,
    Misc,
    Power,
    CqZone,
    ItuZone,
    UserText,
    LastUpdateNote,
}

const USER_TEXT: u16 = Column::UserText as u16;

/// Granice odczytu; plik ponad limit bajtów lub wierszy jest odrzucany w całości.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub bytes: u64,
    pub lines: usize,
    pub line_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            bytes: 64 * 1024 * 1024,
            lines: 1_000_000,
            line_bytes: 4096,
        }
    }
}

/// Najwięcej pominiętych wierszy opisanych z osobna; liczba w podsumowaniu jest pełna.
const MAX_SKIPPED_LISTED: usize = 200;
/// Najwięcej nieznanych nazw (kolumn, dyrektyw, etykiet) w podsumowaniu i kolumn w pliku.
const MAX_NAMES: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    /// Wiersz dłuższy niż limit.
    TooLong,
    /// Pole znaku jest puste albo kolejność kolumn nie ma znaku.
    NoCall,
    /// Pole znaku nie wygląda na znak.
    NotACall,
}

/// Podsumowanie odczytu.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    pub calls: usize,
    /// Wiersze ze znakiem, który był już wcześniej w pliku (obowiązuje ostatni).
    pub duplicates: usize,
    pub skipped: usize,
    /// Pierwsze pominięte wiersze: numer (od 1) i powód.
    pub skipped_lines: Vec<(usize, SkipReason)>,
    pub unknown_columns: Vec<String>,
    pub unknown_directives: Vec<String>,
    /// Treść linii `#`: nazwy zawodów, do których należy plik.
    pub labels: Vec<String>,
    /// Plik nie jest w UTF-8 i odczytano go jako Windows-1252.
    pub windows_1252: bool,
}

#[derive(Debug)]
pub enum ReadError {
    Io(std::io::Error),
    TooBig,
    TooManyLines,
    /// Plik nie ma ani jednego znaku.
    Empty,
    Cancelled,
}

impl std::fmt::Display for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "{e}"),
            Self::TooBig => f.write_str("file too big"),
            Self::TooManyLines => f.write_str("too many lines"),
            Self::Empty => f.write_str("no callsigns"),
            Self::Cancelled => f.write_str("cancelled"),
        }
    }
}

impl std::error::Error for ReadError {}

impl From<std::io::Error> for ReadError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

/// Fragment wspólnego tekstu [`CallHistory::text`].
#[derive(Debug, Clone, Copy)]
struct Span {
    start: u32,
    len: u16,
}

#[derive(Debug, Clone, Copy)]
struct Field {
    column: u16,
    value: Span,
}

#[derive(Debug, Clone, Copy)]
struct Entry {
    call: Span,
    fields: Span,
}

/// Wczytana historia: jeden wspólny tekst i tablice stałych rekordów, wpisy według znaku.
#[derive(Debug, Default)]
pub struct CallHistory {
    text: String,
    /// Nazwy kolumn; po znanych stoją nieznane z pliku.
    columns: Vec<String>,
    fields: Vec<Field>,
    entries: Vec<Entry>,
}

/// Wiersz historii jednego znaku.
#[derive(Debug, Clone, Copy)]
pub struct Row<'a> {
    history: &'a CallHistory,
    entry: Entry,
}

impl<'a> Row<'a> {
    #[must_use]
    pub fn call(&self) -> &'a str {
        self.history.str(self.entry.call)
    }

    /// Wartość znanej kolumny; pusta, gdy jej nie ma.
    #[must_use]
    pub fn get(&self, column: Column) -> &'a str {
        self.fields()
            .iter()
            .find(|f| f.column == column as u16)
            .map_or("", |f| self.history.str(f.value))
    }

    /// Wszystkie niepuste wartości z nazwami kolumn, także nieznanych, w kolejności pliku.
    pub fn values(&self) -> impl Iterator<Item = (&'a str, &'a str)> + use<'a> {
        let history = self.history;
        self.fields().iter().map(move |f| {
            let name = history.columns.get(f.column as usize);
            (name.map_or("", String::as_str), history.str(f.value))
        })
    }

    fn fields(&self) -> &'a [Field] {
        let first = self.entry.fields.start as usize;
        &self.history.fields[first..first + self.entry.fields.len as usize]
    }
}

impl CallHistory {
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Pamięć danych w bajtach.
    #[must_use]
    pub fn memory_bytes(&self) -> usize {
        self.text.capacity()
            + self.fields.capacity() * size_of::<Field>()
            + self.entries.capacity() * size_of::<Entry>()
    }

    fn str(&self, span: Span) -> &str {
        let start = span.start as usize;
        &self.text[start..start + span.len as usize]
    }

    /// Wiersz dokładnie tego znaku (wielkie litery).
    #[must_use]
    pub fn get(&self, call: &str) -> Option<Row<'_>> {
        let at = self
            .entries
            .binary_search_by(|e| self.str(e.call).cmp(call))
            .ok()?;
        Some(self.row(self.entries[at]))
    }

    /// Wiersze według znaku.
    pub fn rows(&self) -> impl Iterator<Item = Row<'_>> {
        self.entries.iter().map(|entry| self.row(*entry))
    }

    /// Wiersze znaków zaczynających się od `prefix`, bez przeglądania pozostałych.
    pub fn starting_with<'a>(&'a self, prefix: &'a str) -> impl Iterator<Item = Row<'a>> {
        let from = self.entries.partition_point(|e| self.str(e.call) < prefix);
        self.entries[from..]
            .iter()
            .map(|entry| self.row(*entry))
            .take_while(move |row| row.call().starts_with(prefix))
    }

    fn user_text(&self, entry: Entry) -> String {
        let texts = self.row(entry).fields().iter();
        texts
            .filter(|field| field.column == USER_TEXT)
            .fold(String::new(), |text, field| {
                join_user_text(text, self.str(field.value))
            })
    }

    const fn row(&self, entry: Entry) -> Row<'_> {
        Row {
            history: self,
            entry,
        }
    }
}

/// Zbiera wiersze; ostatni wiersz znaku zastępuje poprzedni.
struct Builder {
    out: CallHistory,
    by_call: HashMap<Box<str>, usize>,
    /// `UserText` złączony z kilku wierszy znaku, według miejsca wpisu. Do wspólnego tekstu
    /// trafia raz, na końcu: zapisywany przy każdym wierszu rósłby z kwadratem ich liczby.
    user_text: HashMap<usize, String>,
}

impl Builder {
    fn new() -> Self {
        Self {
            out: CallHistory {
                columns: NAMES.iter().map(ToString::to_string).collect(),
                ..CallHistory::default()
            },
            by_call: HashMap::new(),
            user_text: HashMap::new(),
        }
    }

    /// Numer kolumny o podanej nazwie; nowa nazwa dostaje następny, a po limicie `None`.
    fn column(&mut self, name: &str) -> Option<u16> {
        let columns = &mut self.out.columns;
        if let Some(at) = columns.iter().position(|c| c.eq_ignore_ascii_case(name)) {
            return Some(at as u16);
        }
        if columns.len() >= NAMES.len() + MAX_NAMES {
            return None;
        }
        columns.push(name.to_string());
        Some((columns.len() - 1) as u16)
    }

    /// Miejsce wartości nie dłuższej niż [`MAX_VALUE`]; dłuższe pomija wywołujący.
    fn span(&mut self, value: &str) -> Span {
        let start = self.out.text.len() as u32;
        self.out.text.push_str(value);
        Span {
            start,
            len: value.len() as u16,
        }
    }

    /// Dodaje wiersz; `append` dopisuje `UserText` do tekstu z poprzednich wierszy znaku.
    /// Zwraca `true`, gdy znak już był.
    fn add(&mut self, call: &str, values: &[(u16, &str)], append: bool) -> bool {
        let known = self.by_call.get(call).copied();
        if let Some(at) = known {
            let earlier = self.user_text.remove(&at);
            let earlier = earlier.unwrap_or_else(|| self.out.user_text(self.out.entries[at]));
            if append && !earlier.is_empty() {
                let new = values.iter().filter(|(column, _)| *column == USER_TEXT);
                let joined = new.fold(earlier, |text, (_, new)| join_user_text(text, new));
                self.user_text.insert(at, joined);
            }
        }
        let first = self.out.fields.len();
        for &(column, value) in values {
            let value = self.span(value);
            self.out.fields.push(Field { column, value });
        }
        let fields = self.fields_from(first);
        if let Some(at) = known {
            self.out.entries[at].fields = fields;
            return true;
        }
        let entry = Entry {
            call: self.span(call),
            fields,
        };
        self.by_call.insert(call.into(), self.out.entries.len());
        self.out.entries.push(entry);
        false
    }

    fn fields_from(&self, first: usize) -> Span {
        Span {
            start: first as u32,
            len: (self.out.fields.len() - first) as u16,
        }
    }

    /// Wstawia złączone teksty na miejsce `UserText` z ostatniego wiersza znaku.
    fn write_user_texts(&mut self) {
        for (at, text) in std::mem::take(&mut self.user_text) {
            let Span { start, len } = self.out.entries[at].fields;
            let last_row = start as usize..start as usize + usize::from(len);
            let value = self.span(&text);
            let mut joined = Some(Field {
                column: USER_TEXT,
                value,
            });
            let first = self.out.fields.len();
            for index in last_row {
                let field = self.out.fields[index];
                if field.column == USER_TEXT {
                    self.out.fields.extend(joined.take());
                } else {
                    self.out.fields.push(field);
                }
            }
            self.out.fields.extend(joined);
            self.out.entries[at].fields = self.fields_from(first);
        }
    }

    fn finish(mut self) -> CallHistory {
        self.write_user_texts();
        let text = std::mem::take(&mut self.out.text);
        let call = |e: &Entry| &text[e.call.start as usize..][..e.call.len as usize];
        self.out
            .entries
            .sort_unstable_by(|a, b| call(a).cmp(call(b)));
        self.out.text = text;
        self.out.text.shrink_to_fit();
        self.out.fields.shrink_to_fit();
        self.out.entries.shrink_to_fit();
        self.out
    }
}

/// `UserText` z kolejnego wiersza dopisany do wcześniejszego, bez powtarzania tego samego.
fn join_user_text(mut text: String, new: &str) -> String {
    if !text.contains(new) {
        if !text.is_empty() {
            text.push(' ');
        }
        text.push_str(new);
    }
    // Długość pola mieści się w `u16` także po bardzo wielu powtórzeniach znaku.
    while text.len() > usize::from(u16::MAX) {
        text.pop();
    }
    text
}

/// Ustawienia z dyrektyw `!!…!!`, obowiązujące od miejsca ich wystąpienia.
struct Directives {
    /// Kolumna każdego pola wiersza; `None` = pole pomijane.
    order: Vec<Option<u16>>,
    append_user_text: bool,
    four_char_grid: bool,
    state_to_section: bool,
    only_50_states: bool,
    ontario_section: bool,
}

impl Default for Directives {
    fn default() -> Self {
        Self {
            order: (0..NAMES.len() as u16).map(Some).collect(),
            append_user_text: true,
            four_char_grid: false,
            state_to_section: false,
            only_50_states: false,
            ontario_section: false,
        }
    }
}

/// Czyta plik. `progress` dostaje liczbę przeczytanych bajtów; `false` przerywa odczyt.
pub fn read<R: Read + Seek>(
    mut source: R,
    limits: Limits,
    mut progress: impl FnMut(u64) -> bool,
) -> Result<(CallHistory, Report), ReadError> {
    if source.seek(SeekFrom::End(0))? > limits.bytes {
        return Err(ReadError::TooBig);
    }
    source.rewind()?;
    let mut report = Report {
        windows_1252: !is_utf8(&mut source)?,
        ..Report::default()
    };
    source.rewind()?;

    let mut lines = BufReader::new(source.take(limits.bytes));
    let mut builder = Builder::new();
    let mut directives = Directives::default();
    let mut bytes = Vec::new();
    let mut done = 0u64;
    for number in 1usize.. {
        bytes.clear();
        let (read, too_long) = read_line(&mut lines, &mut bytes, limits.line_bytes)?;
        if read == 0 {
            break;
        }
        if number > limits.lines {
            return Err(ReadError::TooManyLines);
        }
        done += read;
        if number.is_multiple_of(4096) && !progress(done) {
            return Err(ReadError::Cancelled);
        }
        if too_long {
            skip(&mut report, number, SkipReason::TooLong);
            continue;
        }
        let text = if report.windows_1252 {
            decode_windows_1252(&bytes)
        } else {
            String::from_utf8_lossy(&bytes).into_owned()
        };
        read_text(
            text.trim_start_matches('\u{feff}').trim(),
            number,
            &mut builder,
            &mut directives,
            &mut report,
        );
    }
    let history = builder.finish();
    report.calls = history.len();
    if history.is_empty() {
        return Err(ReadError::Empty);
    }
    Ok((history, report))
}

fn read_text(
    line: &str,
    number: usize,
    builder: &mut Builder,
    directives: &mut Directives,
    report: &mut Report,
) {
    if line.is_empty() {
        return;
    }
    if let Some(label) = line.strip_prefix('#') {
        note(&mut report.labels, label);
        return;
    }
    if let Some(rest) = line.strip_prefix("!!") {
        let (name, arguments) = rest.split_once("!!").unwrap_or((rest, ""));
        read_directive(name.trim(), arguments, builder, directives, report);
        return;
    }
    let mut call = String::new();
    let mut values: Vec<(u16, &str)> = Vec::new();
    for (index, value) in split(line).enumerate() {
        let column = if let Some(column) = directives.order.get(index) {
            *column
        } else if value.is_empty() {
            None
        } else {
            // Pole ponad kolejność z pliku: zostaje widoczne pod swoim numerem.
            let name = format!("#{}", index + 1);
            note(&mut report.unknown_columns, &name);
            builder.column(&name)
        };
        match column {
            Some(column) if column == Column::Call as u16 => call = value.to_uppercase(),
            Some(column) if !is_blank(column, value) => values.push((column, value)),
            _ => {}
        }
    }
    if call.is_empty() {
        skip(report, number, SkipReason::NoCall);
        return;
    }
    if !is_call(&call) {
        skip(report, number, SkipReason::NotACall);
        return;
    }
    apply_directives(&mut values, directives);
    if builder.add(&call, &values, directives.append_user_text) {
        report.duplicates += 1;
    }
}

fn read_directive(
    name: &str,
    arguments: &str,
    builder: &mut Builder,
    directives: &mut Directives,
    report: &mut Report,
) {
    match name.to_ascii_lowercase().as_str() {
        "order" => {
            let names = arguments.trim_start();
            let names = names.strip_prefix([',', ';']).unwrap_or(names);
            directives.order = split(names)
                .map(|name| {
                    if name.is_empty() {
                        return None;
                    }
                    let column = builder.column(name);
                    if !NAMES.iter().any(|known| known.eq_ignore_ascii_case(name)) {
                        note(&mut report.unknown_columns, name);
                    }
                    column
                })
                .collect();
        }
        "appendusertext" => directives.append_user_text = true,
        "noappendusertext" => directives.append_user_text = false,
        "fourchargridsq" => directives.four_char_grid = true,
        "mapstatetosect" => directives.state_to_section = true,
        "validate50state" => directives.only_50_states = true,
        "maponsection" => directives.ontario_section = true,
        // Program nigdy nie przenosi `Loc1` do `Loc2`, więc nie ma czego wyłączać.
        "noloc2altgrid" => {}
        _ => note(&mut report.unknown_directives, name),
    }
}

fn apply_directives(values: &mut Vec<(u16, &str)>, directives: &Directives) {
    let (sect, state) = (Column::Sect as u16, Column::State as u16);
    if directives.only_50_states {
        values.retain(|(column, value)| *column != state || is_one_of_50_states(value));
    }
    if directives.state_to_section
        && !values.iter().any(|(column, _)| *column == sect)
        && let Some(&(_, value)) = values.iter().find(|(column, _)| *column == state)
    {
        values.push((sect, value));
    }
    for (column, value) in values.iter_mut() {
        if directives.four_char_grid && [Column::Loc1 as u16, Column::Loc2 as u16].contains(column)
        {
            *value = value.get(..4).unwrap_or(value);
        }
        if directives.ontario_section
            && *column == sect
            && ["GTE", "ONN", "ONE", "ONS"].contains(&value.to_ascii_uppercase().as_str())
        {
            *value = "ON";
        }
    }
}

fn is_one_of_50_states(value: &str) -> bool {
    let state = value.to_ascii_uppercase();
    let more = ["AK", "HI"].contains(&state.as_str());
    more || (state != "DC"
        && crate::core::contest_multipliers::normalize_us_state(&state).is_some())
}

/// Pusta wartość, także zapisana tak, jak robi to eksport N1MM+ (`CK` −1, data 1900-01-01).
fn is_blank(column: u16, value: &str) -> bool {
    value.is_empty()
        || (column == Column::Ck as u16 && value == "-1")
        || (column == Column::BirthDate as u16 && value.starts_with("1900-01-01"))
}

/// Pola wiersza bez otaczających spacji. O separatorze decyduje pierwszy przecinek albo średnik.
fn split(line: &str) -> impl Iterator<Item = &str> {
    let separator = line.chars().find(|c| [',', ';'].contains(c));
    line.split(separator.unwrap_or(',')).map(str::trim)
}

fn is_call(call: &str) -> bool {
    (3..=20).contains(&call.len())
        && call.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'/')
        && call.bytes().any(|b| b.is_ascii_digit())
        && call.bytes().any(|b| b.is_ascii_alphabetic())
}

fn skip(report: &mut Report, line: usize, reason: SkipReason) {
    report.skipped += 1;
    if report.skipped_lines.len() < MAX_SKIPPED_LISTED {
        report.skipped_lines.push((line, reason));
    }
}

/// Zapamiętuje nazwę raz, bez względu na wielkość liter, najwyżej [`MAX_NAMES`].
fn note(names: &mut Vec<String>, name: &str) {
    let name = name.trim();
    let known = names.iter().any(|n| n.eq_ignore_ascii_case(name));
    if !name.is_empty() && !known && names.len() < MAX_NAMES {
        names.push(name.to_string());
    }
}

/// Czyta wiersz do `line`, najwyżej `limit` bajtów. Zwraca liczbę zużytych bajtów i to, czy
/// wiersz był dłuższy; jego reszta jest pomijana bez trzymania w pamięci.
fn read_line(
    input: &mut impl BufRead,
    line: &mut Vec<u8>,
    limit: usize,
) -> std::io::Result<(u64, bool)> {
    let mut total = 0;
    let mut too_long = false;
    loop {
        let chunk = input.fill_buf()?;
        if chunk.is_empty() {
            return Ok((total, too_long));
        }
        let end = chunk.iter().position(|b| *b == b'\n');
        let used = end.map_or(chunk.len(), |at| at + 1);
        if line.len() + used > limit + 2 {
            too_long = true;
        } else {
            line.extend_from_slice(&chunk[..used]);
        }
        total += used as u64;
        input.consume(used);
        if end.is_some() {
            return Ok((total, too_long));
        }
    }
}

fn is_utf8(input: &mut impl Read) -> std::io::Result<bool> {
    let mut buffer = vec![0u8; 64 * 1024];
    let mut kept = 0;
    loop {
        let read = input.read(&mut buffer[kept..])?;
        if read == 0 {
            return Ok(kept == 0);
        }
        let end = kept + read;
        match std::str::from_utf8(&buffer[..end]) {
            Ok(_) => kept = 0,
            // Znak przecięty końcem bufora: jego początek czeka na resztę.
            Err(e) if e.error_len().is_none() => {
                let valid = e.valid_up_to();
                buffer.copy_within(valid..end, 0);
                kept = end - valid;
            }
            Err(_) => return Ok(false),
        }
    }
}

/// Znaki Windows-1252 dla bajtów `0x80..=0x9F`; pozostałe są takie jak w Unicode.
const WINDOWS_1252: [char; 32] = [
    '\u{20ac}', '\u{81}', '\u{201a}', '\u{192}', '\u{201e}', '\u{2026}', '\u{2020}', '\u{2021}',
    '\u{2c6}', '\u{2030}', '\u{160}', '\u{2039}', '\u{152}', '\u{8d}', '\u{17d}', '\u{8f}',
    '\u{90}', '\u{2018}', '\u{2019}', '\u{201c}', '\u{201d}', '\u{2022}', '\u{2013}', '\u{2014}',
    '\u{2dc}', '\u{2122}', '\u{161}', '\u{203a}', '\u{153}', '\u{9d}', '\u{17e}', '\u{178}',
];

fn decode_windows_1252(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| match b {
            0x80..=0x9f => WINDOWS_1252[usize::from(b - 0x80)],
            _ => char::from(*b),
        })
        .collect()
}

/// Nazwa zawodów do porównania etykiet: same wielkie litery i cyfry, bez słowa `CONTEST`.
#[must_use]
pub fn contest_label(name: &str) -> String {
    let plain: String = name
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_uppercase())
        .collect();
    plain.replace("CONTEST", "")
}

/// Wiersz do zapisu: znak i wartości kolumn.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NewRow {
    pub call: String,
    pub values: Vec<(Column, String)>,
}

/// Najdłuższa wartość (bajty) z wierszy dziennika. Dłuższa nie jest częścią wymiany.
const MAX_VALUE: usize = 1024;

/// Historia z wierszy zebranych przez program (np. z własnego dziennika).
#[must_use]
pub fn from_rows(rows: &[NewRow]) -> CallHistory {
    let mut builder = Builder::new();
    for row in rows.iter().filter(|row| row.call.len() <= MAX_VALUE) {
        let values: Vec<(u16, &str)> = row
            .values
            .iter()
            .filter(|(_, value)| value.len() <= MAX_VALUE)
            .map(|(column, value)| (*column as u16, value.as_str()))
            .collect();
        builder.add(&row.call, &values, false);
    }
    builder.finish()
}

/// Treść pliku Call History: linia `#` z zawodami, `!!Order!!` z użytymi kolumnami i wiersze
/// według znaku. Separatory i końce wierszy w wartościach stają się spacjami.
#[must_use]
pub fn write(label: &str, rows: &[NewRow]) -> String {
    use std::fmt::Write;
    let used: Vec<u16> = (1..NAMES.len() as u16)
        .filter(|column| {
            rows.iter()
                .any(|row| row.values.iter().any(|(c, _)| *c as u16 == *column))
        })
        .collect();
    let mut out = format!("# {}\r\n!!Order!!,Call", clean(label));
    for column in &used {
        let _ = write!(out, ",{}", NAMES[*column as usize]);
    }
    out.push_str("\r\n");
    let mut sorted: Vec<&NewRow> = rows.iter().collect();
    sorted.sort_by(|a, b| a.call.cmp(&b.call));
    for row in sorted {
        out.push_str(&row.call);
        for column in &used {
            let value = row.values.iter().find(|(c, _)| *c as u16 == *column);
            out.push(',');
            out.push_str(&value.map(|(_, v)| clean(v)).unwrap_or_default());
        }
        out.push_str("\r\n");
    }
    out
}

fn clean(value: &str) -> String {
    let plain = value.replace([',', ';', '\r', '\n'], " ");
    plain.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
#[path = "call_history_tests.rs"]
mod tests;
