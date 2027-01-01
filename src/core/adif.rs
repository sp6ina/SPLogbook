// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use crate::core::i18n::{Msg, key};
use crate::core::qso::QsoRecord;
use crate::core::xml::escape_xml as xml_escape;
use std::collections::HashMap;
use std::io::{BufRead, Read, Write};

/// Wspierana wersja specyfikacji ADIF.
pub const ADIF_VERSION: &str = "3.1.8";

#[derive(Debug)]
pub enum AdifError {
    Read(String),
    /// Plik większy niż [`MAX_ADIF_FILE_SIZE`].
    TooLarge,
    /// Nagłówek większy niż [`MAX_ADIF_HEADER_SIZE`].
    HeaderTooLarge,
}

impl std::fmt::Display for AdifError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Read(detail) => write!(f, "ADIF read error: {detail}"),
            Self::TooLarge => write!(f, "ADIF file over {MAX_ADIF_FILE_SIZE} B"),
            Self::HeaderTooLarge => write!(f, "ADIF header over {MAX_ADIF_HEADER_SIZE} B"),
        }
    }
}

impl std::error::Error for AdifError {}

impl AdifError {
    pub fn msg(&self) -> Msg {
        match self {
            Self::Read(detail) => Msg::new(key::ADIF_READ_ERROR).arg("detail", detail),
            Self::TooLarge => {
                Msg::new(key::ADIF_FILE_TOO_LARGE).arg("limit", MAX_ADIF_FILE_SIZE >> 20)
            }
            Self::HeaderTooLarge => {
                Msg::new(key::ADIF_HEADER_TOO_LARGE).arg("limit", MAX_ADIF_HEADER_SIZE >> 20)
            }
        }
    }
}

/// Maksymalny dopuszczalny rozmiar importowanego pliku ADIF (64 MiB).
pub const MAX_ADIF_FILE_SIZE: usize = 64 * 1024 * 1024;
/// Maksymalny dopuszczalny rozmiar nagłówka ADIF (1 MiB).
pub const MAX_ADIF_HEADER_SIZE: usize = 1024 * 1024;
/// Maksymalna dopuszczalna długość nazwy pola ADIF (64 bajty).
pub const MAX_ADIF_FIELD_NAME_LEN: usize = 64;
/// Maksymalna dopuszczalna deklarowana długość pojedynczej wartości pola (1 MiB).
pub const MAX_ADIF_FIELD_VALUE_LEN: usize = 1024 * 1024;
/// Maksymalna dopuszczalna liczba pól w pojedynczym rekordzie ADIF.
pub const MAX_ADIF_FIELDS_PER_RECORD: usize = 256;

#[derive(Debug, PartialEq, Eq)]
pub enum AdifRecordError {
    MissingCall,
    UnresolvableBand,
    MissingDate,
    MissingTime,
    /// Ta sama referencja POTA występuje w dwóch sprzecznych reprezentacjach.
    ConflictingPotaRepresentation(crate::core::award_refs::AwardRefConflict),
}

impl std::fmt::Display for AdifRecordError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingCall => write!(f, "brak wymaganego pola CALL."),
            Self::UnresolvableBand => write!(f, "brak pola BAND ani rozpoznawalnej FREQ."),
            Self::MissingDate => write!(f, "brak wymaganego pola QSO_DATE."),
            Self::MissingTime => write!(f, "brak wymaganego pola TIME_ON."),
            Self::ConflictingPotaRepresentation(conflict) => write!(f, "{}", conflict.message()),
        }
    }
}

/// Zwraca liczbę odczytanych znaków oraz ich łączną długość w bajtach UTF-8,
/// nie przekraczając `max_chars`.
fn take_chars_up_to(s: &str, max_chars: usize) -> (usize, usize) {
    let mut count = 0;
    let mut bytes_len = 0;
    for (offset, ch) in s.char_indices() {
        if count == max_chars {
            return (count, offset);
        }
        count += 1;
        bytes_len = offset + ch.len_utf8();
    }
    (count, bytes_len)
}

impl std::error::Error for AdifRecordError {}

/// ADIF 3.1.8 (IV.A) pozwala na dowolny tekst między wartością a następnym polem. Wartość sklejona
/// z dalszym tekstem wygląda jednak na źle podaną długość, więc uwaga musi być oddzielona.
fn text_after_value(value: &str, rest: &str) -> bool {
    !value.contains('<') && (rest.starts_with(char::is_whitespace) || rest.starts_with("//"))
}

/// Parser i generator formatu ADIF.
pub struct AdifEngine;

/// Postęp parsowania pliku ADIF.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParseProgress {
    /// Przeczytane rekordy, także odrzucone.
    pub records: usize,
    pub bytes: usize,
    pub total_bytes: usize,
}

/// Wynik importu ADIF wraz z pełnym raportem odrzuconych rekordów i błędów.
/// Tryb interpretacji długości pól w parserze ADIF.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AdifParseMode {
    /// Tryb ścisły (Strict): długości pól interpretowane są wyłącznie w bajtach UTF-8.
    /// Rozbieżność granic lub przecięcie wielobajtowego znaku UTF-8 powoduje odrzucenie rekordu.
    /// Parser nigdy nie przełącza jednostki na liczbę znaków.
    Strict,
    /// Tryb kompatybilności (Compatibility): domyślny tryb parsera. Stosuje kanoniczną długość bajtową;
    /// w razie wykrycia plików pochodzących z zewnętrznych logów stosujących długości znakowe
    /// stosuje bezpieczny fallback i rejestruje kontrolowane ostrzeżenie.
    #[default]
    Compatibility,
}

/// Ostrzeżenie wyemitowane przez parser w trybie kompatybilności.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdifCompatibilityWarning {
    /// Indeks rekordu (liczony od 1).
    pub record_index: usize,
    /// Nazwa pola, w którym wystąpiła rozbieżność.
    pub field_name: String,
    /// Offset bajtowy w tekście rekordu ADIF.
    pub byte_offset: usize,
    /// Zadeklarowana długość w tagu.
    pub declared_length: usize,
    /// Rzeczywista długość po zastosowaniu fallbacku w bajtach UTF-8.
    pub resolved_bytes: usize,
    /// Kategoria ostrzeżenia.
    pub warning_category: &'static str,
}

/// Uwaga importera o referencji dyplomowej, której nie da się przypisać do programu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdifReferenceNotice {
    /// Indeks rekordu (liczony od 1).
    pub record_index: usize,
    /// Czytelny opis problemu.
    pub message: String,
    /// Niepełna para `SIG`/`SIG_INFO`: wartość została w polach dodatkowych QSO.
    pub incomplete: bool,
}

/// Najwięcej wpisów jednej listy raportu: plik z milionami błędnych rekordów nie zajmie pamięci.
pub const MAX_REPORT_ENTRIES: usize = 1000;

/// Lista raportu z granicą; `omitted` to liczba wpisów, które się nie zmieściły.
struct Report<T> {
    entries: Vec<T>,
    omitted: usize,
}

impl<T> Default for Report<T> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            omitted: 0,
        }
    }
}

impl<T> Report<T> {
    fn push(&mut self, entry: T) {
        if self.entries.len() < MAX_REPORT_ENTRIES {
            self.entries.push(entry);
        } else {
            self.omitted += 1;
        }
    }
}

/// Wynik importu ADIF wraz z raportem odrzuconych rekordów i błędów.
pub struct AdifImportResult {
    /// Poprawnie sparsowane rekordy QSO.
    pub qsos: Vec<QsoRecord>,
    /// Liczba pomyślnie zaimportowanych rekordów (równa qsos.len()).
    pub imported: usize,
    /// Liczba rekordów odrzuconych (np. brak pola CALL).
    pub rejected: usize,
    /// Czytelne komunikaty o problemach napotkanych podczas parsowania.
    pub errors: Vec<String>,
    /// Ostrzeżenia trybu kompatybilności.
    pub compatibility_warnings: Vec<AdifCompatibilityWarning>,
    /// Uwagi o referencjach SOTA/POTA, których nie da się przypisać do programu (bez utraty roli).
    pub reference_notices: Vec<AdifReferenceNotice>,
}

impl AdifEngine {
    /// Parsuje strumień tekstowy ADIF do wektora rekordów QSO.
    /// Błędy odczytu są maskowane — użyj [`AdifEngine::parse_reader_with_report`],
    /// aby otrzymać pełny raport.
    pub fn parse_reader<R: BufRead>(reader: R) -> Vec<QsoRecord> {
        Self::parse_reader_with_report(reader)
            .map(|r| r.qsos)
            .unwrap_or_default()
    }

    /// Parsuje strumień ADIF i zwraca rekordy wraz z raportem błędów.
    /// Parsuje strumień ADIF w trybie kompatybilności i zwraca rekordy wraz z raportem.
    pub fn parse_reader_with_report<R: BufRead>(reader: R) -> Result<AdifImportResult, AdifError> {
        Self::parse_reader_with_mode(reader, AdifParseMode::Compatibility)
    }

    /// Parsuje strumień ADIF w zadanym trybie (Strict lub Compatibility) i zwraca rekordy wraz z raportem.
    pub fn parse_reader_with_mode<R: BufRead>(
        reader: R,
        mode: AdifParseMode,
    ) -> Result<AdifImportResult, AdifError> {
        Self::parse_reader_with_progress(reader, mode, &mut |_| true)
    }

    /// Jak [`Self::parse_reader_with_mode`]; po każdym rekordzie `on_record` dostaje postęp i
    /// zwraca `false`, gdy parsowanie ma się skończyć (wynik obejmuje wtedy tylko początek).
    pub fn parse_reader_with_progress<R: BufRead>(
        mut reader: R,
        mode: AdifParseMode,
        on_record: &mut dyn FnMut(ParseProgress) -> bool,
    ) -> Result<AdifImportResult, AdifError> {
        let mut content = String::new();
        reader
            .by_ref()
            .take((MAX_ADIF_FILE_SIZE + 1) as u64)
            .read_to_string(&mut content)
            .map_err(|e| AdifError::Read(e.to_string()))?;
        if content.len() > MAX_ADIF_FILE_SIZE {
            return Err(AdifError::TooLarge);
        }

        // Pomiń nagłówek (do znacznika <EOH>) bez alokacji kopii całego pliku. H-15: `<EOH>`
        // jest znacznikiem tylko przed pierwszym `<EOR>` i nigdy wewnątrz wartości pola.
        let header_end = find_header_end(&content);
        if header_end.is_some_and(|pos| pos > MAX_ADIF_HEADER_SIZE) {
            return Err(AdifError::HeaderTooLarge);
        }
        let body = if let Some(end_pos) = header_end {
            &content[end_pos..]
        } else {
            &content
        };

        let mut qsos = Vec::new();
        let mut errors = Report::default();
        let mut compatibility_warnings = Report::default();
        let mut reference_notices = Report::default();
        let mut rejected = 0usize;
        let mut record_index = 0usize;
        // Czy bieżący rekord zawiera błąd składni (np. nieprawidłowa długość pola).
        let mut record_has_error = false;

        // Pola są gromadzone do znacznika <EOR>, który zamyka rekord.
        let mut current_fields: HashMap<String, String> = HashMap::new();
        let bytes = body.as_bytes();
        let mut idx = 0;

        while idx < bytes.len() {
            if bytes[idx] == b'<' {
                // Numer czytanego rekordu, liczony od jednego.
                let current = record_index + 1;
                idx += 1;
                let start_tag = idx;
                while idx < bytes.len() && bytes[idx] != b'>' {
                    idx += 1;
                }
                if idx >= bytes.len() {
                    break;
                }

                let tag_str = &body[start_tag..idx];
                idx += 1; // pomiń '>'

                let tag_upper = tag_str.trim().to_uppercase();
                if tag_upper == "EOR" {
                    record_index += 1;
                    if record_has_error {
                        rejected += 1;
                    } else {
                        match Self::fields_to_qso(&mut current_fields) {
                            Ok((qso, notices)) => {
                                qsos.push(qso);
                                for notice in notices {
                                    reference_notices.push(AdifReferenceNotice {
                                        record_index,
                                        message: notice.message(),
                                        incomplete: notice.is_incomplete(),
                                    });
                                }
                                if let Some(msg) =
                                    Self::missing_mode_error(&current_fields, record_index)
                                {
                                    errors.push(msg);
                                }
                            }
                            Err(reason) => {
                                rejected += 1;
                                errors.push(format!("Rekord {record_index} odrzucony: {reason}"));
                            }
                        }
                    }
                    current_fields.clear();
                    record_has_error = false;
                    let progress = ParseProgress {
                        records: record_index,
                        bytes: idx,
                        total_bytes: bytes.len(),
                    };
                    if !on_record(progress) {
                        break;
                    }
                    continue;
                }

                if tag_upper == "EOH" {
                    continue;
                }

                // Format tagu: NAZWA:DŁUGOŚĆ[:TYP]
                let parts: Vec<&str> = tag_str.split(':').collect();
                if parts.len() >= 2 {
                    let field_name = parts[0].trim().to_uppercase();
                    if field_name.is_empty() || field_name.len() > MAX_ADIF_FIELD_NAME_LEN {
                        errors.push(format!(
                            "Rekord {current}: nieprawidłowa lub zbyt długa nazwa pola ({field_name})."
                        ));
                        record_has_error = true;
                        continue;
                    }

                    if current_fields.len() >= MAX_ADIF_FIELDS_PER_RECORD {
                        errors.push(format!(
                            "Rekord {current}: przekroczono dopuszczalną liczbę pól na rekord ({MAX_ADIF_FIELDS_PER_RECORD})."
                        ));
                        record_has_error = true;
                        continue;
                    }

                    let length_str = parts[1].trim();
                    if length_str.starts_with('-') || length_str.starts_with('+') {
                        errors.push(format!(
                            "Rekord {current}: ujemna lub niepoprawna długość pola „{field_name}”."
                        ));
                        record_has_error = true;
                        continue;
                    }

                    if let Ok(length) = length_str.parse::<usize>() {
                        if length > MAX_ADIF_FIELD_VALUE_LEN {
                            errors.push(format!(
                                "Rekord {current}: pole „{field_name}” deklaruje długość {length} przekraczającą limit {MAX_ADIF_FIELD_VALUE_LEN}."
                            ));
                            record_has_error = true;
                            if let Some(next_eor) = find_tag_end_ci(bytes, idx, b"<EOR>") {
                                idx = next_eor.saturating_sub(5);
                            } else {
                                idx = bytes.len();
                            }
                            continue;
                        }

                        let start_val_idx = idx;
                        let byte_end_candidate = idx.checked_add(length);

                        let chosen_end = match mode {
                            AdifParseMode::Strict => {
                                // W trybie Strict długość jest ZAWSZE liczbą bajtów UTF-8.
                                // Cięcie musi być poprawną granicą znaku UTF-8 i mieścić się w buforze.
                                byte_end_candidate.filter(|&byte_end| {
                                    byte_end <= body.len() && body.is_char_boundary(byte_end)
                                })
                            }
                            AdifParseMode::Compatibility => {
                                // W trybie Compatibility:
                                // 1. Najpierw sprawdzamy kanoniczną długość bajtową:
                                //    musi być poprawną granicą UTF-8 i po ewentualnych białych znakach
                                //    trafiać w znacznik '<' lub koniec bufora.
                                let char_slice_info = take_chars_up_to(&body[idx..], length);
                                if let Some(end) = end_in_characters(&body[idx..], length) {
                                    compatibility_warnings.push(AdifCompatibilityWarning {
                                        record_index: record_index + 1,
                                        field_name: field_name.clone(),
                                        byte_offset: start_val_idx,
                                        declared_length: length,
                                        resolved_bytes: end,
                                        warning_category: "character_count_fallback",
                                    });
                                    Some(idx + end)
                                } else if let Some(byte_end) = byte_end_candidate {
                                    if byte_end <= body.len() && body.is_char_boundary(byte_end) {
                                        let remainder = &body[byte_end..];
                                        let hits_tag = remainder.starts_with('<')
                                            || remainder.trim_start().starts_with('<')
                                            || byte_end == body.len();
                                        if hits_tag {
                                            Some(byte_end)
                                        } else if char_slice_info.0 == length {
                                            let char_end = idx + char_slice_info.1;
                                            let char_val = &body[idx..char_end.min(body.len())];
                                            let contains_tag = char_val.contains('<');
                                            let remainder_char = &body[char_end.min(body.len())..];
                                            let char_hits_tag = remainder_char.starts_with('<')
                                                || remainder_char.trim_start().starts_with('<')
                                                || char_end == body.len();

                                            if char_end <= body.len()
                                                && !contains_tag
                                                && char_hits_tag
                                            {
                                                compatibility_warnings.push(AdifCompatibilityWarning {
                                                    record_index: record_index + 1,
                                                    field_name: field_name.clone(),
                                                    byte_offset: start_val_idx,
                                                    declared_length: length,
                                                    resolved_bytes: char_slice_info.1,
                                                    warning_category: "character_count_fallback",
                                                });
                                                Some(char_end)
                                            } else {
                                                text_after_value(&body[idx..byte_end], remainder)
                                                    .then_some(byte_end)
                                            }
                                        } else {
                                            text_after_value(&body[idx..byte_end], remainder)
                                                .then_some(byte_end)
                                        }
                                    } else if char_slice_info.0 == length {
                                        let char_end = idx + char_slice_info.1;
                                        let char_val = &body[idx..char_end.min(body.len())];
                                        let contains_tag = char_val.contains('<');
                                        if char_end <= body.len() && !contains_tag {
                                            compatibility_warnings.push(AdifCompatibilityWarning {
                                                record_index: record_index + 1,
                                                field_name: field_name.clone(),
                                                byte_offset: start_val_idx,
                                                declared_length: length,
                                                resolved_bytes: char_slice_info.1,
                                                warning_category: "character_count_fallback",
                                            });
                                            Some(char_end)
                                        } else {
                                            None
                                        }
                                    } else {
                                        None
                                    }
                                } else if char_slice_info.0 == length {
                                    let char_end = idx + char_slice_info.1;
                                    let char_val = &body[idx..char_end.min(body.len())];
                                    let contains_tag = char_val.contains('<');
                                    if char_end <= body.len() && !contains_tag {
                                        compatibility_warnings.push(AdifCompatibilityWarning {
                                            record_index: record_index + 1,
                                            field_name: field_name.clone(),
                                            byte_offset: start_val_idx,
                                            declared_length: length,
                                            resolved_bytes: char_slice_info.1,
                                            warning_category: "character_count_fallback",
                                        });
                                        Some(char_end)
                                    } else {
                                        None
                                    }
                                } else {
                                    None
                                }
                            }
                        };

                        let Some(end_idx) = chosen_end else {
                            errors.push(format!(
                                "Rekord {current}: pole „{field_name}” deklaruje {length} jednostek, ale dane są ucięte lub niepoprawne w UTF-8."
                            ));
                            record_has_error = true;
                            if let Some(next_eor) = find_tag_end_ci(bytes, idx, b"<EOR>") {
                                idx = next_eor.saturating_sub(5);
                            } else {
                                idx = bytes.len();
                            }
                            continue;
                        };

                        let val_str = &body[idx..end_idx];
                        let preserve_whitespace = matches!(
                            field_name.as_str(),
                            "COMMENT" | "NAME" | "QTH" | "NOTES" | "ADDRESS"
                        );
                        let value = if preserve_whitespace {
                            val_str.to_string()
                        } else {
                            val_str.trim().to_string()
                        };
                        current_fields.insert(field_name, value);
                        idx = end_idx;
                    } else {
                        errors.push(format!("Nieprawidłowa długość pola „{field_name}”."));
                        record_has_error = true;
                    }
                }
            } else {
                idx += 1;
            }
        }

        // Jeśli na końcu pliku pozostały niezatwierdzone pola bez <EOR>
        // (lub rekord z błędem składni, który nie został zamknięty znacznikiem)
        if !current_fields.is_empty() || record_has_error {
            record_index += 1;
            if record_has_error {
                rejected += 1;
            } else {
                match Self::fields_to_qso(&mut current_fields) {
                    Ok((qso, notices)) => {
                        qsos.push(qso);
                        for notice in notices {
                            reference_notices.push(AdifReferenceNotice {
                                record_index,
                                message: notice.message(),
                                incomplete: notice.is_incomplete(),
                            });
                        }
                        if let Some(msg) = Self::missing_mode_error(&current_fields, record_index) {
                            errors.push(msg);
                        }
                    }
                    Err(reason) => {
                        rejected += 1;
                        errors.push(format!("Rekord {record_index} odrzucony: {reason}"));
                    }
                }
            }
        }

        Ok(AdifImportResult {
            imported: qsos.len(),
            qsos,
            rejected,
            errors: {
                let omitted = errors.omitted;
                let mut errors = errors.entries;
                if omitted > 0 {
                    errors.push(format!("Pominięto dalsze komunikaty: {omitted}."));
                }
                errors
            },
            compatibility_warnings: compatibility_warnings.entries,
            reference_notices: reference_notices.entries,
        })
    }

