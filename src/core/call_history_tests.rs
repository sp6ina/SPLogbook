// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Format Call History N1MM+: kolejność kolumn, dyrektywy, limity, kodowanie i zapis.

use super::*;
use std::io::Cursor;

fn load(text: impl AsRef<[u8]>) -> (CallHistory, Report) {
    load_with(text, Limits::default()).expect("history")
}

fn load_with(text: impl AsRef<[u8]>, limits: Limits) -> Result<(CallHistory, Report), ReadError> {
    read(Cursor::new(text.as_ref().to_vec()), limits, |_| true)
}

fn values(history: &CallHistory, call: &str) -> Vec<(String, String)> {
    let row = history.get(call).unwrap_or_else(|| panic!("{call}"));
    row.values()
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect()
}

#[test]
fn a_file_without_a_header_uses_the_default_order() {
    let (history, report) = load(
        "k3ct, JOHN , FN10, ,EPA,PA,76,1960-05-04,A,B,100,5,8,op since 1976,2025-01-02\r\n\
         SP6ABC;Jan;JO81;;;;;;;;;15;28\n\n",
    );
    assert_eq!((report.calls, report.skipped), (2, 0));
    let row = history.get("K3CT").unwrap();
    for (column, value) in [
        (Column::Name, "JOHN"),
        (Column::Loc1, "FN10"),
        (Column::Loc2, ""),
        (Column::Sect, "EPA"),
        (Column::State, "PA"),
        (Column::Ck, "76"),
        (Column::BirthDate, "1960-05-04"),
        (Column::Exch1, "A"),
        (Column::Misc, "B"),
        (Column::Power, "100"),
        (Column::CqZone, "5"),
        (Column::ItuZone, "8"),
        (Column::UserText, "op since 1976"),
        (Column::LastUpdateNote, "2025-01-02"),
    ] {
        assert_eq!(row.get(column), value, "{column:?}");
    }
    let row = history.get("SP6ABC").unwrap();
    assert_eq!(row.get(Column::CqZone), "15");
    assert_eq!(row.get(Column::ItuZone), "28");
    assert!(history.get("SP6AB").is_none());
}

/// Kolejność działa do następnej `!!Order!!`; inne dyrektywy jej nie kasują.
#[test]
fn order_lasts_until_the_next_order_and_names_ignore_case() {
    let (history, report) = load(
        "!!ORDER!!, sTaTe,, CALL , NaMe\n\
         CT,skipped,K1ABC,Bob\n\
         !!FourCharGridSq!!\n\
         MA,skipped,W1AW,Hiram\n\
         !!order!! Call;Loc1\n\
         DL1ABC;JO31AB\n",
    );
    assert_eq!(report.skipped, 0);
    assert_eq!(history.get("K1ABC").unwrap().get(Column::State), "CT");
    assert_eq!(history.get("W1AW").unwrap().get(Column::Name), "Hiram");
    assert_eq!(history.get("DL1ABC").unwrap().get(Column::Loc1), "JO31");
}

#[test]
fn nothing_is_lost_silently() {
    let (history, report) = load(
        "# CQWWCW\n#cqwwcw\n#  CQWWSSB\n\
         !!NewDirective!!\n\
         !!Order!!,Call,Name,Club,Fav Band\n\
         SP6ABC,Jan,SP DX Club,40m,extra\n\
         ,Nobody\n\
         CALLSIGN,Name\n\
         SP6ABC,Janek,,80m\n",
    );
    assert_eq!(report.labels, ["CQWWCW", "CQWWSSB"]);
    assert_eq!(report.unknown_directives, ["NewDirective"]);
    assert_eq!(report.unknown_columns, ["Club", "Fav Band", "#5"]);
    assert_eq!((report.calls, report.duplicates, report.skipped), (1, 1, 2));
    assert_eq!(
        report.skipped_lines,
        [(7, SkipReason::NoCall), (8, SkipReason::NotACall)]
    );
    // Ostatni wiersz wygrywa w całości, a nieznane kolumny są przy znaku.
    assert_eq!(
        values(&history, "SP6ABC"),
        [
            ("Name".to_string(), "Janek".to_string()),
            ("Fav Band".to_string(), "80m".to_string())
        ]
    );
    let (history, _) = load("!!Order!!,Call,Club\nSP6ABC,SPDXC,extra\n");
    assert_eq!(
        values(&history, "SP6ABC"),
        [
            ("Club".to_string(), "SPDXC".to_string()),
            ("#3".to_string(), "extra".to_string())
        ]
    );
}