    /// Mapuje nazwę emisji na kanoniczną parę `(MODE, Option<SUBMODE>)`.
    ///
    /// Normalizuje rozpoznane emisje cyfrowe oraz wartości dozwolone
    /// wyłącznie podczas importu. Nieznane pary MODE/SUBMODE pozostawia
    /// bez zmian, aby nie tracić danych z zewnętrznych logów.
    pub fn normalize_mode_submode(
        mode: &str,
        submode: Option<&str>,
    ) -> Option<(&'static str, Option<&'static str>)> {
        let mode_upper = mode.trim().to_uppercase();
        let sub = submode.map(|s| s.trim().to_uppercase());

        // MODE = MFSK: o emisji decyduje SUBMODE.
        if mode_upper == "MFSK" {
            if let Some(s) = sub.as_deref() {
                match s {
                    "FT4" => return Some(("FT4", None)),
                    "Q65" => return Some(("Q65", None)),
                    "FT8" => return Some(("FT8", None)),
                    "WSPR" => return Some(("WSPR", None)),
                    "MSK144" => return Some(("MSK144", None)),
                    "JT65" => return Some(("JT65", None)),
                    "JT9" => return Some(("JT9", None)),
                    _ => {
                        if let Some(v) = Self::jt65_submode(s) {
                            return Some(("JT65", Some(v)));
                        }
                        if let Some(v) = Self::jt9_submode(s) {
                            return Some(("JT9", Some(v)));
                        }
                    }
                }
            }
            // MFSK bez rozpoznanego SUBMODE — zachowaj bez zmian.
            return None;
        }

        // Emisje cyfrowe traktowane jako MODE.
        match mode_upper.as_str() {
            "FT8" => return Some(("FT8", None)),
            "FT4" => return Some(("FT4", None)),
            "Q65" => return Some(("Q65", None)),
            "WSPR" => return Some(("WSPR", None)),
            "MSK144" => return Some(("MSK144", None)),
            "JT65" => return Some(("JT65", sub.as_deref().and_then(Self::jt65_submode))),
            "JT9" => return Some(("JT9", sub.as_deref().and_then(Self::jt9_submode))),
            _ => {}
        }

        // Wartości import-only jako MODE, np. MODE=JT65A → JT65/JT65A.
        if let Some(v) = Self::jt65_submode(mode_upper.as_str()) {
            return Some(("JT65", Some(v)));
        }
        if let Some(v) = Self::jt9_submode(mode_upper.as_str()) {
            return Some(("JT9", Some(v)));
        }

        // Import-only MODE=PCW → CW/PCW.
        if mode_upper == "PCW" {
            return Some(("CW", Some("PCW")));
        }

        // Pozostałe emisje mapowane wyłącznie, gdy podano SUBMODE.
        // Sam MODE spoza powyższej listy nie jest normalizowany.
        if let Some(s) = sub.as_deref() {
            match s {
                // ADIF 3.1.7: submode'y MFSK.
                "FT2" => return Some(("MFSK", Some("FT2"))),
                "JS8" => return Some(("MFSK", Some("JS8"))),
                "FST4" => return Some(("MFSK", Some("FST4"))),
                "FST4W" => return Some(("MFSK", Some("FST4W"))),
                "MFSK4" => return Some(("MFSK", Some("MFSK4"))),
                "MFSK8" => return Some(("MFSK", Some("MFSK8"))),
                "MFSK16" => return Some(("MFSK", Some("MFSK16"))),
                "MFSK32" => return Some(("MFSK", Some("MFSK32"))),
                "FSQCALL" => return Some(("MFSK", Some("FSQCALL"))),
                // DYNAMIC submodes
                "FREEDATA" => return Some(("DYNAMIC", Some("FREEDATA"))),
                "VARA HF" | "VARA_HF" => return Some(("DYNAMIC", Some("VARA HF"))),
                "VARA FM" | "VARA_FM" => return Some(("DYNAMIC", Some("VARA FM"))),
                "VARA SATELLITE" => return Some(("DYNAMIC", Some("VARA SATELLITE"))),
                // OFDM i submode'y RIBBIT
                "RIBBIT_PIX" => return Some(("OFDM", Some("RIBBIT_PIX"))),
                "RIBBIT_SMS" => return Some(("OFDM", Some("RIBBIT_SMS"))),
                // SCAMP submodes dla FSK oraz MTONE
                "SCAMP_FAST" => return Some(("FSK", Some("SCAMP_FAST"))),
                "SCAMP_SLOW" => return Some(("FSK", Some("SCAMP_SLOW"))),
                "SCAMP_VSLOW" => return Some(("FSK", Some("SCAMP_VSLOW"))),
                "SCAMP_OO" => return Some(("MTONE", Some("SCAMP_OO"))),
                "SCAMP_OO_SLW" => return Some(("MTONE", Some("SCAMP_OO_SLW"))),
                // SSB submodes
                "USB" => return Some(("SSB", Some("USB"))),
                "LSB" => return Some(("SSB", Some("LSB"))),
                // PSK submodes
                "PSK31" | "BPSK31" => return Some(("PSK", Some("PSK31"))),
                "PSK63" | "BPSK63" => return Some(("PSK", Some("PSK63"))),
                "PSK125" | "BPSK125" => return Some(("PSK", Some("PSK125"))),
                "QPSK31" => return Some(("PSK", Some("QPSK31"))),
                "QPSK63" => return Some(("PSK", Some("QPSK63"))),
                "QPSK125" => return Some(("PSK", Some("QPSK125"))),
                // DIGITALVOICE submodes
                "DMR" => return Some(("DIGITALVOICE", Some("DMR"))),
                "C4FM" => return Some(("DIGITALVOICE", Some("C4FM"))),
                "DSTAR" | "D-STAR" => return Some(("DIGITALVOICE", Some("DSTAR"))),
                "FREEDV" => return Some(("DIGITALVOICE", Some("FREEDV"))),
                "M17" => return Some(("DIGITALVOICE", Some("M17"))),
                _ => {}
            }
        }

        None
    }

    /// Zwraca kanoniczną nazwę submode'u JT65 lub `None`.
    fn jt65_submode(value: &str) -> Option<&'static str> {
        match value {
            "JT65A" => Some("JT65A"),
            "JT65B" => Some("JT65B"),
            "JT65B2" => Some("JT65B2"),
            "JT65C" => Some("JT65C"),
            "JT65C2" => Some("JT65C2"),
            _ => None,
        }
    }

    /// Zwraca kanoniczną nazwę submode'u JT9 lub `None`.
    fn jt9_submode(value: &str) -> Option<&'static str> {
        match value {
            "JT9-1" => Some("JT9-1"),
            "JT9-2" => Some("JT9-2"),
            "JT9-5" => Some("JT9-5"),
            "JT9-10" => Some("JT9-10"),
            "JT9-30" => Some("JT9-30"),
            "JT9A" => Some("JT9A"),
            "JT9B" => Some("JT9B"),
            "JT9C" => Some("JT9C"),
            "JT9D" => Some("JT9D"),
            "JT9E" => Some("JT9E"),
            "JT9F" => Some("JT9F"),
            "JT9G" => Some("JT9G"),
            "JT9H" => Some("JT9H"),
            "JT9E FAST" => Some("JT9E FAST"),
            "JT9F FAST" => Some("JT9F FAST"),
            "JT9G FAST" => Some("JT9G FAST"),
            "JT9H FAST" => Some("JT9H FAST"),
            _ => None,
        }
    }

    /// Zwraca komunikat błędu, gdy rekord nie zawiera ani MODE, ani APP_LoTW_MODE.
    fn missing_mode_error(fields: &HashMap<String, String>, record_index: usize) -> Option<String> {
        let has_mode = fields.get("MODE").is_some_and(|m| !m.trim().is_empty());
        let has_lotw = fields
            .get("APP_LOTW_MODE")
            .is_some_and(|m| !m.trim().is_empty());
        if !has_mode && !has_lotw {
            Some(format!(
                "Rekord {record_index}: brak pola MODE i APP_LoTW_MODE — emisja pozostaje pusta."
            ))
        } else {
            None
        }
    }

    /// Konwertuje mapę pól ADIF na rekord QsoRecord.
    ///
    /// Referencje dyplomowe SOTA/POTA są odczytywane wyłącznie przez centralne,
    /// świadome stron mapowanie [`crate::core::award_refs::import_adif_references`],
    /// które rozpoznaje pola bezpośrednie i reprezentację SIG, scala reprezentacje
    /// zgodne i zgłasza konflikt przy sprzecznych — nigdy nie zamienia stron.
    ///
    /// Zwraca `Err` z komunikatem odrzucenia, gdy brakuje wymaganego pola CALL,
    /// gdy nie da się ustalić pasma (brak BAND i rozpoznawalnej FREQ) lub gdy
    /// referencje POTA są sprzeczne.
    fn fields_to_qso(
        fields: &mut HashMap<String, String>,
    ) -> Result<(QsoRecord, Vec<crate::core::award_refs::AwardRefNotice>), AdifRecordError> {
        let call = match fields.remove("CALL") {
            Some(c) if !c.is_empty() => c,
            _ => return Err(AdifRecordError::MissingCall),
        };

        let parsed_freq: Option<f64> = fields.get("FREQ").and_then(|f| f.parse().ok());
        let band = fields
            .remove("BAND")
            .filter(|b| !b.is_empty())
            .or_else(|| {
                parsed_freq
                    .filter(|f| f.is_finite() && *f > 0.0)
                    .and_then(|f_mhz| {
                        crate::core::bandplan::get_band_by_freq(
                            (f_mhz * 1_000_000.0).round() as u64,
                        )
                    })
                    .map(|b| b.name.to_string())
            })
            .ok_or(AdifRecordError::UnresolvableBand)?;
        // MODE → APP_LoTW_MODE → puste (rekord bez emisji).
        let mode = fields
            .get("MODE")
            .filter(|m| !m.trim().is_empty())
            .cloned()
            .or_else(|| {
                fields
                    .get("APP_LOTW_MODE")
                    .filter(|m| !m.trim().is_empty())
                    .cloned()
            })
            .unwrap_or_default();

        let qso_date = match fields.remove("QSO_DATE") {
            Some(d) if !d.trim().is_empty() => d,
            _ => return Err(AdifRecordError::MissingDate),
        };
        let time_on = match fields.remove("TIME_ON") {
            Some(t) if !t.trim().is_empty() => t,
            _ => return Err(AdifRecordError::MissingTime),
        };

        let mut qso = QsoRecord::new(call, band, mode);
        qso.qso_date = qso_date;
        qso.time_on = time_on;
        // Raport, którego nie ma w pliku, zostaje pusty.
        qso.rst_sent.clear();
        qso.rst_rcvd.clear();

        if let Some(sub) = fields.remove("SUBMODE").filter(|s| !s.is_empty()) {
            if let Some((norm_mode, norm_sub)) = Self::normalize_mode_submode(&qso.mode, Some(&sub))
            {
                qso.mode = norm_mode.to_string();
                qso.submode = norm_sub.map(str::to_string).or_else(|| {
                    (norm_mode == "JT65"
                        && matches!(
                            sub.as_str(),
                            "JT65A" | "JT65B" | "JT65B2" | "JT65C" | "JT65C2"
                        ))
                    .then_some(sub.clone())
                });
            } else {
                qso.submode = Some(sub);
            }
        } else if let Some((norm_mode, norm_sub)) = Self::normalize_mode_submode(&qso.mode, None) {
            qso.mode = norm_mode.to_string();
            qso.submode = norm_sub.map(str::to_string);
        }
        qso.time_off = fields.remove("TIME_OFF");
        qso.freq = parsed_freq;
        if let Some(f) = fields.get("FREQ_RX") {
            qso.freq_rx = f.parse().ok();
        }
        if let Some(rst) = fields.remove("RST_SENT") {
            qso.rst_sent = rst;
        }
        if let Some(rst) = fields.remove("RST_RCVD") {
            qso.rst_rcvd = rst;
        }
        qso.name = fields.remove("NAME");
        qso.qth = fields.remove("QTH");
        qso.gridsquare = fields.remove("GRIDSQUARE");
        qso.state = fields.remove("STATE");
        qso.iota = fields.remove("IOTA");
        // F-19: referencje SOTA/POTA wyłącznie przez centralne mapowanie stron. SIG pairs that
        // are not POTA are kept in their own columns instead of being dropped.
        crate::core::award_refs::drop_derived_wwff_sig(fields);
        let remote_sig = crate::core::award_refs::other_sig_pair(
            fields,
            crate::core::award_refs::StationSide::Remote,
        );
        let local_sig = crate::core::award_refs::other_sig_pair(
            fields,
            crate::core::award_refs::StationSide::Local,
        );
        let reference_import = crate::core::award_refs::import_adif_references(fields)
            .map_err(AdifRecordError::ConflictingPotaRepresentation)?;
        reference_import.references.apply_to_qso(&mut qso);
        if let Some((sig, info)) = remote_sig {
            qso.sig = Some(sig);
            qso.sig_info = info;
        }
        if let Some((sig, info)) = local_sig {
            qso.my_sig = Some(sig);
            qso.my_sig_info = info;
        }
        qso.vucc_grids = fields.remove("VUCC_GRIDS");
        qso.pga_ref = fields.remove("PGA_REF").or_else(|| fields.remove("PGA"));
        if let Some(dxcc) = fields.get("DXCC") {
            qso.dxcc = dxcc.parse().ok();
        }
        qso.country = fields.remove("COUNTRY");
        qso.continent = fields.remove("CONT");
        if let Some(cq) = fields.get("CQZ") {
            qso.cqz = cq.parse().ok();
        }
        if let Some(itu) = fields.get("ITUZ") {
            qso.ituz = itu.parse().ok();
        }
        qso.comment = fields.remove("COMMENT");
        if let Some(q) = fields.remove("QSL_SENT") {
            qso.qsl_sent = q;
        }
        if let Some(q) = fields.remove("QSL_RCVD") {
            qso.qsl_rcvd = normalize_received_status(&q);
        }
        qso.qsl_sent_date = fields.remove("QSLSDATE");
        qso.qsl_rcvd_date = fields.remove("QSLRDATE");
        if let Some(q) = fields.remove("LOTW_QSL_SENT") {
            qso.lotw_qsl_sent = q;
        }
        if let Some(q) = fields.remove("LOTW_QSL_RCVD") {
            qso.lotw_qsl_rcvd = normalize_received_status(&q);
        }
        // F20-R4: the LoTW report sends `APP_LoTW_RXQSL` (`YYYY-MM-DD HH:MM:SS`), never
        // `LOTW_QSLRDATE`; an explicit `LOTW_QSLRDATE` wins. Only a valid ADIF `Date` is kept.
        let lotw_rxqsl = fields.remove("APP_LOTW_RXQSL");
        qso.lotw_qslrdate = fields
            .remove("LOTW_QSLRDATE")
            .as_deref()
            .and_then(adif_date_part)
            .or_else(|| lotw_rxqsl.as_deref().and_then(adif_date_part));
        // F-20R / F20-R2: ADIF 3.1.8 `Date` — 8 cyfr, UTC, `YYYYMMDD`.
        qso.lotw_qslsdate = fields.remove("LOTW_QSLSDATE");
        if let Some(q) = fields.remove("EQSL_QSL_SENT") {
            qso.eqsl_qsl_sent = q;
        }
        if let Some(q) = fields.remove("EQSL_QSL_RCVD") {
            qso.eqsl_qsl_rcvd = normalize_received_status(&q);
        }
        // ADIF 3.1.8 „QSO Upload Status”: `Y` wysłane, `N` nie wysyłać, `M` zmienione po wysłaniu.
        qso.clublog_upload_status = fields.remove("CLUBLOG_QSO_UPLOAD_STATUS");
        qso.qrzcom_upload_status = fields.remove("QRZCOM_QSO_UPLOAD_STATUS");
        // H-15: `QSLRDATE` is the paper QSL date and is never copied into the eQSL date here;
        // only the eQSL inbox path (`mark_eqsl_confirmed_batch_report`) may fall back to it.
        qso.eqsl_qslrdate = fields
            .remove("EQSL_QSLRDATE")
            .as_deref()
            .and_then(adif_date_part);
        qso.eqsl_qslsdate = fields.remove("EQSL_QSLSDATE");
        qso.sat_name = fields.remove("SAT_NAME");
        qso.sat_mode = fields.remove("SAT_MODE");
        qso.prop_mode = fields.remove("PROP_MODE");
        if let Some(srx) = fields.get("SRX") {
            qso.srx = srx.parse().ok();
        }
        if let Some(stx) = fields.get("STX") {
            qso.stx = stx.parse().ok();
        }
        qso.srx_string = fields.remove("SRX_STRING");
        qso.stx_string = fields.remove("STX_STRING");
        qso.my_gridsquare = fields.remove("MY_GRIDSQUARE");
        qso.my_state = fields.remove("MY_STATE");
        qso.qsl_via = fields.remove("QSL_VIA");
        qso.qsl_manager = fields
            .remove("QSL_VIA_MANAGER")
            .or_else(|| fields.remove("QSL_MANAGER"));
        qso.tx_pwr = fields.remove("TX_PWR");
        qso.operator = fields.remove("OPERATOR");
        qso.station_callsign = fields.remove("STATION_CALLSIGN");
        qso.contest_id = fields.remove("CONTEST_ID");
        qso.my_rig = fields.remove("MY_RIG");
        qso.my_antenna = fields.remove("MY_ANTENNA");
        qso.cnty = fields.remove("CNTY");
        qso.wwff_ref = fields.remove("WWFF_REF");
        qso.my_wwff_ref = fields.remove("MY_WWFF_REF");
        qso.email = fields.remove("EMAIL");
        // Migracja 12: identyfikator nadajnika Cabrillo; wartość spoza `0..=9` zostaje polem dodatkowym.
        qso.tx_id = match fields.get(TX_ID_ADIF_FIELD).map(|v| v.trim().parse::<u8>()) {
            Some(Ok(tx_id)) if tx_id <= 9 => {
                fields.remove(TX_ID_ADIF_FIELD);
                Some(tx_id)
            }
            _ => None,
        };

        let mut extra_fields: Vec<(String, String)> = fields
            .iter()
            .filter(|(name, value)| {
                !value.is_empty() && !FIELDS_READ_IN_PLACE.contains(&name.as_str())
            })
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect();
        extra_fields.sort();
        qso.extra_fields = extra_fields;

        Ok((qso, reference_import.notices))
    }

    /// Eksportuje listę łączności do formatu ADIF.
    pub fn export_to_writer<W: Write>(qsos: &[QsoRecord], mut writer: W) -> std::io::Result<()> {
        Self::write_adif_header(&mut writer, &ExportHeader::of(qsos))?;
        for q in qsos {
            Self::write_adif_record(&mut writer, q)?;
        }
        Ok(())
    }

    /// Nagłówek ADI z deklaracjami pól `USERDEF`. Wspólny dla eksportu z wycinka i strumieniowego
    /// (`v1.5.0` #5).
    pub fn write_adif_header<W: Write>(
        mut writer: W,
        header: &ExportHeader,
    ) -> std::io::Result<()> {
        writeln!(writer, "SPLogbook ADIF {ADIF_VERSION} Export")?;
        writeln!(writer, "<ADIF_VER:{}>{}", ADIF_VERSION.len(), ADIF_VERSION)?;
        writeln!(writer, "<PROGRAMID:9>SPLogbook")?;
        writeln!(
            writer,
            "<PROGRAMVERSION:{}>{}",
            env!("CARGO_PKG_VERSION").len(),
            env!("CARGO_PKG_VERSION")
        )?;
        let own = header.own_fields(header.adif_pga, header.adif_qsl_manager);
        for (index, name) in own.enumerate() {
            writeln!(writer, "<USERDEF{}:{}:S>{name}", index + 1, name.len())?;
        }
        writeln!(writer, "<EOH>")
    }

    /// Jeden rekord ADI zakończony `<EOR>`.
    pub fn write_adif_record<W: Write>(mut writer: W, q: &QsoRecord) -> std::io::Result<()> {
        let fields = Self::qso_fields(q);
        for (tag, val) in &fields {
            Self::write_field(&mut writer, tag, val)?;
        }
        for (tag, val) in &q.extra_fields {
            let is_valid_tag =
                !tag.is_empty() && tag.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
            if is_valid_tag
                && !fields
                    .iter()
                    .any(|(known, _)| known.eq_ignore_ascii_case(tag))
            {
                Self::write_field(&mut writer, tag, val)?;
            }
        }
        writeln!(writer, "<EOR>")
    }

    /// Podstawowa emisja ADIF (`MODE`), np. `SSB` dla `USB` i `PSK` dla `PSK31`.
    #[must_use]
    pub fn base_mode(mode: &str, submode: Option<&str>) -> String {
        Self::canonical_export_mode(mode, submode).0
    }

    /// Zwraca uporządkowaną listę pól ADIF rekordu QSO jako pary `(nazwa, wartość)`.
    /// Kanoniczna para `(MODE, SUBMODE)` do eksportu wg ADIF 3.1.8.
    ///
    /// Wartości „import-only” (np. JS8, FT4, C4FM, PSK31, USB) nigdy nie trafiają do
    /// pola `MODE`: są przenoszone do `MODE` bazowego i `SUBMODE`.
    fn canonical_export_mode(mode: &str, submode: Option<&str>) -> (String, Option<String>) {
        const MFSK: &[&str] = &[
            "FST4", "FST4W", "FT2", "FT4", "FSQCALL", "JTMS", "JS8", "MFSK4", "MFSK8", "MFSK11",
            "MFSK16", "MFSK22", "MFSK31", "MFSK32", "MFSK64", "MFSK64L", "MFSK128", "MFSK128L",
            "Q65", "T10",
        ];
        const JT65_SUBMODES: &[&str] = &["JT65A", "JT65B", "JT65B2", "JT65C", "JT65C2"];
        const DIGITALVOICE: &[&str] = &["C4FM", "DMR", "DSTAR", "D-STAR", "FREEDV", "M17"];
        const PSK: &[&str] = &[
            "PSK31", "PSK63", "PSK63F", "PSK125", "PSK250", "PSK500", "PSK1000", "PSKAM10",
            "PSKAM31", "PSKAM32", "PSKAM50", "PSKAM100", "QPSK31", "QPSK63", "QPSK125", "QPSK250",
            "QPSK500", "BPSK31", "BPSK63", "BPSK125", "BPSK250", "BPSK500", "BPSK1000", "BPSK1250",
        ];
        let upper = mode.trim().to_ascii_uppercase();
        let sub = submode.map(|value| value.trim().to_ascii_uppercase());

        if JT65_SUBMODES.contains(&upper.as_str()) {
            return ("JT65".to_string(), Some(upper));
        }
        if upper == "JT65" {
            // JT65 jest podstawowym MODE, nie submode'em MFSK; wariant zostaje SUBMODE.
            let submode = sub.filter(|value| JT65_SUBMODES.contains(&value.as_str()));
            return ("JT65".to_string(), submode);
        }
        if MFSK.contains(&upper.as_str()) {
            // Wariant JT65B/JT9C itp. jest podtypem emisji bazowej.
            let submode = match sub.as_deref() {
                Some(value) if value.starts_with(&upper) => value.to_string(),
                _ => upper,
            };
            return ("MFSK".to_string(), Some(submode));
        }
        if DIGITALVOICE.contains(&upper.as_str()) {
            let submode = if upper == "D-STAR" {
                "DSTAR".to_string()
            } else {
                upper
            };
            return ("DIGITALVOICE".to_string(), Some(submode));
        }
        if PSK.contains(&upper.as_str()) {
            let canonical_sub = upper
                .strip_prefix("BPSK")
                .map_or(upper.clone(), |rate| format!("PSK{rate}"));
            return ("PSK".to_string(), Some(canonical_sub));
        }
        if upper == "PCW" {
            return ("CW".to_string(), Some("PCW".to_string()));
        }
        if upper == "USB" || upper == "LSB" {
            return ("SSB".to_string(), Some(upper));
        }
        (upper, sub)
    }

    fn qso_fields(q: &QsoRecord) -> Vec<(&'static str, String)> {
        let mut f: Vec<(&'static str, String)> = Vec::new();
        f.push(("CALL", q.callsign.clone()));
        f.push(("BAND", q.band.clone()));
        let (export_mode, export_submode) =
            Self::canonical_export_mode(&q.mode, q.submode.as_deref());
        // Starsze QSO mogą mieć nazwę z radia (`CW-U`, `RTTY-L`, `FM-N`). Rekord zostaje bez
        // zmian, a do pliku idzie emisja z ADIF.
        let export_mode = match crate::core::qso::log_mode_of_radio(&export_mode) {
            Some(mode @ ("CW" | "RTTY" | "FM" | "AM")) => mode.to_string(),
            _ => export_mode,
        };
        f.push(("MODE", export_mode));
        if let Some(v) = export_submode {
            f.push(("SUBMODE", v));
        }
        f.push(("QSO_DATE", q.adif_date()));
        f.push(("TIME_ON", q.adif_time()));
        if let Some(ref v) = q.time_off {
            f.push(("TIME_OFF", v.replace(':', "")));
        }
        if let Some(v) = q.freq {
            f.push(("FREQ", format!("{v:.6}")));
        }
        if let Some(v) = q.freq_rx {
            f.push(("FREQ_RX", format!("{v:.6}")));
        }
        f.push(("RST_SENT", q.rst_sent.clone()));
        f.push(("RST_RCVD", q.rst_rcvd.clone()));
        if let Some(ref v) = q.name {
            f.push(("NAME", v.clone()));
        }
        if let Some(ref v) = q.qth {
            f.push(("QTH", v.clone()));
        }
        if let Some(ref v) = q.gridsquare {
            f.push(("GRIDSQUARE", v.clone()));
        }
        if let Some(ref v) = q.state {
            f.push(("STATE", v.clone()));
        }
        if let Some(ref v) = q.iota {
            f.push(("IOTA", v.clone()));
        }
        // F-19: referencje SOTA/POTA wyłącznie przez centralne mapowanie stron; H-15: obok
        // innej aktywności w SIG/MY_SIG POTA idzie polami bezpośrednimi (bez drugiego SIG).
        f.extend(crate::core::award_refs::qso_reference_adif_fields(q));
        if let Some(ref v) = q.vucc_grids {
            f.push(("VUCC_GRIDS", v.clone()));
        }
        if let Some(ref v) = q.pga_ref {
            f.push(("PGA_REF", v.clone()));
        }
        if let Some(v) = q.dxcc {
            f.push(("DXCC", v.to_string()));
        }
        if let Some(ref v) = q.country {
            f.push(("COUNTRY", v.clone()));
        }
        if let Some(ref v) = q.continent {
            f.push(("CONT", v.clone()));
        }
        if let Some(v) = q.cqz {
            f.push(("CQZ", v.to_string()));
        }
        if let Some(v) = q.ituz {
            f.push(("ITUZ", v.to_string()));
        }
        if let Some(ref v) = q.comment {
            f.push(("COMMENT", v.clone()));
        }
        if let Some(ref v) = q.qsl_via {
            f.push(("QSL_VIA", v.clone()));
        }
        if let Some(ref v) = q.qsl_manager {
            f.push(("QSL_VIA_MANAGER", v.clone()));
        }
        if let Some(ref v) = q.sat_name {
            f.push(("SAT_NAME", v.clone()));
        }
        if let Some(ref v) = q.sat_mode {
            f.push(("SAT_MODE", v.clone()));
        }
        if let Some(ref v) = q.prop_mode {
            f.push(("PROP_MODE", v.clone()));
        }
        if let Some(v) = q.srx {
            f.push(("SRX", v.to_string()));
        }
        if let Some(v) = q.stx {
            f.push(("STX", v.to_string()));
        }
        if let Some(ref v) = q.srx_string {
            f.push(("SRX_STRING", v.clone()));
        }
        if let Some(ref v) = q.stx_string {
            f.push(("STX_STRING", v.clone()));
        }
        if let Some(ref v) = q.my_gridsquare {
            f.push(("MY_GRIDSQUARE", v.clone()));
        }
        if let Some(ref v) = q.my_state {
            f.push(("MY_STATE", v.clone()));
        }
        let qsl_rcvd = normalize_received_status(&q.qsl_rcvd);
        f.push(("QSL_SENT", q.qsl_sent.clone()));
        f.push(("QSL_RCVD", qsl_rcvd.clone()));
        if let Some(v) = Self::adif_sent_date(&q.qsl_sent, q.qsl_sent_date.as_deref()) {
            f.push(("QSLSDATE", v));
        }
        if let Some(v) = Self::adif_received_date(&qsl_rcvd, q.qsl_rcvd_date.as_deref()) {
            f.push(("QSLRDATE", v));
        }
        let lotw_rcvd = normalize_received_status(&q.lotw_qsl_rcvd);
        f.push(("LOTW_QSL_SENT", q.lotw_qsl_sent.clone()));
        f.push(("LOTW_QSL_RCVD", lotw_rcvd.clone()));
        if let Some(v) = Self::adif_received_date(&lotw_rcvd, q.lotw_qslrdate.as_deref()) {
            f.push(("LOTW_QSLRDATE", v));
        }
        // F-20R / F20-R2: `LOTW_QSLSDATE` jest zgodne z ADIF tylko wtedy, gdy
        // `LOTW_QSL_SENT` ∈ {Y, Q, I}; przy `N`/`R` pole nie jest emitowane.
        if let Some(v) = Self::adif_sent_date(&q.lotw_qsl_sent, q.lotw_qslsdate.as_deref()) {
            f.push(("LOTW_QSLSDATE", v));
        }
        let eqsl_rcvd = normalize_received_status(&q.eqsl_qsl_rcvd);
        f.push(("EQSL_QSL_SENT", q.eqsl_qsl_sent.clone()));
        f.push(("EQSL_QSL_RCVD", eqsl_rcvd.clone()));
        if let Some(v) = Self::adif_received_date(&eqsl_rcvd, q.eqsl_qslrdate.as_deref()) {
            f.push(("EQSL_QSLRDATE", v));
        }
        if let Some(v) = Self::adif_sent_date(&q.eqsl_qsl_sent, q.eqsl_qslsdate.as_deref()) {
            f.push(("EQSL_QSLSDATE", v));
        }
        for (tag, value) in [
            ("TX_PWR", &q.tx_pwr),
            ("OPERATOR", &q.operator),
            ("STATION_CALLSIGN", &q.station_callsign),
            ("CONTEST_ID", &q.contest_id),
            ("MY_RIG", &q.my_rig),
            ("MY_ANTENNA", &q.my_antenna),
            ("CNTY", &q.cnty),
            ("WWFF_REF", &q.wwff_ref),
            ("MY_WWFF_REF", &q.my_wwff_ref),
            ("EMAIL", &q.email),
            ("CLUBLOG_QSO_UPLOAD_STATUS", &q.clublog_upload_status),
            ("QRZCOM_QSO_UPLOAD_STATUS", &q.qrzcom_upload_status),
        ] {
            if let Some(v) = value {
                f.push((tag, v.clone()));
            }
        }
        if let Some(tx_id) = q.tx_id {
            f.push((TX_ID_ADIF_FIELD, tx_id.to_string()));
        }
        f.extend(crate::core::award_refs::other_sig_adif_fields(q));
        f
    }

    fn write_field<W: Write>(writer: &mut W, tag: &str, val: &str) -> std::io::Result<()> {
        if !val.is_empty() {
            write!(writer, "<{}:{}>{}", tag, val.len(), val)?;
        }
        Ok(())
    }

    /// Czy pole `*_QSLSDATE` jest zgodne z ADIF 3.1.8 przy danym statusie.
    ///
    /// Oficjalna specyfikacja: `LOTW_QSLSDATE` — "(only valid if LOTW_QSL_SENT
    /// is Y, Q, or I)"; `EQSL_QSLSDATE` — "(only valid if EQSL_QSL_SENT is Y, Q,
    /// or I)". Dzięki temu eksport nigdy nie emituje daty przy statusie `N`/`R`,
    /// a import zachowuje datę bez wymyślania statusu.
    ///
    /// Wartość jest emitowana wyłącznie wtedy, gdy po usunięciu separatorów
    /// powstaje poprawne `Date`: dokładnie 8 cyfr i rok co najmniej 1930.
    /// W przeciwnym razie pole jest pomijane — nigdy nie jest „naprawiane”
    /// przez wymyślenie daty.
    fn adif_sent_date(status: &str, date: Option<&str>) -> Option<String> {
        let normalized_status = status.trim().to_ascii_uppercase();
        if !matches!(normalized_status.as_str(), "Y" | "Q" | "I") {
            return None;
        }
        Self::valid_adif_date(date?)
    }

    /// Data otrzymania QSL jest ważna tylko przy statusie `Y`, `I` lub `V`
    /// (ADIF 3.1.8 §III.C.1).
    fn adif_received_date(status: &str, date: Option<&str>) -> Option<String> {
        let normalized_status = status.trim().to_ascii_uppercase();
        if !matches!(normalized_status.as_str(), "Y" | "I" | "V") {
            return None;
        }
        Self::valid_adif_date(date?)
    }

    fn valid_adif_date(date: &str) -> Option<String> {
        let normalized = date.trim().replace(['-', '.', '/'], "");
        let valid_format = normalized.len() == 8
            && normalized.chars().all(|c| c.is_ascii_digit())
            && normalized[..4]
                .parse::<u32>()
                .is_ok_and(|year| year >= 1930);
        valid_format.then_some(normalized)
    }

    fn write_xml_field<W: Write>(writer: &mut W, tag: &str, val: &str) -> std::io::Result<()> {
        if !val.is_empty() {
            writeln!(writer, "      <{}>{}</{}>", tag, xml_escape(val), tag)?;
        }
        Ok(())
    }

    /// Pole spoza mapowania w ADX (M-01): `APP_<PROGRAM>_<POLE>` jako element `APP` ze
    /// specyfikacji ADX, pozostałe jako element o nazwie pola. Nazwy spoza `[A-Za-z0-9_]`
    /// (albo niezaczynające się literą) są pomijane.
    fn write_xml_extra_field<W: Write>(
        writer: &mut W,
        tag: &str,
        val: &str,
    ) -> std::io::Result<()> {
        let valid = tag.bytes().next().is_some_and(|b| b.is_ascii_alphabetic())
            && tag.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
        if val.is_empty() || !valid {
            return Ok(());
        }
        let app = tag
            .get(..4)
            .filter(|prefix| prefix.eq_ignore_ascii_case("APP_"))
            .and_then(|_| tag[4..].split_once('_'))
            .filter(|(program, field)| !program.is_empty() && !field.is_empty());
        match app {
            Some((program, field)) => writeln!(
                writer,
                "      <APP PROGRAMID=\"{program}\" FIELDNAME=\"{field}\" TYPE=\"S\">{}</APP>",
                xml_escape(val)
            ),
            None if is_foreign_field(tag) => writeln!(
                writer,
                "      <USERDEF FIELDNAME=\"{}\">{}</USERDEF>",
                tag.to_ascii_uppercase(),
                xml_escape(val)
            ),
            None => writeln!(writer, "      <{tag}>{}</{tag}>", xml_escape(val)),
        }
    }

    /// Eksportuje rekordy do formatu ADX, czyli XML-owej odmiany ADIF.
    pub fn export_adx_to_writer<W: Write>(
        qsos: &[QsoRecord],
        mut writer: W,
    ) -> std::io::Result<()> {
        Self::write_adx_header(&mut writer, &ExportHeader::of(qsos))?;
        for q in qsos {
            Self::write_adx_record(&mut writer, q)?;
        }
        Self::write_adx_footer(&mut writer)
    }

    /// Nagłówek ADX do `<RECORDS>` włącznie, z deklaracjami pól `USERDEF`.
    pub fn write_adx_header<W: Write>(mut writer: W, header: &ExportHeader) -> std::io::Result<()> {
        writeln!(writer, "<?xml version=\"1.0\" encoding=\"UTF-8\"?>")?;
        writeln!(writer, "<ADX>")?;
        writeln!(writer, "  <HEADER>")?;
        writeln!(writer, "    <ADIF_VER>{ADIF_VERSION}</ADIF_VER>")?;
        writeln!(writer, "    <PROGRAMID>SPLogbook</PROGRAMID>")?;
        writeln!(
            writer,
            "    <PROGRAMVERSION>{}</PROGRAMVERSION>",
            env!("CARGO_PKG_VERSION")
        )?;
        let mut own = header
            .own_fields(header.adx_pga, header.adx_qsl_manager)
            .enumerate()
            .peekable();
        if own.peek().is_some() {
            writeln!(writer, "    <USERDEFS>")?;
            for (index, name) in own {
                writeln!(
                    writer,
                    "      <USERDEF FIELDID=\"{}\" TYPE=\"S\">{name}</USERDEF>",
                    index + 1
                )?;
            }
            writeln!(writer, "    </USERDEFS>")?;
        }
        writeln!(writer, "  </HEADER>")?;
        writeln!(writer, "  <RECORDS>")
    }

    /// Jeden rekord ADX.
    pub fn write_adx_record<W: Write>(mut writer: W, q: &QsoRecord) -> std::io::Result<()> {
        writeln!(writer, "    <RECORD>")?;
        let fields = Self::qso_fields(q);
        for (tag, val) in &fields {
            if *tag == TX_ID_ADIF_FIELD {
                // ADX zna pola programów tylko jako `<APP>`.
                Self::write_xml_extra_field(&mut writer, tag, val)?;
            } else if *tag == "PGA_REF" || *tag == "QSL_VIA_MANAGER" {
                writeln!(
                    writer,
                    "      <USERDEF FIELDNAME=\"{tag}\">{}</USERDEF>",
                    xml_escape(val)
                )?;
            } else {
                Self::write_xml_field(&mut writer, tag, val)?;
            }
        }
        // M-01: pola bez własnej kolumny (`qso_extra`), jak w eksporcie ADI.
        for (tag, val) in &q.extra_fields {
            if !fields
                .iter()
                .any(|(known, _)| known.eq_ignore_ascii_case(tag))
            {
                Self::write_xml_extra_field(&mut writer, tag, val)?;
            }
        }
        writeln!(writer, "    </RECORD>")?;
        Ok(())
    }

    /// Zamknięcie dokumentu ADX.
    pub fn write_adx_footer<W: Write>(mut writer: W) -> std::io::Result<()> {
        writeln!(writer, "  </RECORDS>")?;
        writeln!(writer, "</ADX>")
    }
}