#[test]
fn user_text_is_appended_unless_the_file_says_otherwise() {
    let rows = "!!Order!!,Call,UserText\nK1A,fast\nK1A,QRP\nK1A,fast\nK1A,\n";
    let (history, _) = load(rows);
    assert_eq!(
        history.get("K1A").unwrap().get(Column::UserText),
        "fast QRP"
    );
    let (history, _) = load(format!("!!NoAppendUserText!!\n{rows}K1A,new\n"));
    assert_eq!(history.get("K1A").unwrap().get(Column::UserText), "new");
    let (history, _) = load(format!("!!NoAppendUserText!!\n!!AppendUserText!!\n{rows}"));
    assert_eq!(
        history.get("K1A").unwrap().get(Column::UserText),
        "fast QRP"
    );
}

#[test]
fn state_and_section_directives_work_from_their_place_in_the_file() {
    let (history, report) = load(
        "!!Order!!,Call,State,Sect\n\
         K1A,CT,\n\
         !!MapStateToSect!!\n!!Validate50State!!\n!!MapOnSection!!\n!!NoLoc2AltGrid!!\n\
         K1B,CT,\nK1C,XX,\nK1D,DC,\nK1E,HI,PAC\nVE3A,,gte\nVE3B,,ONE\nVE3C,,QC\n",
    );
    assert_eq!(report.unknown_directives, [""; 0]);
    let get = |call: &str, column| history.get(call).unwrap().get(column);
    for (call, state, sect) in [
        ("K1A", "CT", ""),
        ("K1B", "CT", "CT"),
        ("K1C", "", ""),
        ("K1D", "", ""),
        ("K1E", "HI", "PAC"),
        ("VE3A", "", "ON"),
        ("VE3B", "", "ON"),
        ("VE3C", "", "QC"),
    ] {
        assert_eq!(get(call, Column::State), state, "{call}");
        assert_eq!(get(call, Column::Sect), sect, "{call}");
    }
}

#[test]
fn empty_values_of_an_n1mm_export_are_empty() {
    let (history, _) = load("SP6ABC,Jan,,,,,-1,1900-01-01,,,,,,,\n");
    assert_eq!(
        values(&history, "SP6ABC"),
        [("Name".to_string(), "Jan".to_string())]
    );
}

#[test]
fn encodings_are_recognised_and_reported() {
    let (history, report) = load("\u{feff}SP6ABC,Łukasz\n");
    assert_eq!(history.get("SP6ABC").unwrap().get(Column::Name), "Łukasz");
    assert!(!report.windows_1252);
    let (history, report) = load(b"DL1ABC,J\xfcrgen \x96 \x8aime\n");
    assert_eq!(
        history.get("DL1ABC").unwrap().get(Column::Name),
        "Jürgen – Šime"
    );
    assert!(report.windows_1252);
    // Znak dwubajtowy na granicy bufora rozpoznawania kodowania.
    let line = format!("SP6ABC,{}\n", "ą".repeat(2000));
    let (_, report) = load(line.repeat(40));
    assert!(!report.windows_1252);
    // Ucięty znak na końcu pliku to nie UTF-8.
    let (_, report) = load(b"SP6ABC,Jan\xc4");
    assert!(report.windows_1252);
}

#[test]
fn limits_refuse_the_file_or_skip_the_line() {
    let limits = Limits {
        bytes: 200,
        lines: 4,
        line_bytes: 30,
    };
    let long = format!("SP6ABC,{}\nSP6DEF,Jan\n", "x".repeat(100));
    let (history, report) = load_with(long, limits).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(report.skipped_lines, [(1, SkipReason::TooLong)]);
    assert!(matches!(
        load_with("SP6ABC,Jan\n".repeat(5), limits),
        Err(ReadError::TooManyLines)
    ));
    assert!(matches!(
        load_with("x".repeat(201), limits),
        Err(ReadError::TooBig)
    ));
    for nothing in ["", "# CQWW\n", "<html><body>404</body></html>"] {
        assert!(matches!(load_with(nothing, limits), Err(ReadError::Empty)));
    }
    let many = "SP6ABC,Jan\n".repeat(5000);
    let cancelled = read(Cursor::new(many), Limits::default(), |_| false);
    assert!(matches!(cancelled, Err(ReadError::Cancelled)));
}