/// Wartość pola `name` w eksporcie ADIF tego QSO.
pub(crate) fn field_of(qso: &QsoRecord, name: &str) -> Option<String> {
    let fields = AdifEngine::qso_fields(qso);
    let mut found = fields.into_iter().rev();
    found
        .find(|(tag, _)| tag.eq_ignore_ascii_case(name))
        .map(|(_, value)| value)
}

/// Czy tekst (po białych znakach) zaczyna się prawdziwym znacznikiem: polem z długością albo
/// końcem rekordu.
fn starts_with_field(text: &str) -> bool {
    let Some(tag) = text.trim_start().strip_prefix('<') else {
        return false;
    };
    let Some((tag, _)) = tag.split_once('>') else {
        return false;
    };
    let mut parts = tag.split(':');
    let name = parts.next().unwrap_or_default().trim();
    let named = !name.is_empty()
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'));
    let sized = parts.next().is_some_and(|size| {
        let size = size.trim();
        !size.is_empty() && size.bytes().all(|c| c.is_ascii_digit())
    });
    tag.trim().eq_ignore_ascii_case("EOR") || (named && sized)
}

/// Koniec wartości `value` o długości podanej w znakach zamiast w bajtach. Tylko wtedy, gdy
/// liczona w bajtach kończyłaby się przed tekstem `<…>`, który nie jest polem, a liczona w
/// znakach kończy się przed prawdziwym polem.
fn end_in_characters(value: &str, length: usize) -> Option<usize> {
    let after_bytes = value.get(length..)?;
    let (count, end) = take_chars_up_to(value, length);
    let lonely_bracket =
        after_bytes.trim_start().starts_with('<') && !starts_with_field(after_bytes);
    (count == length && end > length && lonely_bracket && starts_with_field(&value[end..]))
        .then_some(end)
}

/// Pola nagłówka ADI.
fn is_header_field(name: &str) -> bool {
    let name = name.trim().to_ascii_uppercase();
    matches!(
        name.as_str(),
        "ADIF_VER" | "CREATED_TIMESTAMP" | "PROGRAMID" | "PROGRAMVERSION"
    ) || name.starts_with("USERDEF")
        || name.starts_with("APP_")
}

/// Koniec nagłówka ADI (pozycja za `<EOH>`), szukany wyłącznie przed pierwszym `<EOR>` (H-15).
/// Wartości pól `<NAZWA:DŁUGOŚĆ>` są przeskakiwane w całości, więc `<EOH>` w treści pola (np.
/// w `COMMENT` pliku bez nagłówka albo w `PROGRAMID` nagłówka) nie ucina danych.
fn find_header_end(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'<' {
            index += 1;
            continue;
        }
        let close = index + 1 + bytes[index + 1..].iter().position(|&b| b == b'>')?;
        let tag = bytes[index + 1..close].trim_ascii();
        if tag.eq_ignore_ascii_case(b"EOH") {
            return Some(close + 1);
        }
        if tag.eq_ignore_ascii_case(b"EOR") {
            return None;
        }
        let length = tag
            .split(|&b| b == b':')
            .nth(1)
            .and_then(|digits| std::str::from_utf8(digits).ok())
            .and_then(|digits| digits.trim().parse::<usize>().ok())
            .unwrap_or(0);
        let start = close.saturating_add(1);
        let name = text.get(index + 1..close).unwrap_or_default();
        let name = name.split(':').next().unwrap_or_default();
        let in_characters = text
            .get(start..)
            .filter(|_| !is_header_field(name))
            .and_then(|value| end_in_characters(value, length));
        index = start.saturating_add(in_characters.unwrap_or(length));
    }
    None
}

fn find_tag_end_ci(bytes: &[u8], start: usize, tag: &[u8]) -> Option<usize> {
    bytes[start..]
        .windows(tag.len())
        .position(|w| w.eq_ignore_ascii_case(tag))
        .map(|pos| start + pos + tag.len())
}

/// Normalises a date to an ADIF 3.1.8 `Date` (`YYYYMMDD`, `1930 <= YYYY`, a real calendar day).
///
/// Accepts `YYYYMMDD` or `YYYY-MM-DD`, optionally followed by a time after a space or `T`
/// (the LoTW `APP_LoTW_RXQSL` timestamp is `YYYY-MM-DD HH:MM:SS`). Anything else is `None`:
/// a date is never invented.
/// Record fields that `fields_to_qso` reads without removing them from the map; they are
/// mapped to columns and must not be kept a second time as extra fields.
/// Pole ADIF identyfikatora nadajnika (Migracja 12, `QsoRecord::tx_id`).
pub const TX_ID_ADIF_FIELD: &str = "APP_SPLOGBOOK_TX_ID";

const FIELDS_READ_IN_PLACE: &[&str] = &[
    "FREQ",
    "FREQ_RX",
    "MODE",
    "APP_LOTW_MODE",
    "DXCC",
    "CQZ",
    "ITUZ",
    "SRX",
    "STX",
];

/// Status otrzymania QSL (`*_QSL_RCVD`) w postaci zapisywanej w dzienniku i eksportowanej:
/// bez białych znaków, wielkimi literami, a `V` (Verified, wartość tylko do importu) jako `Y`.
/// Liczniki dyplomów i zapytania uznają dokładnie `'Y'`.
#[must_use]
pub fn normalize_received_status(status: &str) -> String {
    let normalized = status.trim().to_ascii_uppercase();
    if normalized == "V" {
        "Y".to_string()
    } else {
        normalized
    }
}

pub fn adif_date_part(raw: &str) -> Option<String> {
    let head = raw.trim().split([' ', 'T']).next()?;
    let bytes = head.as_bytes();
    let digits = if bytes.len() == 10 && bytes[4] == b'-' && bytes[7] == b'-' {
        head.replace('-', "")
    } else {
        head.to_string()
    };
    if digits.len() != 8 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let date = jiff::civil::Date::strptime("%Y%m%d", &digits).ok()?;
    (date.year() >= 1930).then_some(digits)
}

pub fn parse_adif(content: &str) -> Vec<QsoRecord> {
    AdifEngine::parse_reader(std::io::Cursor::new(content.as_bytes()))
}

/// Parsuje tekst ADIF w określonym trybie (Strict lub Compatibility) i zwraca pełny raport.
pub fn parse_adif_with_mode(content: &str, mode: AdifParseMode) -> AdifImportResult {
    AdifEngine::parse_reader_with_mode(std::io::Cursor::new(content.as_bytes()), mode)
        .unwrap_or_else(|e| AdifImportResult {
            qsos: Vec::new(),
            imported: 0,
            rejected: 0,
            errors: vec![e.to_string()],
            compatibility_warnings: Vec::new(),
            reference_notices: Vec::new(),
        })
}

/// Parsuje tekst ADIF w domyślnym trybie kompatybilności i zwraca pełny raport.
pub fn parse_adif_with_report(content: &str) -> AdifImportResult {
    parse_adif_with_mode(content, AdifParseMode::Compatibility)
}

/// Pole innego programu: eksport musi je zadeklarować w nagłówku jako `USERDEF`.
fn is_foreign_field(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    let valid = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    !name.is_empty()
        && name.bytes().all(valid)
        && !name.starts_with("APP_")
        && !matches!(name.as_str(), "PGA_REF" | "QSL_VIA_MANAGER")
        && crate::core::adif_names::ADIF_QSO_FIELDS
            .binary_search(&name.as_str())
            .is_err()
}

/// Flagi nagłówków eksportu (pola `USERDEF`), zbierane rekord po rekordzie — także w eksporcie
/// strumieniowym (`v1.5.0` #5), który liczy je pierwszym przebiegiem po dzienniku.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExportHeader {
    /// ADI: któryś rekord ma niepusty `PGA_REF`.
    pub adif_pga: bool,
    /// ADI: któryś rekord ma niepusty menedżer QSL.
    pub adif_qsl_manager: bool,
    /// ADX: któryś rekord ma `PGA_REF` (także pusty).
    pub adx_pga: bool,
    /// ADX: któryś rekord ma menedżera QSL (także pustego).
    pub adx_qsl_manager: bool,
    /// Pola z innych programów (`qso_extra`), których nie ma w ADIF.
    pub foreign: std::collections::BTreeSet<String>,
}

impl ExportHeader {
    /// Uwzględnia jeden rekord.
    pub fn add(&mut self, q: &QsoRecord) {
        self.adif_pga |= q.pga_ref.as_deref().is_some_and(|v| !v.is_empty());
        self.adif_qsl_manager |= q.qsl_manager.as_deref().is_some_and(|v| !v.is_empty());
        self.adx_pga |= q.pga_ref.is_some();
        self.adx_qsl_manager |= q.qsl_manager.is_some();
        self.add_extras(&q.extra_fields);
    }

    /// Uwzględnia pola dodatkowe rekordu czytane osobno od niego.
    pub fn add_extras(&mut self, extras: &[(String, String)]) {
        for (name, value) in extras {
            if !value.is_empty() && is_foreign_field(name) {
                self.foreign.insert(name.to_ascii_uppercase());
            }
        }
    }

    /// Nazwy pól do zadeklarowania, w kolejności numerów.
    fn own_fields(&self, pga: bool, qsl_manager: bool) -> impl Iterator<Item = &str> {
        pga.then_some("PGA_REF")
            .into_iter()
            .chain(qsl_manager.then_some("QSL_VIA_MANAGER"))
            .chain(self.foreign.iter().map(String::as_str))
    }

    /// Flagi dla wycinka rekordów.
    #[must_use]
    pub fn of(qsos: &[QsoRecord]) -> Self {
        let mut header = Self::default();
        for q in qsos {
            header.add(q);
        }
        header
    }
}

/// QSO jako tekst ADIF. Pola idą takie, jakie są w rekordzie: stare QSO bez własnego znaku
/// uzupełnia wcześniej wywołujący (`core::own_station::fill_own_call`).
pub fn export_adif(qsos: &[QsoRecord]) -> String {
    let mut buffer = Vec::new();
    let _ = AdifEngine::export_to_writer(qsos, &mut buffer);
    String::from_utf8_lossy(&buffer).to_string()
}