#[test]
fn calls_are_found_by_name_and_by_prefix() {
    let (history, _) = load("SP6B,b\nSP6A,a\nSP60,z\nSP5A,x\nDL1ABC,d\nSP6A/P,p\n");
    let found = |prefix: &str| -> Vec<String> {
        history
            .starting_with(prefix)
            .map(|row| row.call().to_string())
            .collect()
    };
    assert_eq!(found("SP6"), ["SP60", "SP6A", "SP6A/P", "SP6B"]);
    assert_eq!(found("DL1ABC"), ["DL1ABC"]);
    assert_eq!(found("X"), [""; 0]);
    assert_eq!(history.rows().count(), 6);
}

#[test]
fn a_written_file_gives_the_same_data_back() {
    let row = |call: &str, values: &[(Column, &str)]| NewRow {
        call: call.to_string(),
        values: values.iter().map(|(c, v)| (*c, v.to_string())).collect(),
    };
    let rows = [
        row("SP6ABC", &[(Column::Name, "Jan"), (Column::CqZone, "15")]),
        row("DL1ABC", &[(Column::CqZone, "14")]),
        row("OK1ABC", &[(Column::Name, "Jiří, ml.;\nOK")]),
    ];
    let text = write("CQWWCW", &rows);
    assert_eq!(
        text,
        "# CQWWCW\r\n!!Order!!,Call,Name,CqZone\r\nDL1ABC,,14\r\nOK1ABC,Jiří ml. OK,\r\n\
         SP6ABC,Jan,15\r\n"
    );
    let (read_back, report) = load(&text);
    assert_eq!(report.labels, ["CQWWCW"]);
    assert_eq!((report.calls, report.skipped), (3, 0));
    let direct = from_rows(&rows);
    for call in ["SP6ABC", "DL1ABC"] {
        assert_eq!(values(&read_back, call), values(&direct, call));
    }
    assert_eq!(
        read_back.get("OK1ABC").unwrap().get(Column::Name),
        "Jiří ml. OK"
    );
}

#[test]
fn contest_labels_ignore_punctuation() {
    assert_eq!(contest_label("CQ-WW-CW"), contest_label(" cqwwcw "));
    assert_eq!(contest_label("SP-DX-CONTEST"), "SPDX");
    assert_ne!(contest_label("CQ-WW-SSB"), contest_label("CQ-WW-CW"));
}

/// Powtarzany znak dopisuje `UserText`, ale nie zapisuje na nowo całego dotychczasowego tekstu.
#[test]
fn a_repeated_call_does_not_multiply_its_user_text() {
    use std::fmt::Write;
    let mut text = String::from("!!Order!!,Call,UserText,Name\n");
    for i in 0..2_000 {
        let _ = writeln!(text, "SP6ABC,note{i:04},Jan");
    }
    let (history, report) = load(&text);
    assert_eq!((report.calls, report.duplicates), (1, 1_999));
    let row = history.get("SP6ABC").unwrap();
    let notes = row.get(Column::UserText);
    assert!(notes.starts_with("note0000 note0001 ") && notes.ends_with(" note1999"));
    assert_eq!(values(&history, "SP6ABC")[1], ("Name".into(), "Jan".into()));
    let bytes = history.memory_bytes();
    assert!(bytes < 4 * text.len(), "{bytes} B from {} B", text.len());
}

/// Pamięć 100 000 znaków z typowymi kolumnami: kilkanaście megabajtów, nie setki.
#[test]
fn a_hundred_thousand_calls_stay_small() {
    use std::fmt::Write;
    let mut text = String::from("!!Order!!,Call,Name,Loc1,State,Exch1,CqZone,ITUZone\n");
    for i in 0..100_000 {
        let _ = writeln!(text, "K{}A{i},Robert,FN31PR,CT,CT,5,8", i % 10);
    }
    let (history, _) = load(&text);
    assert_eq!(history.len(), 100_000);
    let megabytes = history.memory_bytes() as f64 / 1e6;
    println!("call history, 100 000 calls: {megabytes:.1} MB");
    assert!(megabytes < 16.0, "{megabytes}");
}

/// `B10`: za długa odebrana wymiana jest pomijana, a historia wymian działa dalej.
#[test]
fn v160_7b_an_overlong_value_is_skipped() {
    let row = |call: &str, value: String| NewRow {
        call: call.to_string(),
        values: vec![(Column::Exch1, value)],
    };
    let history = from_rows(&[
        row("DL1ABC", "Z".repeat(70_000)),
        row(&"A1".repeat(40_000), "NY".to_string()),
        row("DL2ABC", "OK".to_string()),
    ]);
    assert_eq!(history.get("DL2ABC").unwrap().get(Column::Exch1), "OK");
    assert_eq!(
        history
            .get("DL1ABC")
            .map_or("", |row| row.get(Column::Exch1)),
        ""
    );
    assert_eq!(history.len(), 2);
}