pub fn export_adx(qsos: &[QsoRecord]) -> String {
    let mut buffer = Vec::new();
    let _ = AdifEngine::export_adx_to_writer(qsos, &mut buffer);
    String::from_utf8_lossy(&buffer).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_adif_roundtrip() {
        let mut qso = QsoRecord::new("SP6INA", "20m", "CW");
        qso.name = Some("Mariusz".to_string());
        qso.gridsquare = Some("JO81WA".to_string());
        qso.pga_ref = Some("WR01".to_string());

        let mut buffer = Vec::new();
        AdifEngine::export_to_writer(&[qso.clone()], &mut buffer).unwrap();

        let parsed = AdifEngine::parse_reader(buffer.as_slice());
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].callsign, "SP6INA");
        assert_eq!(parsed[0].band, "20m");
        assert_eq!(parsed[0].mode, "CW");
        assert_eq!(parsed[0].name.as_deref(), Some("Mariusz"));
        assert_eq!(parsed[0].gridsquare.as_deref(), Some("JO81WA"));
        assert_eq!(parsed[0].pga_ref.as_deref(), Some("WR01"));
    }

    #[test]
    fn test_adif_utf8_and_award_fields_roundtrip() {
        let mut qso = QsoRecord::new("SP6INA/P", "40m", "SSB");
        qso.name = Some("Stanisław".to_string());
        qso.qth = Some("Kraków".to_string());
        qso.comment = Some("Łączność terenowa z żółtym namiotem".to_string());
        qso.state = Some("CA".to_string());
        qso.iota = Some("EU-132".to_string());
        qso.sota_ref = Some("SP/BZ-001".to_string());
        qso.pota_ref = Some("PL-0042".to_string());
        qso.sat_name = Some("AO-91".to_string());
        qso.sat_mode = Some("V/U".to_string());
        qso.prop_mode = Some("SAT".to_string());
        qso.qsl_via = Some("DIRECT".to_string());
        qso.qsl_manager = Some("SP6IXU".to_string());
        qso.srx = Some(42);
        qso.stx = Some(7);
        qso.srx_string = Some("15".to_string());
        qso.stx_string = Some("SP".to_string());

        let mut buffer = Vec::new();
        AdifEngine::export_to_writer(&[qso.clone()], &mut buffer).unwrap();

        let parsed = AdifEngine::parse_reader(buffer.as_slice());
        assert_eq!(parsed.len(), 1);
        let p = &parsed[0];
        assert_eq!(p.callsign, "SP6INA/P");
        assert_eq!(p.name.as_deref(), Some("Stanisław"));
        assert_eq!(p.qth.as_deref(), Some("Kraków"));
        assert_eq!(
            p.comment.as_deref(),
            Some("Łączność terenowa z żółtym namiotem")
        );
        assert_eq!(p.state.as_deref(), Some("CA"));
        assert_eq!(p.iota.as_deref(), Some("EU-132"));
        assert_eq!(p.sota_ref.as_deref(), Some("SP/BZ-001"));
        assert_eq!(p.pota_ref.as_deref(), Some("PL-0042"));
        assert_eq!(p.sat_name.as_deref(), Some("AO-91"));
        assert_eq!(p.sat_mode.as_deref(), Some("V/U"));
        assert_eq!(p.prop_mode.as_deref(), Some("SAT"));
        assert_eq!(p.qsl_via.as_deref(), Some("DIRECT"));
        assert_eq!(p.qsl_manager.as_deref(), Some("SP6IXU"));
        assert_eq!(p.srx, Some(42));
        assert_eq!(p.stx, Some(7));
        assert_eq!(p.srx_string.as_deref(), Some("15"));
        assert_eq!(p.stx_string.as_deref(), Some("SP"));
    }

    #[test]
    fn test_adif_mode_submode_normalization() {
        let norm = |m: &str, s: Option<&str>| AdifEngine::normalize_mode_submode(m, s);

        // Standardowe pary (w tym MFSK + SUBMODE dla FT4/Q65).
        assert_eq!(norm("FT8", None), Some(("FT8", None)));
        assert_eq!(norm("FT4", None), Some(("FT4", None)));
        assert_eq!(norm("MFSK", Some("FT4")), Some(("FT4", None)));
        assert_eq!(norm("Q65", None), Some(("Q65", None)));
        assert_eq!(norm("MFSK", Some("Q65")), Some(("Q65", None)));
        assert_eq!(norm("WSPR", None), Some(("WSPR", None)));
        assert_eq!(norm("MSK144", None), Some(("MSK144", None)));
        assert_eq!(norm("JT65", None), Some(("JT65", None)));
        assert_eq!(norm("JT65", Some("JT65B")), Some(("JT65", Some("JT65B"))));
        assert_eq!(norm("JT9", None), Some(("JT9", None)));
        assert_eq!(
            norm("JT9", Some("JT9E FAST")),
            Some(("JT9", Some("JT9E FAST")))
        );

        // Postacie niestandardowe sprowadzane do kanonicznej.
        assert_eq!(norm("MFSK", Some("FT8")), Some(("FT8", None)));
        assert_eq!(norm("MFSK", Some("WSPR")), Some(("WSPR", None)));
        assert_eq!(norm("MFSK", Some("MSK144")), Some(("MSK144", None)));
        // Rozpoznany MODE wygrywa nad nieznanym SUBMODE.
        assert_eq!(norm("FT8", Some("FT4")), Some(("FT8", None)));

        // Wartości import-only jako MODE.
        assert_eq!(norm("JT65A", None), Some(("JT65", Some("JT65A"))));
        assert_eq!(norm("JT9E FAST", None), Some(("JT9", Some("JT9E FAST"))));

        // Nieznane wartości zachowane bez zmian (None).
        assert_eq!(norm("NOT_A_MODE", None), None);

        // Mapowanie z SUBMODE dla pozostałych emisji nadal działa.
        assert_eq!(norm("SSB", Some("USB")), Some(("SSB", Some("USB"))));
    }

    #[test]
    fn test_adif_export_import_mode_submode_roundtrip() {
        let cases: &[(&str, Option<&str>)] = &[
            ("FT8", None),
            ("FT4", None),
            ("Q65", None),
            ("JT65", None),
            ("JT65", Some("JT65B")),
            ("JT9", None),
            ("JT9", Some("JT9E FAST")),
            ("WSPR", None),
            ("MSK144", None),
        ];

        for &(mode, submode) in cases {
            let mut qso = QsoRecord::new("SP6INA", "20m", mode);
            qso.submode = submode.map(str::to_string);

            let mut buffer = Vec::new();
            AdifEngine::export_to_writer(&[qso], &mut buffer).unwrap();

            let parsed = AdifEngine::parse_reader(buffer.as_slice());
            assert_eq!(parsed.len(), 1, "mode={mode} submode={submode:?}");
            assert_eq!(parsed[0].mode, mode, "mode={mode} submode={submode:?}");
            assert_eq!(
                parsed[0].submode.as_deref(),
                submode,
                "mode={mode} submode={submode:?}"
            );
        }
    }

    #[test]
    fn test_adif_import_uses_app_lotw_mode_fallback() {
        let content = "<CALL:6>SP6INA<BAND:3>20m<APP_LOTW_MODE:3>FT4<QSO_DATE:8>20261018<TIME_ON:6>120000<EOR>";
        let report = parse_adif_with_report(content);
        assert_eq!(report.imported, 1);
        assert_eq!(report.qsos[0].mode, "FT4");
        assert_eq!(report.qsos[0].submode, None);
    }

    #[test]
    fn test_adif_import_without_mode_is_empty_and_reported() {
        let content = "<CALL:6>SP6INA<BAND:3>20m<QSO_DATE:8>20261018<TIME_ON:6>120000<EOR>";
        let report = parse_adif_with_report(content);
        assert_eq!(report.imported, 1);
        assert_eq!(report.qsos[0].mode, "");
        assert!(report.errors.iter().any(|e| e.contains("MODE")));
    }

    #[test]
    fn test_adif_import_cw_and_pcw_modes() {
        // MODE=CW → mode="CW", submode=None.
        let report = parse_adif_with_report(
            "<CALL:6>SP6INA<BAND:3>20m<MODE:2>CW<QSO_DATE:8>20261018<TIME_ON:6>120000<EOR>",
        );
        assert_eq!(report.qsos[0].mode, "CW");
        assert_eq!(report.qsos[0].submode, None);

        // MODE=CW + SUBMODE=PCW → mode="CW", submode=Some("PCW").
        let report = parse_adif_with_report(
            "<CALL:6>SP6INA<BAND:3>20m<MODE:2>CW<SUBMODE:3>PCW<QSO_DATE:8>20261018<TIME_ON:6>120000<EOR>",
        );
        assert_eq!(report.qsos[0].mode, "CW");
        assert_eq!(report.qsos[0].submode.as_deref(), Some("PCW"));

        // Tolerancyjny import MODE=PCW → mode="CW", submode=Some("PCW").
        let report = parse_adif_with_report(
            "<CALL:6>SP6INA<BAND:3>20m<MODE:3>PCW<QSO_DATE:8>20261018<TIME_ON:6>120000<EOR>",
        );
        assert_eq!(report.qsos[0].mode, "CW");
        assert_eq!(report.qsos[0].submode.as_deref(), Some("PCW"));
    }

    #[test]
    fn test_adif_export_cw_and_pcw() {
        // Zwykły CW → MODE=CW, bez SUBMODE.
        let qso = QsoRecord::new("SP6INA", "20m", "CW");
        let adif = export_adif(&[qso]);
        assert!(adif.contains("<MODE:2>CW"), "{adif}");
        assert!(!adif.contains("<SUBMODE:"), "{adif}");

        // PCW → MODE=CW, SUBMODE=PCW.
        let mut qso = QsoRecord::new("SP6INA", "20m", "CW");
        qso.submode = Some("PCW".to_string());
        let adif = export_adif(&[qso]);
        assert!(adif.contains("<MODE:2>CW"), "{adif}");
        assert!(adif.contains("<SUBMODE:3>PCW"), "{adif}");
    }

    #[test]
    fn test_adif_cw_pcw_roundtrip() {
        // Round-trip CW i PCW.
        let cases: &[(&str, Option<&str>)] = &[("CW", None), ("CW", Some("PCW"))];
        for &(mode, submode) in cases {
            let mut qso = QsoRecord::new("SP6INA", "20m", mode);
            qso.submode = submode.map(str::to_string);
            let adif = export_adif(&[qso]);
            let report = parse_adif_with_report(&adif);
            assert_eq!(report.qsos[0].mode, "CW", "mode={mode} submode={submode:?}");
            assert_eq!(
                report.qsos[0].submode.as_deref(),
                submode,
                "mode={mode} submode={submode:?}"
            );
        }
    }

    #[test]
    fn test_adif_mfsk_ft8_import_normalizes_and_reexports_as_ft8() {
        // MODE=MFSK + SUBMODE=FT8 → FT8/None; re-eksport → MODE=FT8 bez SUBMODE.
        let report = parse_adif_with_report(
            "<CALL:6>SP6INA<BAND:3>20m<MODE:4>MFSK<SUBMODE:3>FT8<QSO_DATE:8>20261018<TIME_ON:6>120000<EOR>",
        );
        assert_eq!(report.qsos[0].mode, "FT8");
        assert_eq!(report.qsos[0].submode, None);

        let adif = export_adif(&report.qsos);
        assert!(adif.contains("<MODE:3>FT8"), "{adif}");
        assert!(!adif.contains("<SUBMODE:"), "{adif}");
    }

    #[test]
    fn test_adif_app_lotw_mode_fallback_rules() {
        // APP_LOTW_MODE użyty wyłącznie przy braku MODE.
        let report = parse_adif_with_report(
            "<CALL:6>SP6INA<BAND:3>20m<APP_LOTW_MODE:3>FT4<QSO_DATE:8>20261018<TIME_ON:6>120000<EOR>",
        );
        assert_eq!(report.qsos[0].mode, "FT4");

        // MODE ma pierwszeństwo nad APP_LOTW_MODE.
        let report = parse_adif_with_report(
            "<CALL:6>SP6INA<BAND:3>20m<MODE:2>CW<APP_LOTW_MODE:3>FT4<QSO_DATE:8>20261018<TIME_ON:6>120000<EOR>",
        );
        assert_eq!(report.qsos[0].mode, "CW");

        // Pusta wartość APP_LOTW_MODE nie jest akceptowana → pusta emisja + błąd.
        let report = parse_adif_with_report(
            "<CALL:6>SP6INA<BAND:3>20m<APP_LOTW_MODE:0><QSO_DATE:8>20261018<TIME_ON:6>120000<EOR>",
        );
        assert_eq!(report.qsos[0].mode, "");
        assert!(report.errors.iter().any(|e| e.contains("MODE")));
    }

    #[test]
    fn test_adif_import_band_fallback_is_rejected() {
        // Rekord z BAND jest importowany.
        let report = parse_adif_with_report(
            "<CALL:6>SP6INA<BAND:3>20m<MODE:2>CW<QSO_DATE:8>20261018<TIME_ON:6>120000<EOR>",
        );
        assert_eq!(report.imported, 1);
        assert_eq!(report.rejected, 0);
        assert_eq!(report.qsos[0].band, "20m");

        // Rekord z poprawną FREQ (bez BAND) jest importowany, pasmo wyznaczone z FREQ.
        let report = parse_adif_with_report(
            "<CALL:6>SP6INA<FREQ:6>14.074<MODE:2>CW<QSO_DATE:8>20261018<TIME_ON:6>120000<EOR>",
        );
        assert_eq!(report.imported, 1);
        assert_eq!(report.rejected, 0);
        assert_eq!(report.qsos[0].band, "20m");

        // Rekord bez BAND i bez rozpoznawalnej FREQ jest odrzucany z komunikatem.
        let report = parse_adif_with_report(
            "<CALL:6>SP6INA<MODE:2>CW<QSO_DATE:8>20261018<TIME_ON:6>120000<EOR>",
        );
        assert_eq!(report.imported, 0);
        assert_eq!(report.rejected, 1);
        assert_eq!(report.qsos, []);
        assert!(
            report
                .errors
                .iter()
                .any(|e| e.contains("BAND") && e.contains("FREQ"))
        );

        // FREQ spoza pasm amatorskich (brak dopasowania) też jest odrzucany.
        let report = parse_adif_with_report(
            "<CALL:6>SP6INA<FREQ:5>1.000<MODE:2>CW<QSO_DATE:8>20261018<TIME_ON:6>120000<EOR>",
        );
        assert_eq!(report.imported, 0);
        assert_eq!(report.rejected, 1);
        assert!(report.errors.iter().any(|e| e.contains("BAND")));
    }

    #[test]
    fn test_adif_import_report_tracks_rejected_and_errors() {
        // Nagłówek + jeden poprawny rekord + jeden bez CALL + zła długość pola.
        let content = concat!(
            "SPLogbook test export\n",
            "<EOH>\n",
            "<CALL:6>SP6INA<BAND:3>20m<MODE:2>CW<QSO_DATE:8>20261018<TIME_ON:6>120000<EOR>\n",
            "<BAND:3>40m<MODE:3>SSB<QSO_DATE:8>20261018<TIME_ON:6>120000<EOR>\n",
            "<CALL:6>DL1ABC<BAD:xyz>??<EOR>\n",
        );

        let report = parse_adif_with_report(content);
        assert_eq!(report.imported, 1);
        assert_eq!(report.rejected, 2);
        assert_eq!(report.qsos.len(), 1);
        assert_eq!(report.qsos[0].callsign, "SP6INA");
        assert!(
            report
                .errors
                .iter()
                .any(|e| e.contains("brak wymaganego pola CALL"))
        );
        assert!(
            report
                .errors
                .iter()
                .any(|e| e.contains("Nieprawidłowa długość pola"))
        );
    }

    #[test]
    fn test_adif_import_trailing_record_without_eor() {
        let content = "<CALL:6>SP6INA<BAND:3>20m<MODE:2>CW<QSO_DATE:8>20261018<TIME_ON:6>120000";
        let report = parse_adif_with_report(content);
        assert_eq!(report.imported, 1);
        assert_eq!(report.qsos[0].callsign, "SP6INA");
    }

    #[test]
    fn test_adif_rejects_field_longer_than_buffer() {
        // CALL deklaruje 10 bajtów, ale po znaczniku jest tylko 6 ("SP6INA").
        let content = "<CALL:10>SP6INA";
        let report = parse_adif_with_report(content);
        assert_eq!(report.imported, 0);
        assert_eq!(report.rejected, 1);
        assert!(report.errors.iter().any(|e| e.contains("deklaruje")));
    }

    #[test]
    fn test_adif_export_uses_byte_length_for_unicode() {
        // Specyfikacja ADIF liczy długość pola w bajtach (UTF-8), nie w znakach.
        // Test dokumentuje, że eksporter używa `str::len()` (bajty), dzięki czemu
        // wielobajtowe znaki nie są mylnie zliczane jako jeden bajt.
        let mut qso = QsoRecord::new("SP6INA", "20m", "CW");
        qso.comment = Some("żółć łąka".to_string());

        let mut buffer = Vec::new();
        AdifEngine::export_to_writer(&[qso], &mut buffer).unwrap();
        let adif = String::from_utf8_lossy(&buffer);

        let expected_bytes = "żółć łąka".len();
        assert!(adif.contains(&format!("<COMMENT:{expected_bytes}>żółć łąka")));

        // Round-trip zachowuje wartość i długość po stronie bajtowej.
        let parsed = AdifEngine::parse_reader(buffer.as_slice());
        assert_eq!(parsed[0].comment.as_deref(), Some("żółć łąka"));
    }

    #[test]
    fn test_adif_preserves_intentional_whitespace_in_free_text() {
        // COMMENT jest polem tekstowym — spacje brzegowe mogą być celowe.
        let content = "<CALL:6>SP6INA<BAND:3>20m<MODE:2>CW<QSO_DATE:8>20261018<TIME_ON:6>120000<COMMENT:10>  z lewej <EOR>";
        let report = parse_adif_with_report(content);
        assert_eq!(report.imported, 1);
        assert_eq!(report.qsos[0].comment.as_deref(), Some("  z lewej "));
    }

    #[test]
    fn test_adx_export_well_formed_and_escaped() {
        let mut qso = QsoRecord::new("SP6INA", "20m", "CW");
        qso.name = Some("A&B <test>".to_string());
        qso.comment = Some("cudzysłów \" i apostrof '".to_string());

        let adx = export_adx(&[qso]);
        assert!(adx.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>"));
        assert!(adx.contains("<ADX>"));
        assert!(adx.contains("<ADIF_VER>3.1.8</ADIF_VER>"));
        assert!(adx.contains("<RECORD>"));
        assert!(adx.contains("<CALL>SP6INA</CALL>"));
        assert!(adx.contains("<NAME>A&amp;B &lt;test&gt;</NAME>"));
        assert!(adx.contains("cudzysłów &quot; i apostrof &apos;"));
        assert!(adx.trim_end().ends_with("</ADX>"));
    }
    #[test]
    fn adif_import_rejects_missing_date_or_time_and_preserves_utf8_char_len() {
        // DATA-001 canonical test:
        // 1) <CALL:6>SP6INA<BAND:3>20m<MODE:2>CW<EOR> -> report.rejected == 1 (brak fabrykowania Utc::now())
        // 2) <CALL:6>SP6INA<BAND:3>20m<MODE:2>CW<QSO_DATE:8>20261018<TIME_ON:6>120000<QTH:6>Kraków<EOR> -> qth == Some("Kraków")
        let adif1 = "<CALL:6>SP6INA<BAND:3>20m<MODE:2>CW<EOR>";
        let report1 = parse_adif_with_report(adif1);
        assert_eq!(report1.rejected, 1);
        assert_eq!(report1.imported, 0);
        assert!(report1.errors.iter().any(|e| e.contains("QSO_DATE")));

        let adif2 = "<CALL:6>SP6INA<BAND:3>20m<MODE:2>CW<QSO_DATE:8>20261018<TIME_ON:6>120000<QTH:6>Kraków<EOR>";
        let report2 = parse_adif_with_report(adif2);
        assert_eq!(report2.imported, 1);
        assert_eq!(report2.rejected, 0);
        assert_eq!(report2.qsos[0].qth.as_deref(), Some("Kraków"));
        assert_eq!(report2.qsos[0].qso_date, "20261018");
        assert_eq!(report2.qsos[0].time_on, "120000");
    }

    #[test]
    fn adif_import_rejects_record_missing_qso_date() {
        let adif = "<CALL:6>SP6INA<BAND:3>20m<MODE:2>CW<TIME_ON:6>120000<EOR>";
        let report = parse_adif_with_report(adif);
        assert_eq!(report.rejected, 1);
        assert_eq!(report.imported, 0);
        assert!(report.errors.iter().any(|e| e.contains("QSO_DATE")));
    }

    #[test]
    fn adif_import_rejects_record_missing_time_on() {
        let adif = "<CALL:6>SP6INA<BAND:3>20m<MODE:2>CW<QSO_DATE:8>20261018<EOR>";
        let report = parse_adif_with_report(adif);
        assert_eq!(report.rejected, 1);
        assert_eq!(report.imported, 0);
        assert!(report.errors.iter().any(|e| e.contains("TIME_ON")));
    }

    #[test]
    fn adif_import_preserves_multibyte_utf8_when_length_is_char_count() {
        // Łódź to 4 znaki Unicode i 7 bajtów UTF-8.
        // Gdy eksporter używa długości znakowej (<NAME:4>Łódź):
        let adif = "<CALL:6>SP6INA<BAND:3>20m<MODE:2>CW<QSO_DATE:8>20261018<TIME_ON:6>120000<NAME:4>Łódź<QTH:6>Kraków<EOR>";
        let report = parse_adif_with_report(adif);
        assert_eq!(report.imported, 1);
        assert_eq!(report.qsos[0].name.as_deref(), Some("Łódź"));
        assert_eq!(report.qsos[0].qth.as_deref(), Some("Kraków"));
    }

    #[test]
    fn adif_import_preserves_multibyte_utf8_when_length_is_byte_count() {
        // Standard ADIF: Łódź to 7 bajtów UTF-8 (<NAME:7>Łódź).
        let adif = "<CALL:6>SP6INA<BAND:3>20m<MODE:2>CW<QSO_DATE:8>20261018<TIME_ON:6>120000<NAME:7>Łódź<QTH:7>Kraków<EOR>";
        let report = parse_adif_with_report(adif);
        assert_eq!(report.imported, 1);
        assert_eq!(report.qsos[0].name.as_deref(), Some("Łódź"));
        assert_eq!(report.qsos[0].qth.as_deref(), Some("Kraków"));
    }

    #[test]
    fn adif_multibyte_value_does_not_panic() {
        // Długość deklarowana 5 przecina dwubajtowy znak 'ó' (0xC3 0xB3) w "Kraków".
        let adif = "<CALL:6>SP6INA<BAND:3>20m<MODE:2>CW<QSO_DATE:8>20261018<TIME_ON:6>120000<QTH:5>Kraków<EOR>";
        let report = parse_adif_with_report(adif);
        assert_eq!(report.imported, 1);
        // Bezpieczny odczyt znakowy zwraca "Krakó" bez paniki
        assert_eq!(report.qsos[0].qth.as_deref(), Some("Krakó"));
    }

    #[test]
    fn adif_eor_inside_field_value_is_not_record_terminator() {
        let adif = "<CALL:6>SP6INA<BAND:3>20m<MODE:2>CW<QSO_DATE:8>20261018<TIME_ON:6>120000<COMMENT:16>Tekst z <EOR> ok<EOR>";
        let report = parse_adif_with_report(adif);
        assert_eq!(report.imported, 1);
        assert_eq!(report.qsos[0].comment.as_deref(), Some("Tekst z <EOR> ok"));
    }

    #[test]
    fn unknown_adif_field_does_not_break_record() {
        let adif = "<CALL:6>SP6INA<BAND:3>20m<MODE:2>CW<QSO_DATE:8>20261018<TIME_ON:6>120000<UNKNOWN_EXTRA:10>ABCDEFGHIJ<COMMENT:4>TEST<EOR>";
        let report = parse_adif_with_report(adif);
        assert_eq!(report.imported, 1);
        assert_eq!(report.qsos[0].comment.as_deref(), Some("TEST"));
    }

    #[test]
    fn app_defined_field_is_handled_by_contract() {
        let adif = "<CALL:6>SP6INA<BAND:3>20m<MODE:2>CW<QSO_DATE:8>20261018<TIME_ON:6>120000<APP_LOGGER_SPECIAL:5>12345<NAME:7>Mariusz<EOR>";
        let report = parse_adif_with_report(adif);
        assert_eq!(report.imported, 1);
        assert_eq!(report.qsos[0].name.as_deref(), Some("Mariusz"));
    }

    #[test]
    fn adif_valid_record_after_invalid_record_is_recovered() {
        let adif = concat!(
            "<CALL:6>BADCALL<BAND:3>20m<MODE:2>CW<QSO_DATE:8>20261018<TIME_ON:6>120000<BADFIELD:99999999>truncated<EOR>\n",
            "<CALL:6>SP6INA<BAND:3>20m<MODE:2>CW<QSO_DATE:8>20261018<TIME_ON:6>120000<NAME:7>Mariusz<EOR>\n"
        );
        let report = parse_adif_with_report(adif);
        assert_eq!(report.rejected, 1);
        assert_eq!(report.imported, 1);
        assert_eq!(report.qsos[0].callsign, "SP6INA");
        assert_eq!(report.qsos[0].name.as_deref(), Some("Mariusz"));
    }

    #[test]
    fn adif_negative_length_is_rejected() {
        let adif = "<CALL:6>SP6INA<BAND:3>20m<MODE:2>CW<QSO_DATE:8>20261018<TIME_ON:6>120000<NAME:-5>test<EOR>";
        let report = parse_adif_with_report(adif);
        assert_eq!(report.rejected, 1);
        assert!(report.errors.iter().any(|e| e.contains("ujemna")));
    }

    #[test]
    fn strict_adif_never_switches_length_units() {
        // Łódź to 4 znaki i 7 bajtów UTF-8 (Ł=2, ó=2, d=1, ź=2).
        // W trybie Strict deklaracja <NAME:4> czyta DOKŁADNIE 4 bajty ("Łó") i nie przełącza jednostki na znaki.
        let adif = "<CALL:6>SP6INA<BAND:3>20m<MODE:2>CW<QSO_DATE:8>20261018<TIME_ON:6>120000<NAME:4>Łódź<QTH:6>Kraków<EOR>";
        let report = parse_adif_with_mode(adif, AdifParseMode::Strict);
        assert_eq!(report.imported, 1);
        assert_eq!(report.qsos[0].name.as_deref(), Some("Łó"));
        assert_eq!(report.compatibility_warnings.len(), 0);

        // Deklaracja 5 bajtów dla "Kraków" przecina dwubajtowy znak 'ó' (offset 5 nie jest char_boundary).
        // W Strict nie ma silent fallbacku do znaków — rekord z niepoprawnym UTF-8 jest odrzucany z błędem.
        let adif_cut = "<CALL:6>SP6INA<BAND:3>20m<MODE:2>CW<QSO_DATE:8>20261018<TIME_ON:6>120000<QTH:5>Kraków<EOR>";
        let report_cut = parse_adif_with_mode(adif_cut, AdifParseMode::Strict);
        assert_eq!(report_cut.rejected, 1);
        assert_eq!(report_cut.imported, 0);
        assert!(report_cut.errors.iter().any(|e| e.contains("UTF-8")));
    }

    #[test]
    fn compatibility_adif_reports_character_count_fallback() {
        // W trybie Compatibility: <NAME:4>Łódź (4 znaki, 7 bajtów) emituje dokładnie 1 ostrzeżenie,
        // podczas gdy kanoniczne pole <QTH:7>Kraków (7 bajtów) nie generuje ostrzeżenia.
        let adif = "<CALL:6>SP6INA<BAND:3>20m<MODE:2>CW<QSO_DATE:8>20261018<TIME_ON:6>120000<NAME:4>Łódź<QTH:7>Kraków<EOR>";
        let report = parse_adif_with_mode(adif, AdifParseMode::Compatibility);
        assert_eq!(report.imported, 1);
        assert_eq!(report.qsos[0].name.as_deref(), Some("Łódź"));
        assert_eq!(report.qsos[0].qth.as_deref(), Some("Kraków"));
        assert_eq!(report.compatibility_warnings.len(), 1);
        let warn = &report.compatibility_warnings[0];
        assert_eq!(warn.field_name, "NAME");
        assert_eq!(warn.declared_length, 4);
        assert_eq!(warn.resolved_bytes, 7);
        assert_eq!(warn.warning_category, "character_count_fallback");
    }

    #[test]
    fn compatibility_fallback_cannot_consume_next_field() {
        // Gdyby fallback znakowy chciał rozszerzyć pole tak, że objąłby znak '<' kolejnego tagu,
        // musi zostać zablokowany, zapobiegając wchłonięciu sąsiednich pól.
        let adif = concat!(
            "<CALL:6>SP6INA<BAND:3>20m<MODE:2>CW<QSO_DATE:8>20261018<TIME_ON:6>120000<COMMENT:20>tekst<NAME:4>Mari<EOR>",
            "<CALL:6>SP1AAA<BAND:3>20m<MODE:2>CW<QSO_DATE:8>20261018<TIME_ON:6>120000<EOR>"
        );
        let report = parse_adif_with_mode(adif, AdifParseMode::Compatibility);
        assert_eq!(report.rejected, 1);
        assert_eq!(report.imported, 1);
        assert_eq!(report.qsos[0].callsign, "SP1AAA");
    }

    #[test]
    fn compatibility_fallback_cannot_skip_eor() {
        // Fallback nie może przekroczyć <EOR> zamykającego rekord ani połknąć kolejnego rekordu.
        let adif = concat!(
            "<CALL:6>SP6INA<BAND:3>20m<MODE:2>CW<QSO_DATE:8>20261018<TIME_ON:6>120000<COMMENT:30>tekst<EOR>",
            "<CALL:6>SP1AAA<BAND:3>20m<MODE:2>CW<QSO_DATE:8>20261018<TIME_ON:6>120000<EOR>"
        );
        let report = parse_adif_with_mode(adif, AdifParseMode::Compatibility);
        // Pierwszy uszkodzony rekord jest odrzucony, ale <EOR> nie został pominięty — drugi rekord importuje się czysto.
        assert_eq!(report.rejected, 1);
        assert_eq!(report.imported, 1);
        assert_eq!(report.qsos[0].callsign, "SP1AAA");
    }

    #[test]
    fn ambiguous_adif_length_is_reported() {
        // Plik z dwoma polami o długości znakowej zamiast bajtowej raportuje dokładnie 2 ostrzeżenia.
        let adif = "<CALL:6>SP6INA<BAND:3>20m<MODE:2>CW<QSO_DATE:8>20261018<TIME_ON:6>120000<NAME:4>Łódź<QTH:6>Kraków<EOR>";
        let report = parse_adif_with_report(adif);
        assert_eq!(report.imported, 1);
        assert_eq!(report.compatibility_warnings.len(), 2);
        assert!(
            report
                .compatibility_warnings
                .iter()
                .any(|w| w.field_name == "NAME")
        );
    }

    #[test]
    fn adif_export_uses_canonical_length_units() {
        // Eksport musi ZAWSZE używać bajtów UTF-8 zgodnie ze specyfikacją ADIF v3.
        let mut qso = QsoRecord::new("SP6INA", "20m", "CW");
        qso.name = Some("Łódź".to_string());
        qso.qth = Some("Kraków".to_string());
        let exported = export_adif(&[qso]);

        // "Łódź" ma 7 bajtów UTF-8, "Kraków" ma 7 bajtów UTF-8.
        assert!(
            exported.contains("<NAME:7>Łódź"),
            "eksport musi używać bajtów: {exported}"
        );
        assert!(
            exported.contains("<QTH:7>Kraków"),
            "eksport musi używać bajtów: {exported}"
        );
    }

    #[test]
    fn reimport_of_canonical_export_needs_no_compatibility_warning() {
        // Prawidłowy eksport kanoniczny zaimportowany ponownie w trybie Compatibility
        // pasuje dokładnie w granicach bajtowych i ma 0 compatibility warnings!
        let mut qso = QsoRecord::new("SP6INA", "20m", "CW");
        qso.name = Some("Łódź".to_string());
        qso.qth = Some("Kraków".to_string());
        let exported = export_adif(&[qso]);

        let report = parse_adif_with_report(&exported);
        assert_eq!(report.imported, 1);
        assert_eq!(report.qsos[0].name.as_deref(), Some("Łódź"));
        assert_eq!(report.qsos[0].qth.as_deref(), Some("Kraków"));
        assert_eq!(
            report.compatibility_warnings.len(),
            0,
            "kanoniczny eksport nie może generować żadnych compatibility warnings przy reimporcie!"
        );
    }

    #[test]
    fn eqsl_qslrdate_resolution_follows_priority_without_qso_date_fallback() {
        // Case 1: explicit EQSL_QSLRDATE wins over QSLRDATE
        let adif_explicit = "<CALL:4>W1AW<BAND:3>20m<MODE:2>CW<QSO_DATE:8>20261001<TIME_ON:6>120000<QSL_RCVD:1>Y<QSLRDATE:8>20261018<EQSL_QSL_RCVD:1>Y<EQSL_QSLRDATE:8>20261019<EOR>";
        let qsos = parse_adif(adif_explicit);
        assert_eq!(qsos.len(), 1);
        assert_eq!(qsos[0].eqsl_qslrdate.as_deref(), Some("20261019"));

        // Case 2 (H-15): QSLRDATE is the paper QSL date. The general import never copies it
        // into the eQSL date, also with QSL_RCVD=Y or EQSL_QSL_RCVD=Y; only the eQSL inbox
        // path in `database::qsl` may fall back to it.
        let adif_paper_qsl_rcvd = "<CALL:4>W1AW<BAND:3>20m<MODE:2>CW<QSO_DATE:8>20261001<TIME_ON:6>120000<QSL_RCVD:1>y<QSLRDATE:10>2026-10-18<EOR>";
        let qsos = parse_adif(adif_paper_qsl_rcvd);
        assert_eq!(qsos.len(), 1);
        assert_eq!(qsos[0].eqsl_qslrdate, None);
        assert_eq!(qsos[0].qsl_rcvd_date.as_deref(), Some("2026-10-18"));

        let adif_paper_eqsl_rcvd = "<CALL:4>W1AW<BAND:3>20m<MODE:2>CW<QSO_DATE:8>20261001<TIME_ON:6>120000<EQSL_QSL_RCVD:1>Y<QSLRDATE:8>20261017<EOR>";
        let qsos = parse_adif(adif_paper_eqsl_rcvd);
        assert_eq!(qsos.len(), 1);
        assert_eq!(qsos[0].eqsl_qslrdate, None);
        assert_eq!(qsos[0].qsl_rcvd_date.as_deref(), Some("20261017"));

        // Case 3: missing received date or unconfirmed QSL_RCVD -> None (never fabricates QSO_DATE)
        let adif_no_date = "<CALL:4>W1AW<BAND:3>20m<MODE:2>CW<QSO_DATE:8>20261001<TIME_ON:6>120000<EQSL_QSL_RCVD:1>Y<EOR>";
        let qsos = parse_adif(adif_no_date);
        assert_eq!(qsos.len(), 1);
        assert_eq!(qsos[0].eqsl_qslrdate, None);

        let adif_not_rcvd = "<CALL:4>W1AW<BAND:3>20m<MODE:2>CW<QSO_DATE:8>20261001<TIME_ON:6>120000<QSL_RCVD:1>N<QSLRDATE:8>20261018<EOR>";
        let qsos = parse_adif(adif_not_rcvd);
        assert_eq!(qsos.len(), 1);
        assert_eq!(qsos[0].eqsl_qslrdate, None);
    }
}

/// STAGE-V140-S17F: integralność ADIF (H-15) i pola spoza mapowania w ADX (M-01).
#[cfg(test)]
mod s17f_tests {
    use super::*;

    fn qso(call: &str) -> QsoRecord {
        let mut q = QsoRecord::new(call, "20m", "SSB");
        q.qso_date = "20260601".to_string();
        q.time_on = "120000".to_string();
        q
    }

    #[test]
    fn h15_pota_reference_survives_next_to_another_sig_activity() {
        let mut q = qso("K1ABC");
        q.pota_ref = Some("US-0001".to_string());
        q.sig = Some("WWFF".to_string());
        q.sig_info = Some("KFF-0001".to_string());
        q.my_pota_ref = Some("SP-0001".to_string());
        q.my_sig = Some("WWFF".to_string());
        q.my_sig_info = Some("SPFF-0001".to_string());
        let text = export_adif(std::slice::from_ref(&q));
        assert_eq!(text.matches("<SIG:").count(), 1, "{text}");
        assert_eq!(text.matches("<MY_SIG:").count(), 1, "{text}");
        assert!(text.contains("<POTA_REF:7>US-0001"), "{text}");
        assert!(text.contains("<MY_POTA_REF:7>SP-0001"), "{text}");

        let back = parse_adif(&text);
        assert_eq!(back.len(), 1, "{text}");
        let r = &back[0];
        assert_eq!(r.pota_ref.as_deref(), Some("US-0001"));
        assert_eq!(r.my_pota_ref.as_deref(), Some("SP-0001"));
        assert_eq!(r.sig.as_deref(), Some("WWFF"));
        assert_eq!(r.sig_info.as_deref(), Some("KFF-0001"));
        assert_eq!(r.my_sig.as_deref(), Some("WWFF"));
        assert_eq!(r.my_sig_info.as_deref(), Some("SPFF-0001"));

        // Only one side with another activity: the record still has one SIG per side.
        let mut one_side = qso("K1ABD");
        one_side.pota_ref = Some("US-0002".to_string());
        one_side.my_sig = Some("WWFF".to_string());
        one_side.my_sig_info = Some("SPFF-0002".to_string());
        let text = export_adif(&[one_side]);
        assert_eq!(text.matches("<MY_SIG:").count(), 1, "{text}");
        assert_eq!(text.matches("<SIG:").count(), 0, "{text}");
        let back = parse_adif(&text);
        assert_eq!(back[0].pota_ref.as_deref(), Some("US-0002"));
        assert_eq!(back[0].my_sig.as_deref(), Some("WWFF"));
    }

    /// Eksport dwa razy: drugi, z rekordu po imporcie, musi być taki sam.
    fn stable_export(q: &QsoRecord) -> String {
        let text = export_adif(std::slice::from_ref(q));
        let back = parse_adif(&text);
        assert_eq!(back.len(), 1, "{text}");
        assert_eq!(export_adif(&back), text);
        text
    }

    /// Ustalenie F (`2C`): WWFF Logsearch czyta tylko `SIG`/`MY_SIG`, więc obszar wychodzi także
    /// tą parą, a import własnego pliku nie tworzy z niej drugiej aktywności.
    #[test]
    fn v160_2c_wwff_is_exported_as_the_sig_pair_too() {
        let mut q = qso("DL0TST");
        q.wwff_ref = Some("DLFF-0001".to_string());
        q.my_wwff_ref = Some("SPFF-0002".to_string());
        let text = stable_export(&q);
        for field in [
            "<SIG:4>WWFF",
            "<SIG_INFO:9>DLFF-0001",
            "<MY_SIG:4>WWFF",
            "<MY_SIG_INFO:9>SPFF-0002",
            "<WWFF_REF:9>DLFF-0001",
            "<MY_WWFF_REF:9>SPFF-0002",
        ] {
            assert_eq!(text.matches(field).count(), 1, "{field}: {text}");
        }
        let back = &parse_adif(&text)[0];
        assert_eq!(back.wwff_ref, q.wwff_ref);
        assert_eq!(back.my_wwff_ref, q.my_wwff_ref);
        assert_eq!((&back.sig, &back.sig_info), (&None, &None));
        assert_eq!((&back.my_sig, &back.my_sig_info), (&None, &None));
        assert!(
            !crate::core::qso_change::diff(&q, back)
                .iter()
                .any(|change| change.field.contains("sig")),
            "the same QSO is not changed by its own export"
        );
    }

    /// Strony są niezależne: `SIG` strony z parkiem POTA należy do POTA, także przy liście parków.
    #[test]
    fn v160_2c_pota_keeps_the_sig_of_its_own_side() {
        let mut q = qso("DL0TST");
        q.wwff_ref = Some("DLFF-0001".to_string());
        q.pota_ref = Some("DE-0001".to_string());
        q.my_wwff_ref = Some("SPFF-0002".to_string());
        let text = stable_export(&q);
        assert!(text.contains("<SIG:4>POTA<SIG_INFO:7>DE-0001"), "{text}");
        assert!(text.contains("<WWFF_REF:9>DLFF-0001"), "{text}");
        assert!(text.contains("<MY_SIG:4>WWFF"), "{text}");
        assert_eq!(text.matches("<SIG:").count(), 1, "{text}");

        q.pota_ref = Some("DE-0001,DE-0002".to_string());
        let text = stable_export(&q);
        assert!(text.contains("<POTA_REF:15>DE-0001,DE-0002"), "{text}");
        assert_eq!(text.matches("<SIG:").count(), 0, "{text}");
        assert_eq!(text.matches("<MY_SIG:").count(), 1, "{text}");
    }

    /// Aktywność zapisana w `SIG` przez inny program zostaje dokładnie taka, jaka była.
    #[test]
    fn v160_2c_a_foreign_sig_is_not_touched() {
        for (sig, info) in [
            ("SP-OTC", Some("123")),
            ("SP-OTC", None),
            ("WWFF", Some("DLFF-0009")),
            ("wwff", Some("DLFF-0001")),
        ] {
            let mut q = qso("DL0TST");
            q.wwff_ref = Some("DLFF-0001".to_string());
            q.sig = Some(sig.to_string());
            q.sig_info = info.map(str::to_string);
            let text = stable_export(&q);
            assert_eq!(text.matches("<SIG:").count(), 1, "{text}");
            let back = &parse_adif(&text)[0];
            assert_eq!((&back.sig, &back.sig_info), (&q.sig, &q.sig_info), "{text}");
        }
        // Pole WWFF z wartością spoza formatu nie jest obszarem, więc nie dostaje `SIG`.
        let mut q = qso("DL0TST");
        q.wwff_ref = Some("park".to_string());
        assert!(!stable_export(&q).contains("<SIG:"));
        // Plik z `SIG=WWFF` obok parku POTA (dawne wydania, inne programy) zostaje bez zmian.
        let file = "<CALL:6>DL0TST<QSO_DATE:8>20260601<TIME_ON:6>120000<BAND:3>20m<MODE:2>CW\
            <POTA_REF:7>DE-0001<WWFF_REF:9>DLFF-0001<SIG:4>WWFF<SIG_INFO:9>DLFF-0001<EOR>";
        let back = &parse_adif(file)[0];
        assert_eq!(back.sig.as_deref(), Some("WWFF"));
        assert_eq!(back.pota_ref.as_deref(), Some("DE-0001"));
        stable_export(back);
    }

    #[test]
    fn h15_a_paper_qsl_date_is_never_an_eqsl_date() {
        let text = "<CALL:4>W1AW<BAND:3>20m<MODE:2>CW<QSO_DATE:8>20260501<TIME_ON:4>1200\
            <QSL_RCVD:1>Y<QSLRDATE:8>20260510<EQSL_QSL_RCVD:1>N<EOR>";
        let parsed = parse_adif(text);
        let q = &parsed[0];
        assert_eq!(q.qsl_rcvd_date.as_deref(), Some("20260510"));
        assert_eq!(q.eqsl_qslrdate, None);
        let out = export_adif(std::slice::from_ref(q));
        assert!(!out.contains("EQSL_QSLRDATE"), "{out}");
        assert!(out.contains("<QSLRDATE:8>20260510"), "{out}");
    }

    const TWO_RECORDS: &str = "<CALL:4>W1AW<QSO_DATE:8>20260501<TIME_ON:4>1200<BAND:3>20m\
        <MODE:2>CW<COMMENT:14>has <EOH> text<EOR>\n<CALL:5>K1ABC<QSO_DATE:8>20260501\
        <TIME_ON:4>1201<BAND:3>20m<MODE:2>CW<EOR>\n";

    #[test]
    fn h15_eoh_inside_a_field_of_a_headerless_file_is_data() {
        let qsos = parse_adif(TWO_RECORDS);
        assert_eq!(qsos.len(), 2, "{qsos:?}");
        assert_eq!(qsos[0].comment.as_deref(), Some("has <EOH> text"));
        assert_eq!(qsos[1].callsign, "K1ABC");
    }

    #[test]
    fn h15_a_real_header_is_still_skipped() {
        for header in [
            "Plain header text\n<EOH>\n",
            "Exported\n<PROGRAMID:15>tool <EOH> name<ADIF_VER:5>3.1.4\n<eoh>\n",
            "<ADIF_VER:5>3.1.4<PROGRAMID:4>TEST<EOH>\n",
        ] {
            let qsos = parse_adif(&format!("{header}{TWO_RECORDS}"));
            assert_eq!(qsos.len(), 2, "{header}");
            assert_eq!(qsos[0].callsign, "W1AW", "{header}");
            assert!(
                !qsos[0]
                    .extra_fields
                    .iter()
                    .any(|(tag, _)| tag == "PROGRAMID" || tag == "ADIF_VER"),
                "{header}: {:?}",
                qsos[0].extra_fields
            );
        }
    }

    #[test]
    fn m01_adx_export_keeps_fields_without_a_column() {
        let mut q = qso("W1AW");
        q.extra_fields = vec![
            ("APP_TEST_FOO".to_string(), "bar & <baz>".to_string()),
            ("MY_ARRL_SECT".to_string(), "EPA".to_string()),
            ("BAD TAG".to_string(), "x".to_string()),
        ];
        let xml = export_adx(&[q]);
        assert!(
            xml.contains(
                "<APP PROGRAMID=\"TEST\" FIELDNAME=\"FOO\" TYPE=\"S\">bar &amp; &lt;baz&gt;</APP>"
            ),
            "{xml}"
        );
        assert!(xml.contains("<MY_ARRL_SECT>EPA</MY_ARRL_SECT>"), "{xml}");
        assert!(!xml.contains("BAD TAG"), "{xml}");
    }

    #[test]
    fn h09_export_uses_canonical_modes_and_submodes() {
        for (mode, expected_mode, expected_submode) in [
            ("JS8", "MFSK", "JS8"),
            ("FST4", "MFSK", "FST4"),
            ("FST4W", "MFSK", "FST4W"),
            ("FT2", "MFSK", "FT2"),
            ("Q65", "MFSK", "Q65"),
            ("C4FM", "DIGITALVOICE", "C4FM"),
            ("DSTAR", "DIGITALVOICE", "DSTAR"),
            ("DMR", "DIGITALVOICE", "DMR"),
            ("PSK31", "PSK", "PSK31"),
            ("USB", "SSB", "USB"),
        ] {
            let mut qso = QsoRecord::new("SP6INA", "20m", mode);
            qso.submode = None;
            let adif = export_adif(std::slice::from_ref(&qso));
            assert!(
                adif.contains(&format!("<MODE:{}>{expected_mode}", expected_mode.len())),
                "{mode}: {adif}"
            );
            assert!(
                adif.contains(&format!(
                    "<SUBMODE:{}>{expected_submode}",
                    expected_submode.len()
                )),
                "{mode}: {adif}"
            );
        }
    }

    #[test]
    fn jt65_is_a_primary_mode_and_its_variants_are_submodes() {
        let mut qso = QsoRecord::new("SP6INA", "20m", "JT65");
        qso.submode = None;
        let adif = export_adif(std::slice::from_ref(&qso));
        assert!(adif.contains("<MODE:4>JT65"), "{adif}");
        assert!(!adif.contains("MFSK"), "{adif}");
        assert!(!adif.contains("SUBMODE"), "{adif}");

        for variant in ["JT65A", "JT65B", "JT65B2", "JT65C", "JT65C2"] {
            let mut qso = QsoRecord::new("SP6INA", "20m", variant);
            qso.submode = None;
            let adif = export_adif(std::slice::from_ref(&qso));
            assert!(adif.contains("<MODE:4>JT65"), "{variant}: {adif}");
            assert!(
                adif.contains(&format!("<SUBMODE:{}>{variant}", variant.len())),
                "{variant}: {adif}"
            );
            assert!(!adif.contains("MFSK"), "{variant}: {adif}");
        }
    }

    #[test]
    fn h09_qsl_dates_follow_the_status_and_v_is_not_exported() {
        let mut qso = QsoRecord::new("SP6INA", "20m", "CW");
        qso.qsl_rcvd = "V".to_string();
        qso.qsl_rcvd_date = Some("2026-01-02".to_string());
        let adif = export_adif(std::slice::from_ref(&qso));
        assert!(adif.contains("<QSL_RCVD:1>Y"), "{adif}");
        assert!(!adif.contains("<QSL_RCVD:1>V"), "{adif}");
        assert!(adif.contains("<QSLRDATE:8>20260102"), "{adif}");

        for status in ["N", "R", "Q", ""] {
            let mut qso = QsoRecord::new("SP6INA", "20m", "CW");
            qso.qsl_rcvd = status.to_string();
            qso.qsl_rcvd_date = Some("2026-01-02".to_string());
            let adif = export_adif(std::slice::from_ref(&qso));
            assert!(
                !adif.contains("QSLRDATE"),
                "status {status:?} must not export a QSL date: {adif}"
            );
        }

        let mut qso_online = QsoRecord::new("SP6INA", "20m", "CW");
        qso_online.lotw_qsl_rcvd = "V".to_string();
        qso_online.lotw_qslrdate = Some("2026-02-03".to_string());
        qso_online.eqsl_qsl_rcvd = "v".to_string();
        qso_online.eqsl_qslrdate = Some("2026-02-04".to_string());
        qso_online.pga_ref = Some("WR01".to_string());
        qso_online.qsl_manager = Some("SP6ABC".to_string());
        let adif_online = export_adif(std::slice::from_ref(&qso_online));
        assert!(adif_online.contains("<LOTW_QSL_RCVD:1>Y"), "{adif_online}");
        assert!(!adif_online.contains("<LOTW_QSL_RCVD:1>V"), "{adif_online}");
        assert!(
            adif_online.contains("<LOTW_QSLRDATE:8>20260203"),
            "{adif_online}"
        );
        assert!(adif_online.contains("<EQSL_QSL_RCVD:1>Y"), "{adif_online}");
        assert!(!adif_online.contains("<EQSL_QSL_RCVD:1>V"), "{adif_online}");
        assert!(
            adif_online.contains("<EQSL_QSLRDATE:8>20260204"),
            "{adif_online}"
        );
        assert!(
            adif_online.contains("<USERDEF1:7:S>PGA_REF"),
            "{adif_online}"
        );
        assert!(
            adif_online.contains("<USERDEF2:15:S>QSL_VIA_MANAGER"),
            "{adif_online}"
        );
    }

    #[test]
    fn adx_emits_userdef_header_and_record_for_pga_and_qsl_manager() {
        let mut q = QsoRecord::default();
        q.callsign = "SP6INA".to_string();
        q.band = "20m".to_string();
        q.mode = "BPSK31".to_string();
        q.qso_date = "2026-05-01".to_string();
        q.time_on = "12:00:00".to_string();
        q.pga_ref = Some("WR01".to_string());
        q.qsl_manager = Some("SP6MGR".to_string());

        let xml = export_adx(&[q]);
        assert!(
            xml.contains("<USERDEF FIELDID=\"1\" TYPE=\"S\">PGA_REF</USERDEF>"),
            "{xml}"
        );
        assert!(
            xml.contains("<USERDEF FIELDID=\"2\" TYPE=\"S\">QSL_VIA_MANAGER</USERDEF>"),
            "{xml}"
        );
        assert!(
            xml.contains("<USERDEF FIELDNAME=\"PGA_REF\">WR01</USERDEF>"),
            "{xml}"
        );
        assert!(
            xml.contains("<USERDEF FIELDNAME=\"QSL_VIA_MANAGER\">SP6MGR</USERDEF>"),
            "{xml}"
        );
        assert!(!xml.contains("<PGA_REF>"), "{xml}");
        assert!(!xml.contains("<QSL_VIA_MANAGER>"), "{xml}");
        assert!(xml.contains("<MODE>PSK</MODE>"), "{xml}");
        assert!(xml.contains("<SUBMODE>PSK31</SUBMODE>"), "{xml}");
    }

    #[test]
    fn canonical_export_mode_normalizes_bpsk_variants() {
        for (input, expected) in [
            ("BPSK31", "PSK31"),
            ("BPSK63", "PSK63"),
            ("BPSK125", "PSK125"),
            ("BPSK250", "PSK250"),
            ("BPSK500", "PSK500"),
            ("BPSK1000", "PSK1000"),
            ("BPSK1250", "PSK1250"),
        ] {
            let (mode, sub) = AdifEngine::canonical_export_mode(input, None);
            assert_eq!(mode, "PSK", "{input}");
            assert_eq!(sub.as_deref(), Some(expected), "{input}");
        }
    }

    fn received_statuses(status: &str) -> QsoRecord {
        let len = status.len();
        let text = format!(
            "<CALL:4>W1AW<BAND:3>20m<MODE:2>CW<QSO_DATE:8>20260501<TIME_ON:4>1200<DXCC:3>291\
             <QSL_RCVD:{len}>{status}<LOTW_QSL_RCVD:{len}>{status}<EQSL_QSL_RCVD:{len}>{status}<EOR>"
        );
        let mut parsed = parse_adif(&text);
        assert_eq!(parsed.len(), 1, "{text}");
        parsed.remove(0)
    }

    /// `3.5` (`A-LOW-02`): liczniki dyplomów uznają dokładnie `'Y'`, więc `V` (Verified) i małe
    /// litery z importu ADIF muszą się stać `Y`.
    #[test]
    fn a_low_02_import_stores_verified_and_lowercase_confirmations_as_y() {
        for status in ["Y", "V", "v", "y", " Y ", " v"] {
            let q = received_statuses(status);
            assert_eq!(
                [&q.qsl_rcvd, &q.lotw_qsl_rcvd, &q.eqsl_qsl_rcvd],
                ["Y", "Y", "Y"],
                "status {status:?}"
            );
        }
    }

    #[test]
    fn a_low_02_import_keeps_the_other_received_statuses() {
        for (status, expected) in [("N", "N"), ("R", "R"), ("I", "I"), ("n", "N"), (" r ", "R")] {
            let q = received_statuses(status);
            assert_eq!(
                [&q.qsl_rcvd, &q.lotw_qsl_rcvd, &q.eqsl_qsl_rcvd],
                [expected, expected, expected],
                "status {status:?}"
            );
        }
    }

    /// Potwierdzenie `V` liczy się od razu po imporcie i nie znika ani nie pojawia się dopiero
    /// po eksporcie i ponownym imporcie.
    #[test]
    fn a_low_02_export_and_import_keep_the_confirmation() {
        let confirmed = |qso: &QsoRecord| {
            let mut engine = crate::core::awards::AwardsEngine::new();
            engine.register_qso_record(qso);
            engine.confirmed_dxcc().contains(&291)
        };
        let first = received_statuses("V");
        assert!(confirmed(&first), "V confirms the entity after the import");
        let text = export_adif(std::slice::from_ref(&first));
        let back = parse_adif(&text);
        assert!(confirmed(&back[0]), "{text}");
        assert_eq!(back[0].qsl_rcvd, first.qsl_rcvd);
        assert_eq!(back[0].lotw_qsl_rcvd, first.lotw_qsl_rcvd);
        assert_eq!(back[0].eqsl_qsl_rcvd, first.eqsl_qsl_rcvd);
    }

    /// `G-05-LOW-02`: numer nadajnika wychodzi w ADX jako pole programu.
    #[test]
    fn v160_7c_the_transmitter_id_is_an_application_field_in_adx() {
        let mut qso = QsoRecord::new("SP1AAA", "20m", "CW");
        qso.tx_id = Some(1);
        let mut xml = Vec::new();
        AdifEngine::write_adx_record(&mut xml, &qso).unwrap();
        let xml = String::from_utf8(xml).unwrap();
        assert!(
            xml.contains("<APP PROGRAMID=\"SPLOGBOOK\" FIELDNAME=\"TX_ID\" TYPE=\"S\">1</APP>"),
            "{xml}"
        );
        assert!(!xml.contains("APP_SPLOGBOOK_TX_ID"), "{xml}");
    }

    /// `D-05-LOW-01`: raport o milionach błędnych rekordów ma granicę.
    #[test]
    fn v160_7c_the_import_report_is_limited() {
        let text = format!(
            "<EOH>{}<CALL:6>SP1AAA<MODE:2>CW<BAND:3>20m<QSO_DATE:8>20261224<TIME_ON:4>1200<EOR>",
            "<AGE:1>5<EOR>".repeat(5000)
        );
        let report = AdifEngine::parse_reader_with_report(text.as_bytes()).unwrap();
        assert_eq!((report.imported, report.rejected), (1, 5000));
        assert_eq!(report.errors.len(), 1001);
        assert!(
            report.errors[1000].contains("4000"),
            "{}",
            report.errors[1000]
        );
    }

    /// `D-05-LOW-03`: długość w znakach i `<` w treści. Pole nie jest ucinane, a `<EOH>` w
    /// komentarzu nie kończy nagłówka.
    #[test]
    fn v160_7c_a_bracket_in_a_value_measured_in_characters_is_kept() {
        let read = |text: &str| {
            let end = "<BAND:3>20m<QSO_DATE:8>20261224<TIME_ON:4>1200<EOR>";
            parse_adif(&format!("{text}{end}")).pop().unwrap()
        };
        let first = read("<CALL:6>SP1AAA<MODE:2>CW<COMMENT:10>ąćęłń<EOH>");
        assert_eq!(first.callsign, "SP1AAA");
        assert_eq!(first.comment.as_deref(), Some("ąćęłń<EOH>"));
        // Długość w bajtach dalej ma pierwszeństwo.
        let bytes = read("<PROGRAMID:10>ąćęłń<EOH><CALL:6>SP2BBB<MODE:2>CW");
        assert_eq!(bytes.callsign, "SP2BBB");
        let plain = read("<CALL:6>SP3CCC<COMMENT:10>ąćęłń<MODE:2>CW");
        assert_eq!(plain.comment.as_deref(), Some("ąćęłń"));
    }
}
